"""Move a live private repository between namespaces using python-gitlab, Chromium and Git."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import tempfile
import time
from urllib.parse import urlsplit

import gitlab
import lfs
import smoke
from playwright.sync_api import sync_playwright
from work_item_session import password, sign_in


def exercise(root,env):
    live, restored=root/"live", root/"restored";live.mkdir();restored.mkdir()
    env=env|{"GIT_AUTHOR_NAME":"User","GIT_AUTHOR_EMAIL":"local@example.invalid",
             "GIT_COMMITTER_NAME":"User","GIT_COMMITTER_EMAIL":"local@example.invalid","GIT_TERMINAL_PROMPT":"0"}
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        users=["owner","oldmember","incoming","direct","maint","outside"]
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in users}
        auth={u:smoke.auth(u,t) for u,t in tokens.items()}
        with smoke.application(live,env) as base:
            gl={u:gitlab.Gitlab(base,private_token=t) for u,t in tokens.items()}
            for c in gl.values():c.auth()
            owner=gl["owner"]
            source=owner.groups.create({"name":"Source","path":"source"})
            destination=owner.groups.create({"name":"Destination","path":"destination"})
            nested=owner.groups.create({"name":"Nested","path":"nested","parent_id":destination.id})
            for g,name,role in [(source,"oldmember",30),(source,"maint",40),(destination,"incoming",30)]:
                g.members.create({"user_id":gl[name].user.id,"access_level":role})
            code=owner.projects.create({"name":"Code","path":"code","namespace_id":source.id,"initialize_with_readme":True})
            code.members.create({"user_id":gl["direct"].user.id,"access_level":20})
            lost=code.issues.create({"title":"Old group owner","assignee_id":gl["oldmember"].user.id})
            kept=code.issues.create({"title":"Direct grant","assignee_id":gl["direct"].user.id})
            old=code.http_url_to_repo
            clone=root/"clone"
            smoke.git(env,"clone",old,clone,credentials=auth["oldmember"])
            smoke.git(env,"commit","--allow-empty","-m","feature",cwd=clone)
            smoke.git(env,"push","origin","HEAD:feature",cwd=clone,credentials=auth["oldmember"])
            sha=smoke.git(env,"rev-parse","HEAD",cwd=clone).stdout.strip()
            mr=code.mergerequests.create({"title":"Move with project","source_branch":"feature","target_branch":"main",
                                          "assignee_id":gl["oldmember"].user.id})
            code.protectedbranches.create({"name":"stable/*","push_access_level":40})
            key,_=smoke.register_key(live,env,base,"oldmember",auth["oldmember"])
            host=smoke.run("ssh-keygen","-y","-f",live/"repos/.forge-ssh-host-key",env=env).stdout
            (live/"known-hosts").write_bytes(b"forge-test "+host)
            ssh=smoke.ssh_context(live,env,key)
            port=urlsplit(code.ssh_url_to_repo).port
            ticket=json.loads(smoke.run(*shlex.split(ssh["GIT_SSH_COMMAND"]),"-p",str(port),"git@127.0.0.1",
                                 "git-lfs-authenticate","source/code.git","download",env=ssh).stdout)
            batch=ticket["href"]+"/objects/batch"
            def lfs_check():
                return lfs.request(batch,ticket["header"]["Authorization"],"POST",{"operation":"download","objects":[]})[0]
            assert lfs_check()==200
            def move(user,target):
                return smoke.api(base,f"/api/v4/projects/{code.id}/transfer",auth[user],"PUT",{"namespace":target})[0]
            assert move("maint",nested.id)==403
            assert move("outside",nested.id)==404
            loc=f"/api/v4/projects/{code.id}/transfer_locations"
            assert smoke.api(base,loc,auth["maint"])[0]==403 and smoke.api(base,loc,auth["outside"])[0]==404
            first=owner.http_list(f"/projects/{code.id}/transfer_locations",get_all=True,query_data={"per_page":1})
            assert {g["id"] for g in first}=={destination.id,nested.id}
            found=json.loads(smoke.api(base,loc+"?search=nested",auth["owner"])[1])
            assert [g["full_path"] for g in found]==[nested.full_path]
            nested.project_creation_level="noone";nested.save()
            assert json.loads(smoke.api(base,loc+"?search=nested",auth["owner"])[1])==[]
            assert move("owner",nested.id)==403
            nested.project_creation_level="maintainer";nested.save()
            owner.groups.create({"name":"Collision","path":"code","parent_id":destination.id})
            assert move("owner",destination.id)==409
            assert owner.projects.get(code.id).namespace["id"]==source.id
            # Git has authorized the old group's writer. Hold its actual ref transaction
            # and check that the namespace transfer waits for publication before changing access.
            hooks=next((live/"repos").glob("*/pre-receive")).parent
            hold=root/"hold";hold.touch()
            started=root/"publishing"
            hook=hooks/"reference-transaction"
            hook.write_text("#!/bin/sh\nif [ \"$1\" = prepared ]; then\n"
                            +"  touch "+shlex.quote(str(started))+"\n"
                            +"  while [ -e "+shlex.quote(str(hold))+" ]; do sleep .03; done\nfi\n")
            hook.chmod(0o700)
            with ThreadPoolExecutor(2) as pool:
                writing=pool.submit(smoke.git,env,"push",old,"HEAD:refs/heads/before-move",cwd=clone,credentials=auth["oldmember"])
                try:
                    for _ in range(230):
                        if started.exists():break
                        time.sleep(.025)
                    else:raise AssertionError("push did not reach publication")
                    moving=pool.submit(code.transfer,nested.id)
                    for _ in range(150):
                        sql="SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock' AND query LIKE '%FOR UPDATE OF p%'"
                        if int(smoke.run("psql","-XAtq",db,"-c",sql,env=env).stdout)>0:break
                        time.sleep(.025)
                    else:raise AssertionError("transfer did not wait for active publication")
                finally:
                    hold.unlink(missing_ok=True)
                writing.result();moving.result()
            hook.unlink()
            now=owner.projects.get(code.id)
            assert now.namespace["id"]==nested.id and now.path_with_namespace=="destination/nested/code"
            assert owner.projects.get("source/code").id==code.id
            assert smoke.git(env,"ls-remote",old,"feature",credentials=auth["direct"]).stdout.split()[0]==sha
            assert smoke.git(env,"ls-remote",old,credentials=auth["oldmember"],check=False).returncode
            assert smoke.git(ssh,"ls-remote",code.ssh_url_to_repo,check=False).returncode and lfs_check()==404
            assert now.issues.get(lost.iid).assignee is None and now.mergerequests.get(mr.iid).assignee is None
            assert now.issues.get(kept.iid).assignee["id"]==gl["direct"].user.id
            assert gl["incoming"].projects.get(code.id).protectedbranches.get("stable/*").name=="stable/*"
            with sync_playwright() as driver:
                browser=driver.chromium.launch(executable_path=env.get("CHROMIUM") or "chromium")
                page=browser.new_page()
                sign_in(page,base,"owner",password(env,"owner"))
                page.goto(code.web_url+"?view=settings")
                page.wait_for_url(now.web_url+"/edit")
                page.get_by_role("button",name="Expand Advanced").click()
                page.get_by_role("button",name="Select namespace").click()
                page.get_by_test_id("user-transfer-locations").get_by_text("owner",exact=True).click()
                page.get_by_test_id("transfer-project-button").click()
                page.get_by_test_id("confirm-danger-field").fill(now.path_with_namespace)
                page.get_by_test_id("confirm-danger-modal-button").click()
                page.wait_for_url(base+"/owner/code/edit")
                page.get_by_test_id("general-settings-form").wait_for()
                browser.close()
            assert owner.projects.get("destination/nested/code").id==code.id
            assert owner.projects.get("source/code").id==code.id
            assert smoke.git(env,"ls-remote",old,credentials=auth["incoming"],check=False).returncode
            reused=owner.projects.create({"name":"New repository","path":"code","namespace_id":source.id,"initialize_with_readme":True})
            assert owner.projects.get("source/code").id==reused.id!=code.id
            assert smoke.git(env,"ls-remote",old,"feature",credentials=auth["oldmember"]).stdout==b""
            # Old LFS credentials are bound to the original project UUID.
            assert lfs_check()==404
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--source",root/"backup","--repos",restored/"repos",env=env)
        with smoke.application(restored,env) as base:
            owner=gitlab.Gitlab(base,private_token=tokens["owner"])
            assert owner.projects.get("destination/nested/code").id==code.id
            assert owner.projects.get("source/code").id==reused.id
            assert smoke.git(env,"ls-remote",base+"/destination/nested/code.git","feature",credentials=auth["direct"]).stdout.split()[0]==sha
    print("PASS: project transfer via SDK and browser, namespace policy, inherited and direct roles, protected refs, issue/MR assignees, HTTP/SSH/LFS ACL, old routes, path reuse and backup restore")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-move-") as tmp:
        exercise(Path(tmp),os.environ.copy())
