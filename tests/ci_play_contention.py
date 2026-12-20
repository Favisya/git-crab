"""Check play serialization, authorization and checkout identity for a manual job using ordinary Git."""
import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import tempfile
import time

import smoke
import work_item_session


def run(root, browser=False):
    env=os.environ.copy()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        tokens={n:smoke.run(smoke.BINARY,"create-user",n,env=env).stdout.decode().strip() for n in ("owner","writer","reader")}
        with smoke.application(root,env) as base:
            def request(path,method="GET",data=None,user="owner"):
                return smoke.api(base,"/api/v4"+path,"Bearer "+tokens[user],method,data)
            def api(path,method="GET",data=None,user="owner",expect=200):
                status,raw=request(path,method,data,user)
                assert status==expect,(path,status,expect)
                return json.loads(raw) if raw else None
            project=api("/projects","POST",{"name":"manual","initialize_with_readme":True},expect=201)
            scope="/projects/"+str(project["id"])
            members="/api/projects/owner/manual/members/"
            for username,role in (("writer","writer"),("reader","reader")):
                assert smoke.api(base,members+username,smoke.auth("owner",tokens["owner"]),"PUT",{"role":role})[0]==204
            config="gate: {when: manual, allow_failure: false, script: echo go}\n"
            api(scope+"/repository/commits","POST",{"branch":"topic","start_branch":"main","commit_message":"Manual approval",
                "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]},expect=201)
            deadline=time.monotonic()+20
            while not (jobs:=api(scope+"/jobs")):
                assert time.monotonic()<deadline
                time.sleep(.1)
            job=jobs[0]
            play=scope+"/jobs/"+str(job["id"])+"/play"
            assert request(play,"POST",user="reader")[0]==403
            api(scope+"/protected_branches","POST",{"name":"topic","push_access_level":40,"merge_access_level":40},expect=201)
            assert request(play,"POST",user="writer")[0]==403
            api(scope+"/protected_branches/topic","DELETE",expect=204)
            with concurrent.futures.ThreadPoolExecutor(6) as pool:
                codes=list(pool.map(lambda _:request(play,"POST",user="writer")[0],range(6)))
            assert sorted(codes)==[200]+[400]*5,codes
            assert len(api(scope+"/jobs"))==1
            reg=api("/user/runners","POST",{"runner_type":"project_type","project_id":project["id"],"run_untagged":True},expect=201)
            code,raw=smoke.api(base,"/api/v4/jobs/request",None,"POST",{"token":reg["token"],"system_id":"s_123456789012"})
            assert code==201
            claim=json.loads(raw)
            assert job["id"]==claim["id"] and next(v["value"] for v in claim["variables"] if v["key"]=="GITLAB_USER_LOGIN")=="writer"
            checkout=smoke.auth("gitlab-ci-token",claim["token"])
            url=project["http_url_to_repo"]
            smoke.git(env,"ls-remote",url,credentials=checkout)
            assert smoke.api(base,members+"writer",smoke.auth("owner",tokens["owner"]),"DELETE")[0]==204
            assert smoke.git(env,"ls-remote",url,credentials=checkout,check=False).returncode
            if browser:
                from playwright.sync_api import sync_playwright, expect
                pipeline=api(scope+"/pipeline","POST",{"ref":"topic"},expect=201)
                pending=api(scope+"/pipelines/"+str(pipeline["id"])+"/jobs")[0]
                with sync_playwright() as driver:
                    client=driver.chromium.launch(executable_path=os.environ.get("CHROMIUM"))
                    try:
                        page=client.new_page(locale="ru-RU")
                        work_item_session.sign_in(page,base,"owner",work_item_session.password(env,"owner"))
                        page.goto(base+"/owner/manual?job="+str(pending["id"]))
                        expect(page).to_have_url(base+"/owner/manual/-/jobs/"+str(pending["id"]))
                        with page.expect_response(lambda r: r.request.method=="POST" and "jobPlay" in (r.request.post_data or "")) as played:
                            page.get_by_test_id("run-manual-job-btn").click()
                        result = played.value.json()
                        assert not result.get("errors") and not result["data"]["jobPlay"]["errors"]
                        page.reload()
                        expect(page.get_by_test_id("job-name")).to_contain_text("gate")
                        expect(page.get_by_test_id("run-manual-job-btn")).to_have_count(0)
                        assert api(scope+"/jobs/"+str(pending["id"]))["status"]=="pending"
                    finally:
                        client.close()
                print("PASS: Chromium played a blocking job and displayed its persisted pending state")
    print("PASS: protected ref and reporter denied, six plays enqueue once, real checkout follows the initiating user's current role")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="play-contention-") as tmp:run(Path(tmp),args.browser)
