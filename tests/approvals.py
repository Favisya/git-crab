"""Optional CE approvals attached to an observed revision, including real pushes and restore."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

import gitlab
from playwright.sync_api import sync_playwright
import smoke


def exercise(root):
    live, restored = root/"live", root/"restored"
    live.mkdir()
    restored.mkdir()
    env = os.environ | {"GIT_AUTHOR_NAME":"A","GIT_COMMITTER_NAME":"A",
                        "GIT_AUTHOR_EMAIL":"a@test.invalid","GIT_COMMITTER_EMAIL":"a@test.invalid"}
    with smoke.cluster(live,env) as dsn:
        env["DATABASE_URL"] = dsn
        tokens = {name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip()
                  for name in ("owner","dev","viewer","outside")}
        auth = {name:smoke.auth(name,t) for name,t in tokens.items()}
        with smoke.application(live,env) as base:
            clients = {name:gitlab.Gitlab(base,private_token=t) for name,t in tokens.items()}
            for client in clients.values():
                client.auth()
            project = clients["owner"].projects.create({"name":"review","initialize_with_readme":True})
            for name,level in [("dev",30),("viewer",20)]:
                project.members.create({"user_id":clients[name].user.id,"access_level":level})
            clone = root/"clone"
            smoke.git(env,"clone",project.http_url_to_repo,clone,credentials=auth["dev"])
            def git(*args):
                return smoke.git(env,*args,cwd=clone,credentials=auth["dev"]).stdout.decode().strip()
            initial = git("rev-parse","HEAD")
            def push(message):
                git("commit","--allow-empty","-m",message)
                git("push","origin","HEAD:change")
                return git("rev-parse","HEAD")
            head = push("First revision")
            mr = clients["dev"].projects.get(project.id).mergerequests.create(
                {"source_branch":"change","target_branch":"main","title":"Review these changes"})
            route = f"/api/v4/projects/{project.id}/merge_requests/{mr.iid}"
            def request(suffix,actor="owner",method="GET",data=None):
                return smoke.api(base,route+suffix,auth[actor],method,data)
            def state(actor="owner"):
                code,body=request("/approvals",actor)
                assert code==200,(code,body)
                return json.loads(body)
            admin = project.mergerequests.get(mr.iid)
            assert state()=={"approved":False,"approved_by":[],"user_can_approve":True,"user_has_approved":False}
            assert not state("viewer")["user_can_approve"] and request("/approvals","outside")[0]==404
            assert request("/approve","viewer","POST",{"sha":head})[0]==403
            assert request("/approve","owner","POST",{"sha":initial})[0]==409
            assert request("/unapprove","owner","POST")[0]==404
            assert project.mergerequests.get(mr.iid).approve(sha=head)["user_has_approved"]
            assert request("/approve","owner","POST")[0]==401
            assert clients["dev"].projects.get(project.id).mergerequests.get(mr.iid).approve()["approved"]
            assert len(mr.approvals.get().approved_by)==2
            project.mergerequests.get(mr.iid).unapprove()
            assert not state()["user_has_approved"] and state("dev")["user_has_approved"]
            with sync_playwright() as playwright:
                browser=playwright.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page=browser.new_page(http_credentials={"username":"owner","password":tokens["owner"],"origin":base})
                page.goto(mr.web_url)
                page.get_by_role("button",name="Одобрить изменения").click()
                page.get_by_role("button",name="Отозвать одобрение").wait_for()
                assert "owner" in page.locator("#approval-status").inner_text()
                page.get_by_role("button",name="Отозвать одобрение").click()
                page.get_by_role("button",name="Одобрить изменения").wait_for()
                next_head=push("Second revision")
                page.get_by_role("button",name="Одобрить изменения").click()
                page.locator("#notice",has_text="409").wait_for()
                assert request("/approvals?sha="+head)[0]==409
                assert not state()["approved"]
                browser.close()
            assert request("/approve?sha="+head,"owner","POST",{"sha":next_head})[0]==400
            assert request("/approve","owner","POST",{"publish_review":True})[0]==400
            # A new revision gives each reviewer one vote even if two clients submit together.
            with ThreadPoolExecutor(2) as pool:
                futures=[pool.submit(request,"/approve","dev","POST",{"sha":next_head}) for _ in range(2)]
                assert sorted(f.result()[0] for f in futures)==[201,401]
            assert request("/unapprove","dev","POST",{"sha":head})[0]==409
            assert state("dev")["user_has_approved"]
            admin.assignee_id=clients["viewer"].user.id
            admin.save()
            assert state("viewer")["user_can_approve"]
            assert request("/approve","viewer","POST",{"sha":next_head})[0]==201
            project.members.delete(clients["viewer"].user.id)
            assert request("/unapprove","viewer","POST")[0]==404
            assert {e["user"]["username"] for e in state()["approved_by"]}=={"viewer","dev"}
            project.branches.create({"branch":"optional","ref":initial})
            other=project.mergerequests.create({"source_branch":"change","target_branch":"optional","title":"No approvals required"})
            other.merge(sha=next_head)
            assert project.branches.get("optional").commit["id"]==next_head
            admin.merge(sha=next_head,should_remove_source_branch=True)
            assert state("dev")["user_has_approved"] and not state()["user_can_approve"]
            assert request("/unapprove","dev","POST")[0]==404
            assert request("/approve","owner","POST")[0]==409
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.run(smoke.BINARY,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:
            saved=state("dev")
            assert saved["user_has_approved"] and len(saved["approved_by"])==2
            assert all(entry["approved_at"] for entry in saved["approved_by"])
    print("PASS: CE approvals and withdrawal with python-gitlab and Chromium, stale SHA, concurrent votes, target membership and assignment changes, optional merge, retained votes after source deletion and backup restore")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-approvals-") as folder:
        exercise(Path(folder))
