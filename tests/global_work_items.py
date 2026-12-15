"""Compare global issue scopes and run the browser dashboard through filtering and browser history."""
import argparse
import json
import os
import secrets
import tempfile
from pathlib import Path
from urllib.parse import urlencode

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def contract(base,owner,reader):
    def call(path,user=owner,method="GET",body=None,status=200):
        result,raw=smoke.api(base,"/api/v4"+path,"Bearer "+user if user else None,method,body)
        assert result==status,(method,path,result,status)
        return json.loads(raw) if raw else None
    author=call("/user");assignee=call("/user",reader)
    marker="global-filter-"+secrets.token_hex(5)
    project=call("/projects",method="POST",body={"name":marker,"visibility":"private"},status=201)
    path="/projects/"+str(project["id"])
    call(path+"/members",method="POST",body={"user_id":assignee["id"],"access_level":30},status=201)
    label="triage-"+marker
    call(path+"/labels",method="POST",body={"name":label,"color":"#223344"},status=201)
    def make(title,by,attrs):
        return call(path+"/issues",by,"POST",{"title":marker+" "+title}|attrs,201)
    mine=make("open",owner,{"assignee_ids":[assignee["id"]],"labels":label})
    theirs=make("closed",reader,{"assignee_ids":[author["id"]]})
    call(path+"/issues/"+str(theirs["iid"]),method="PUT",body={"state_event":"close"})
    def query(by,query=None,expected=None):
        values={"search":marker}|(query or {})
        rows=call("/issues?"+urlencode(values),by)
        got=set(row["id"] for row in rows)
        if expected is not None:assert got==set(expected),(values,got,expected)
        return rows
    query(owner,{},[mine["id"]]);query(reader,{"scope":"assigned_to_me"},[mine["id"]])
    query(reader,{"scope":"all"},[mine["id"],theirs["id"]])
    query(owner,{"scope":"all","author_username":assignee["username"],"state":"closed"},[theirs["id"]])
    query(owner,{"scope":"all","author_id":author["id"],"labels":label,"assignee_username":assignee["username"]},[mine["id"]])
    query(owner,{"scope":"all","assignee_id":"None"},[])
    query(None,{"scope":"all"},[])
    first,second=[query(owner,{"scope":"all","order_by":"created_at","sort":"asc","per_page":"1","page":p}) for p in (1,2)]
    assert first[0]["id"]==mine["id"] and second[0]["id"]==theirs["id"]
    counts=call("/issues_statistics?"+urlencode({"scope":"all","search":marker}))["statistics"]["counts"]
    assert counts=={"all":2,"opened":1,"closed":1},counts
    return marker,label,project,mine,assignee["username"]


def browser_checks(base,password,user,marker,label,project,issue,assignee):
    with sync_playwright() as driver:
        browser=driver.chromium.launch(executable_path=os.environ["CHROMIUM"])
        page=browser.new_page(locale="en-US")
        work_item_session.sign_in(page,base,user,password)
        page.goto(base+"/dashboard/issues")
        expect(page.locator("#global-work-message")).to_have_text("Please select at least one filter to see results")
        assert "/dashboard/work_items?sort=created_date&state=opened" in page.url
        form=page.locator("#global-work-filter")
        form.get_by_test_id("filtered-search-term-input").fill(marker)
        form.get_by_test_id("search-button").click()
        expect(page.locator("#global-work-list li")).to_have_count(1)
        form.get_by_label("Add filter").click()
        form.get_by_role("button",name="Label",exact=True).click()
        page.locator("#global-token-value input").fill(label)
        page.locator("#global-token-value button").first.click()
        expect(page.locator("#global-work-tokens")).to_contain_text(label)
        page.locator("#global-work-states a").filter(has_text="Closed").click()
        expect(page.locator("#global-work-message")).to_contain_text("No results found")
        page.go_back()
        expect(page.locator("#global-work-list a")).to_have_text(issue["title"])
        page.reload()
        expect(page.locator("#global-work-tokens")).to_contain_text(label)
        page.locator("#global-work-list a").click()
        expect(page.locator("#issue-title")).to_have_text(issue["title"])
        page.goto(base+"/dashboard/issues?assignee_username="+assignee)
        expect(page.locator("#global-work-list a").filter(has_text=marker)).to_have_count(1)
        assert "assignee_username[]=" in page.url
        browser.close()


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--base",help="Disposable CE or Forge server, two authorized users")
    args=p.parse_args()
    if args.base:
        contract(args.base,os.environ["GLOBAL_ISSUES_OWNER_TOKEN"],os.environ["GLOBAL_ISSUES_READER_TOKEN"])
    else:
        with tempfile.TemporaryDirectory(prefix="global-work-items-") as tmp:
            env=os.environ.copy();root=Path(tmp)
            with smoke.cluster(root,env) as db:
                env["DATABASE_URL"]=db
                owner,reader=[smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","reader")]
                with smoke.application(root,env) as base:
                    fixture=contract(base,owner,reader)
                    browser_checks(base,work_item_session.password(env,"owner"),"owner",*fixture)
    print("PASS: global issue scopes, visibility, filtering, pagination and statistics" +
          (", Chromium dashboard, history and issue links" if not args.base else ""))
if __name__=="__main__":
    main()
