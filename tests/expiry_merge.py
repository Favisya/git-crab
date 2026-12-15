"""Expire the requester's role between merge computation and the final protected-branch check."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shlex
import shutil
import tempfile

import gitlab
import smoke


def exercise(root):
    arm,waiting,resume=(root/s for s in ("arm","computing","resume"))
    scripts=root/"bin"
    scripts.mkdir()
    git=scripts/"git"
    quote=lambda path:shlex.quote(str(path))
    git.write_text(f"""#!/bin/sh
if [ "$3" = merge-tree ] && [ -f {quote(arm)} ]; then
    touch {quote(waiting)}
    for n in $(seq 1 500); do [ -e {quote(resume)} ] && break; sleep .03; done
fi
exec {quote(shutil.which("git"))} "$@"
""")
    git.chmod(0o700)
    env=os.environ|{"PATH":str(scripts)+":"+os.environ["PATH"],"GIT_AUTHOR_NAME":"Author","GIT_COMMITTER_NAME":"Author",
                    "GIT_AUTHOR_EMAIL":"author@test.invalid","GIT_COMMITTER_EMAIL":"author@test.invalid"}
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","approver")}
        auth={u:smoke.auth(u,t) for u,t in tokens.items()}
        today,future=smoke.run("psql","-XAtq",db,"-c","SELECT d,d+4 FROM (SELECT (statement_timestamp() AT TIME ZONE 'UTC')::date AS d) days",env=env).stdout.decode().strip().split("|")
        with smoke.application(root,env,with_process=True) as (base,proc):
            admin=gitlab.Gitlab(base,private_token=tokens["owner"])
            approver=gitlab.Gitlab(base,private_token=tokens["approver"])
            approver.auth()
            uid=approver.user.id
            group=admin.groups.create({"name":"team","path":"team"})
            project=admin.projects.create({"name":"demo","namespace_id":group.id,"initialize_with_readme":True})
            project.protectedbranches.get("main").delete()
            project.protectedbranches.create({"name":"main","merge_access_level":40,"push_access_level":0})
            group.members.create({"user_id":uid,"access_level":30})
            project.members.create({"user_id":uid,"access_level":40,"expires_at":future})
            local=root/"client"
            smoke.git(env,"clone",project.http_url_to_repo,local,credentials=auth["owner"])
            def oid():
                return smoke.git(env,"rev-parse","HEAD",cwd=local).stdout.decode().strip()
            first=oid()
            smoke.git(env,"commit","--allow-empty","-m","Candidate",cwd=local)
            head=oid()
            smoke.git(env,"push","origin","HEAD:topic",cwd=local,credentials=auth["owner"])
            review=project.mergerequests.create({"title":"Candidate","source_branch":"topic","target_branch":"main"})
            endpoint=f"/api/v4/projects/{project.id}/merge_requests/{review.iid}/merge"
            params={"sha":head,"base_sha":first,"strategy":"merge_commit"}
            def tip():
                return smoke.git(env,"ls-remote",project.http_url_to_repo,"main",credentials=auth["owner"]).stdout.decode().split()[0]
            arm.touch()
            with ThreadPoolExecutor(1) as threads:
                attempt=threads.submit(smoke.api,base,endpoint,auth["approver"],"PUT",params)
                try:
                    smoke.wait_for(waiting.is_file,proc,root/"app.log")
                    project.members.update(uid,{"access_level":40,"expires_at":today})
                    assert project.members_all.get(uid).access_level==30
                finally:
                    resume.touch()
                code,body=attempt.result()
                assert code==403,(code,body)
            assert tip()==first and project.mergerequests.get(review.iid).state=="opened"
            assert smoke.api(base,endpoint,auth["owner"],"PUT",params)[0]==200
            commit=tip()
            assert commit not in (first,head)
            parents=project.commits.get(commit).parent_ids
            assert parents==[first,head],parents
    print("PASS: expiration during Git merge computation downgrades a Maintainer to Developer; protected target stays at its original SHA until an authorized merge")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-expiry-merge-") as tmp:
        exercise(Path(tmp))
