"""Custom two-parent commit messages, exact retries, and no-op merge rejection."""
import json
import os
from pathlib import Path
import tempfile
import gitlab
from playwright.sync_api import sync_playwright
import smoke


def exercise(root):
    env=os.environ|{"GIT_AUTHOR_NAME":"A","GIT_COMMITTER_NAME":"A","GIT_AUTHOR_EMAIL":"a@test.invalid","GIT_COMMITTER_EMAIL":"a@test.invalid"}
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(root,env) as base:
            project=gitlab.Gitlab(base,private_token=token).projects.create({"name":"messages","initialize_with_readme":True})
            checkout=root/"clone"
            smoke.git(env,"clone",project.http_url_to_repo,checkout,credentials=auth)
            def git(*args):
                return smoke.git(env,*args,cwd=checkout,credentials=auth).stdout.decode().strip()
            initial=git("rev-parse","HEAD")
            git("commit","--allow-empty","-m","Proposed")
            git("push","origin","HEAD:topic")
            head=git("rev-parse","HEAD")
            def create(branch):
                project.branches.create({"branch":branch,"ref":initial})
                return project.mergerequests.create({"source_branch":"topic","target_branch":branch,"title":"Proposal"})
            def merge(mr,payload,suffix=""):
                return smoke.api(base,f"/api/v4/projects/{project.id}/merge_requests/{mr.iid}/merge"+suffix,auth,"PUT",payload)
            mr=create("manual")
            message="Integrate proposal\n\nТема и подробности"
            payload={"strategy":"merge_commit","merge_commit_message":message,"sha":head,"base_sha":initial}
            assert merge(mr,payload|{"merge_commit_message":" "})[0]==400
            assert merge(mr,payload|{"merge_commit_message":"x"*4097})[0]==400
            assert merge(mr,payload|{"strategy":"fast_forward"})[0]==400
            assert merge(mr,payload,"?merge_commit_message=Different")[0]==400
            status,response=merge(mr,payload)
            assert status==200,response
            result=json.loads(response)["merge_commit_sha"]
            git("fetch","origin")
            assert git("show","-s","--format=%B",result)==message
            assert git("show","-s","--format=%P",result).split()==[initial,head]
            assert merge(mr,payload)[0]==200
            assert merge(mr,payload|{"merge_commit_message":"Another message"})[0]==409
            web=create("web")
            with sync_playwright() as playwright:
                browser=playwright.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page=browser.new_page(http_credentials={"username":"owner","password":token,"origin":base})
                page.goto(web.web_url)
                page.get_by_label("Способ слияния").select_option("merge_commit")
                page.get_by_label("Сообщение коммита слияния").fill("From Chromium")
                page.get_by_role("button",name="Слить изменения").click()
                page.get_by_text("Слит · topic → web",exact=False).wait_for()
                browser.close()
            assert project.commits.get(project.branches.get("web").commit["id"]).title=="From Chromium"
            same=create("caught-up")
            git("push","origin","HEAD:caught-up")
            assert merge(same,{"sha":head,"base_sha":head,"should_remove_source_branch":True})[0]==409
            assert project.mergerequests.get(same.iid).state=="opened" and project.branches.get("topic").commit["id"]==head
    print("PASS: native browser and v4 multiline custom merge messages, Git parents and content, precise retry, stale/no-op target preserves source")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-merge-message-") as temp:
        exercise(Path(temp))
