"""Review a private fork under its upstream project using real Git, Git LFS and python-gitlab."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time

import gitlab
from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


def urlsplit_review(url):
    from urllib.parse import urlsplit
    location=urlsplit(url)
    project, iid = location.path.strip("/").split("/-/merge_requests/")
    return f"/api/projects/{project}/reviews/{iid}"


def branch_merge_request(base, token, project):
    query = """
    query getBranchMergeRequest($projectPath: ID!, $sourceBranch: String!, $targetBranch: String!) {
      project(fullPath: $projectPath) {
        id
        userPermissions { createMergeRequestFrom createMergeRequestIn }
        defaultMergeRequestTarget @gl_introduced(version: "19.5.0") {
          id
          userPermissions { createMergeRequestIn }
        }
        mergeRequests(state: opened, sourceBranches: [$sourceBranch], targetBranches: [$targetBranch], first: 1) {
          nodes { id webPath }
        }
        sourcedMergeRequests(state: opened, sourceBranches: [$sourceBranch], first: 1)
          @gl_introduced(version: "19.5.0") { nodes { id webPath } }
        forkedFrom { id }
      }
    }
    """
    variables = {"projectPath": project.path_with_namespace, "sourceBranch": "main", "targetBranch": "main"}
    status, data = smoke.api(base, "/api/graphql", "Bearer " + token, "POST", {"query": query, "variables": variables})
    payload = json.loads(data)
    assert status == 200 and not payload.get("errors"), payload.get("errors")
    return payload["data"]["project"]


def exercise(root):
    live,restored=root/"live",root/"restored"
    live.mkdir()
    restored.mkdir()
    env=os.environ|{"GIT_CONFIG_GLOBAL":str(root/"gitconfig"),"GIT_CONFIG_NOSYSTEM":"1",
                    "GIT_AUTHOR_NAME":"Author","GIT_COMMITTER_NAME":"Author",
                    "GIT_AUTHOR_EMAIL":"author@local.invalid","GIT_COMMITTER_EMAIL":"author@local.invalid",
                    "GIT_TERMINAL_PROMPT":"0"}
    smoke.git(env,"lfs","install","--skip-repo")
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","author","viewer","outside")}
        auth={u:smoke.auth(u,t) for u,t in tokens.items()}
        with smoke.application(live,env) as base:
            clients={u:gitlab.Gitlab(base,private_token=t) for u,t in tokens.items()}
            for c in clients.values():c.auth()
            owner,author=clients["owner"],clients["author"]
            target=owner.projects.create({"name":"target","initialize_with_readme":True,"merge_method":None})
            for name in ["author","viewer"]:
                target.members.create({"user_id":clients[name].user.id,"access_level":20})
            readable=author.projects.get(target.id)
            src=author.projects.get(readable.forks.create({"path":"copy"}).id)
            assert smoke.api(base,f"/api/v4/projects/{src.id}",auth["owner"])[0]==404
            unrelated=author.projects.create({"name":"unrelated","initialize_with_readme":True})
            work=root/"work"
            smoke.git(env,"clone",src.http_url_to_repo,work,credentials=auth["author"])
            def git(*args):
                return smoke.git(env,*args,cwd=work,credentials=auth["author"]).stdout.strip().decode()
            def refs(project, user, branch="main"):
                return smoke.git(env,"ls-remote",project.http_url_to_repo,branch,credentials=auth[user]).stdout.split()[0].decode()
            original=git("rev-parse","HEAD")
            git("lfs","install","--local")
            git("lfs","track","*.bin")
            content=b"privately submitted asset\0"*4200
            (work/"asset.bin").write_bytes(content)
            git("add",".")
            git("commit","-m","Propose asset")
            git("push","origin","main")
            first=git("rev-parse","HEAD")
            path=f"/api/v4/projects/{src.id}/merge_requests"
            data={"title":"Cross-project review","target_project_id":target.id,"source_branch":"main","target_branch":"main"}
            assert smoke.api(base,path,auth["author"],"POST",data|{"target_project_id":unrelated.id})[0]==400
            assert smoke.api(base,path,auth["owner"],"POST",data)[0]==404
            assert smoke.api(base,path,auth["author"],"POST",data|{"remove_source_branch":True})[0]==400
            # Metadata escalation is ignored for the reader on the target.
            mr=src.mergerequests.create(data|{"labels":"outside-role","assignee_id":owner.user.id,"milestone_id":999999})
            assert (mr.source_project_id,mr.target_project_id,mr.project_id,mr.iid,mr.sha)==(src.id,target.id,target.id,1,first)
            assert mr.assignee is None and mr.milestone is None and mr.labels==[]
            assert src.mergerequests.list()==[] and len(target.mergerequests.list())==1
            assert target.mergerequests.get(mr.iid).web_url.startswith(target.web_url+"/-/merge_requests/")
            # CE's commit list must find an outgoing review on its actual
            # target without exposing that target to a fork-only reporter.
            source = branch_merge_request(base, tokens["author"], src)
            assert source["userPermissions"]["createMergeRequestFrom"]
            assert source["forkedFrom"]["id"] == source["defaultMergeRequestTarget"]["id"] == f"gid://gitlab/Project/{target.id}"
            assert source["defaultMergeRequestTarget"]["userPermissions"]["createMergeRequestIn"]
            assert source["mergeRequests"]["nodes"] == []
            assert [node["webPath"] for node in source["sourcedMergeRequests"]["nodes"]] == [mr.web_url.removeprefix(base)]
            src.members.create({"user_id": clients["outside"].user.id, "access_level": 20})
            restricted = branch_merge_request(base, tokens["outside"], src)
            assert not restricted["userPermissions"]["createMergeRequestFrom"]
            assert restricted["forkedFrom"] is None and restricted["defaultMergeRequestTarget"] is None
            assert restricted["sourcedMergeRequests"]["nodes"] == []
            src.members.delete(clients["outside"].user.id)
            route=f"/api/v4/projects/{target.id}/merge_requests/{mr.iid}"
            def api(suffix="", user="owner", method="GET", payload=None):
                return smoke.api(base,route+suffix,auth[user],method,payload)
            assert api(user="outside")[0]==404
            assert api("/merge","author","PUT",{"sha":first})[0]==401
            assert api("/merge",method="PUT",payload={"sha":first,"should_remove_source_branch":True})[0]==400
            assert [c.id for c in target.mergerequests.get(mr.iid).commits()]==[first]
            diffs=json.loads(api("/diffs?unidiff=true","viewer")[1])
            legacy=target.mergerequests.get(mr.iid).changes(unidiff=True,access_raw_diffs=True)
            assert legacy["changes"]==diffs and legacy["overflow"] is False and legacy["sha"]==first
            assert legacy["source_project_id"]==src.id and legacy["target_project_id"]==target.id
            assert any(d["new_path"]=="asset.bin" and hashlib.sha256(content).hexdigest() in d["diff"] for d in diffs)
            assert api("/notes","viewer","POST",{"body":"Reviewed the proposed asset"})[0]==201
            assert json.loads(api("/approvals","author")[1])["user_can_approve"]
            assert api("/approve","author","POST",{"sha":first})[0]==201
            assert api("/approve","viewer","POST",{"sha":first})[0]==403
            assert api("/approve",method="POST",payload={"sha":first})[0]==201
            # Advance only the proposed branch. The target has no direct rights to the fork.
            (work/"change.txt").write_text("Second revision\n")
            git("add",".")
            git("commit","-m","Revise the proposal")
            git("push","origin","main")
            current=git("rev-parse","HEAD")
            assert target.mergerequests.list(state="opened",source_branch="main")[0].sha==current
            assert target.mergerequests.get(mr.iid).sha==current
            assert not json.loads(api("/approvals","author")[1])["approved"]
            assert api("/approve",method="POST",payload={"sha":first})[0]==409
            assert api("/approve",method="POST",payload={"sha":current})[0]==201
            assert api("/merge",method="PUT",payload={"sha":first,"base_sha":original})[0]==409
            assert refs(target,"owner")==original
            # A coincident branch name in the target must never replace the true source.
            target.protectedbranches.get("main").delete()
            target.protectedbranches.create({"name":"main","push_access_level":0,"merge_access_level":40})
            assert api("/merge",method="PUT",payload={"sha":current,"base_sha":original})[0]==200
            assert api("/merge",method="PUT",payload={"sha":current,"base_sha":original})[0]==200
            assert refs(target,"owner")==refs(src,"author")==current
            assert b"refs/forge/" not in smoke.git(env,"ls-remote",target.http_url_to_repo,credentials=auth["viewer"]).stdout
            clone=root/"integrated"
            smoke.git(env,"clone",target.http_url_to_repo,clone,credentials=auth["viewer"])
            assert (clone/"asset.bin").read_bytes()==content
            smoke.git(env,"lfs","fsck",cwd=clone)
            # A new fork MR can be submitted from a one-branch repository on the web.
            git("commit","--allow-empty","-m","Web proposal")
            git("push","origin","main")
            web_sha=git("rev-parse","HEAD")
            with sync_playwright() as driver:
                browser=driver.chromium.launch(executable_path=env.get("CHROMIUM","chromium"))
                page=browser.new_page()
                sign_in(page,base,"author",password(env,"author"))
                page.goto(src.web_url+"?view=reviews")
                expect(page).to_have_url(src.web_url+"/-/merge_requests")
                page.get_by_test_id("new-merge-request-button").click()
                source=page.locator('[data-qa-compare-side="source"]')
                source.get_by_test_id("base-dropdown-toggle").click()
                page.get_by_role("option",name="main",exact=True).click()
                page.locator(".js-target-project").click()
                page.get_by_role("option",name=target.path_with_namespace,exact=True).click()
                page.get_by_test_id("compare-branches-button").click()
                form=page.locator("#new_merge_request")
                expect(form.locator("#merge_request_target_project_id")).to_have_value(str(target.id))
                expect(form.locator('[name="merge_request[target_branch]"]')).to_have_value("main")
                expect(form.locator("#merge_request_force_remove_source_branch")).to_be_disabled()
                form.get_by_test_id("issuable-form-title-field").fill("Created in Chromium")
                form.get_by_test_id("issuable-create-button").click()
                page.wait_for_url(target.web_url+"/-/merge_requests/2")
                expect(page.get_by_role("heading",name="Created in Chromium",exact=True)).to_be_visible()
                expect(page.locator("main").get_by_role("link",name="main",exact=True).first).to_have_attribute("href","/author/copy/-/tree/main")
                browser.close()
            web=target.mergerequests.get(2)
            assert web.sha==web_sha and web.source_project_id==src.id
            addressed=f"/api/v4/projects/{target.id}/merge_requests/{web.iid}"
            assert smoke.api(base,addressed,auth["author"],"PUT",{"title":"Updated by submitter"})[0]==200
            assert smoke.api(base,addressed,auth["author"],"PUT",{"labels":"private-privilege"})[0]==403
            native=urlsplit_review(web.web_url)
            assert smoke.api(base,native,auth["author"],"PUT",{"state_event":"close"})[0]==204
            assert target.mergerequests.get(web.iid).state=="closed"
            replacement=src.mergerequests.create(data|{"title":"Replacement request"})
            assert smoke.api(base,native,auth["author"],"PUT",{"state_event":"reopen"})[0]==409
            assert target.mergerequests.get(web.iid).state=="closed"
            target.mergerequests.update(replacement.iid,{"state_event":"close"})
            git("commit","--allow-empty","-m","Source moved while the request was closed")
            git("push","origin","main")
            web_sha=git("rev-parse","HEAD")
            assert smoke.api(base,native,auth["author"],"PUT",{"state_event":"reopen"})[0]==204
            assert target.mergerequests.get(web.iid).sha==web_sha
            # Distinct histories can merge with a two-parent commit.
            target.branches.create({"branch":"integration","ref":"main"})
            smoke.git(env,"switch","-c","integration",cwd=clone)
            (clone/"upstream.txt").write_text("Target-only change\n")
            smoke.git(env,"add",".",cwd=clone)
            smoke.git(env,"commit","-m","Target advances",cwd=clone)
            smoke.git(env,"push","origin","integration",cwd=clone,credentials=auth["owner"])
            divergent=refs(target,"owner","integration")
            git("switch","-c","proposed")
            (work/"source.txt").write_text("Source-only change\n")
            git("add",".");git("commit","-m","Fork advances");git("push","origin","proposed")
            proposed=git("rev-parse","HEAD")
            diverged=src.mergerequests.create(data|{"source_branch":"proposed","target_branch":"integration","title":"Diverged branches"})
            accept=f"/api/v4/projects/{target.id}/merge_requests/{diverged.iid}/merge"
            assert smoke.api(base,accept,auth["owner"],"PUT",{"sha":proposed,"base_sha":divergent})[0]==409
            git("push","origin",":proposed")
            # The push worker closes the MR after Git acknowledges deletion.
            check=urlsplit_review(diverged.web_url)+"/mergeability"
            deadline=time.monotonic()+10
            while True:
                blocked=json.loads(smoke.api(base,check,auth["owner"])[1])
                if blocked["status"]!="source_unavailable" or time.monotonic()>=deadline:
                    break
                time.sleep(.05)
            assert blocked["status"]=="closed"
            assert smoke.api(base,accept,auth["owner"],"PUT",{"sha":proposed,"strategy":"merge_commit"})[0]==409
            # Deleting a source branch closes the MR. Recreating it requires an explicit reopen.
            git("push","origin","proposed")
            assert target.mergerequests.get(diverged.iid).state=="closed"
            target.mergerequests.update(diverged.iid,{"state_event":"reopen"})
            status,body=smoke.api(base,accept,auth["owner"],"PUT",{"sha":proposed,"base_sha":divergent,"strategy":"merge_commit"})
            assert status==200,(status,body)
            smoke.git(env,"fetch","origin","integration",cwd=clone,credentials=auth["viewer"])
            parents=smoke.git(env,"show","-s","--format=%P","FETCH_HEAD",cwd=clone).stdout.decode().strip().split()
            assert parents==[divergent,proposed] and refs(src,"author","proposed")==proposed
            # Detaching the source prevents publishing into the former parent.
            src.delete_fork_relation()
            response=smoke.api(base,f"/api/v4/projects/{target.id}/merge_requests/2/merge",auth["owner"],"PUT",{"sha":web_sha})
            assert response[0]==409,response
            assert target.mergerequests.get(web.iid).state=="closed"
            assert {r.iid for r in target.mergerequests.list(state="closed")}=={web.iid,replacement.iid}
            assert target.mergerequests.get(mr.iid).state=="merged"
            src.create_fork_relation(target.id)
            assert smoke.api(base,addressed,auth["author"],"PUT",{"state_event":"reopen"})[0]==409
            assert target.mergerequests.get(web.iid).state=="closed"
            assert refs(target,"owner")==current
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:
            owner=gitlab.Gitlab(base,private_token=tokens["owner"])
            target=owner.projects.get(target.id)
            after=target.mergerequests.get(1)
            assert after.source_project_id==src.id and after.merge_commit_sha==current and after.state=="merged"
            assert after.approvals.get().approved_by[0]["user"]["username"]=="owner"
            assert after.notes.list()[0].body=="Reviewed the proposed asset"
            clone=root/"restored-checkout"
            smoke.git(env,"clone",target.http_url_to_repo,clone,credentials=auth["viewer"])
            assert (clone/"asset.bin").read_bytes()==content
    print("PASS: private fork MR, source and target identities, upstream IID, GitLab client and Chromium, same-named branches, stale SHA, discussion and independent LFS, protected merge, receipt replay and restore")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-fork-reviews-") as tmp:
        exercise(Path(tmp))
