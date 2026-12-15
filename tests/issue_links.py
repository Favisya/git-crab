"""Exercise cross-project linked issues, real role changes, reversed simultaneous creates and UI removal."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke


def checks(root, env):
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"] = db
        tokens = {user:smoke.run(smoke.BINARY,"create-user",user,env=env).stdout.decode().strip()
                  for user in ("owner","reporter")}
        with smoke.application(root,env) as base:
            def request(path, method="GET", payload=None, user="owner"):
                auth = "Bearer "+tokens[user] if user else None
                code, raw = smoke.api(base,"/api/v4"+path,auth,method,payload)
                try: body = json.loads(raw)
                except ValueError: body = None
                return code, body
            def call(path, method="GET", payload=None, expected=200, user="owner"):
                code, body = request(path,method,payload,user)
                assert code == expected,(method,path,code,expected)
                return body

            reporter = call("/user",user="reporter")
            first, second = [call("/projects","POST",{"name":name},201) for name in ("first","second")]
            pa, pb = ["/projects/"+str(pr["id"]) for pr in (first,second)]
            issue_a, issue_b = [call(p+"/issues","POST",{"title":title},201) for p,title in ((pa,"Source"),(pb,"Target"))]
            la, lb = [p+"/issues/"+str(i["iid"])+"/links" for p,i in ((pa,issue_a),(pb,issue_b))]
            target_a, target_b = [{"target_project_id":pr["id"],"target_issue_iid":str(issue["iid"])}
                for pr,issue in ((first,issue_a),(second,issue_b))]
            call(la,"POST",target_a,422)
            call(la,"POST",target_b|{"link_type":"blocks"},400)
            call(la,user=None,expected=401)
            with ThreadPoolExecutor(max_workers=6) as pool:
                responses = list(pool.map(lambda n:request(la if n%2 else lb,"POST",target_b if n%2 else target_a),range(6)))
            assert sorted(code for code,_ in responses) == [201,409,409,409,409,409],responses
            link = next(body for code,body in responses if code==201)
            lid = "/"+str(link["id"])
            assert link["link_type"]=="relates_to"
            assert {link["source_issue"]["id"],link["target_issue"]["id"]}=={issue_a["id"],issue_b["id"]}
            assert call(la+lid)==call(lb+lid)
            listed = call(la)
            assert [x["id"] for x in listed]==[issue_b["id"]]
            assert listed[0]["issue_link_id"]==link["id"] and listed[0]["link_created_at"]==listed[0]["link_updated_at"]
            call(pa+"/members","POST",{"user_id":reporter["id"],"access_level":20},201)
            assert call(la,user="reporter")==[]
            call(la+lid,expected=404,user="reporter")
            call(la+lid,"DELETE",expected=404,user="reporter")
            call(pb+"/members","POST",{"user_id":reporter["id"],"access_level":20},201)
            assert call(la,user="reporter")[0]["id"]==issue_b["id"]
            call(pb+"/members/"+str(reporter["id"]),"DELETE",expected=204)
            assert call(la,user="reporter")==[]
            call(la+lid,expected=404,user="reporter")
            call(pb+"/members","POST",{"user_id":reporter["id"],"access_level":20},201)
            assert call(lb+lid,"DELETE",user="reporter")["id"]==link["id"]
            assert call(la)==[] and call(lb)==[]
            call(la,"POST",target_b,user="reporter",expected=201)

            with sync_playwright() as pw:
                browser = pw.chromium.launch(executable_path=env["CHROMIUM"])
                page = browser.new_page(http_credentials={"username":"owner","password":tokens["owner"]},locale="en-US")
                page.goto(base+"/owner/first/-/work_items/1")
                expect(page.locator("#work-link-count")).to_have_text("1")
                page.locator("#work-link-toggle").click()
                expect(page.locator("#work-link-list")).to_contain_text("Target")
                page.get_by_test_id("remove-work-item-link").click()
                expect(page.locator("#work-link-count")).to_have_text("0")
                page.get_by_test_id("link-item-add-button").click()
                page.get_by_test_id("work-item-token-select-input").fill(base+"/owner/second/-/work_items/1")
                page.get_by_test_id("link-work-item-button").click()
                expect(page.locator("#work-link-list a")).to_have_text("Target")
                browser.close()
            record = call(la)[0]["issue_link_id"]
            call(pb+"/archive","POST",expected=201)
            assert call(la)[0]["issue_link_id"]==record
            call(la+"/"+str(record),"DELETE",expected=404)
            call(la,"POST",target_b,409)

if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="issue-links-") as tmp: checks(Path(tmp),os.environ.copy())
    print("PASS: reciprocal issue links, role filtering and revocation, duplicates, archived target and issue browser workflow")
