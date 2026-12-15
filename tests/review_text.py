#!/usr/bin/env python3
"""Pause a real merge before Git commits and change which issue the MR closes."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import shutil
import tempfile

import issue_recovery
import smoke


def exercise(root, env):
    shim = root/"bin"
    shim.mkdir()
    ready, resume = root/"waiting", root/"resume"
    real_git = shlex.quote(shutil.which("git"))
    (shim/"git").write_text(f"""#!/bin/sh
if [ "$3" = update-ref ]; then
    input=$(mktemp)
    cat > "$input"
    if grep -q '^create refs/forge/merged/' "$input" && [ ! -f {shlex.quote(str(resume))} ]; then
        touch {shlex.quote(str(ready))}
        for i in $(seq 1 160); do
            [ -f {shlex.quote(str(resume))} ] && break
            sleep .05
        done
    fi
    {real_git} "$@" < "$input"
    rc=$?
    rm -f "$input"
    exit "$rc"
fi
exec {real_git} "$@"
""")
    (shim/"git").chmod(0o700)
    env=env|{"GIT_AUTHOR_NAME":"Review","GIT_AUTHOR_EMAIL":"review@example.invalid",
             "GIT_COMMITTER_NAME":"Review","GIT_COMMITTER_EMAIL":"review@example.invalid"}
    with smoke.cluster(root,env) as dsn:
        native=env|{"DATABASE_URL":dsn}
        creds={u:smoke.auth(u,smoke.run(smoke.BINARY,"create-user",u,env=native).stdout.decode().strip())
               for u in ["owner","author","peer"]}
        issues="/api/v4/projects/owner%2Fdemo/issues"
        mrs="/api/v4/projects/owner%2Fdemo/merge_requests"
        with issue_recovery.server(root,native|{"PATH":str(shim)+":"+env["PATH"]}) as (proc,base):
            def call(path,who="owner",method="GET",body=None,want=200):
                code,data=smoke.api(base,path,creds[who],method,body)
                assert code==want,(path,want,code,data[:240])
                return json.loads(data) if data and code<400 else None
            call("/api/projects",method="POST",body={"name":"demo"},want=201)
            for user in ["author","peer"]:
                call("/api/projects/owner/demo/members/"+user,method="PUT",body={"role":"writer"},want=204)
            for title in ["Old target","New target"]:
                call(issues,method="POST",body={"title":title},want=201)
            local=root/"copy"
            remote=base+"/owner/demo.git"
            smoke.git(native,"init","-b","main",str(local))
            smoke.git(native,"commit","--allow-empty","-m","Base",cwd=local)
            smoke.git(native,"push",remote,"main",cwd=local,credentials=creds["owner"])
            smoke.git(native,"commit","--allow-empty","-m","Feature",cwd=local)
            smoke.git(native,"push",remote,"HEAD:refs/heads/feature",cwd=local,credentials=creds["owner"])
            head=smoke.git(native,"rev-parse","HEAD",cwd=local).stdout.decode().strip()
            mr=call(mrs,"author","POST",{"title":"Old title","source_branch":"feature","target_branch":"main",
                    "description":"Closes #1","labels":"review-race"},201)
            path=mrs+"/"+str(mr["iid"])
            call(path,"peer","PUT",{"title":"Permission check","add_labels":"forbidden edit"},403)
            assert call(path)["labels"]==["review-race"]
            call(path,"author","PUT",{"title":"  "},400)
            call(path,"author","PUT",{"state_event":"close"})
            call(path,"owner","PUT",{"title":"Closed edit"},409)
            assert call(path)["title"]=="Old title"
            call(path,"owner","PUT",{"state_event":"reopen"})
            merge={"sha":head,"strategy":"merge_commit"}
            with ThreadPoolExecutor(3) as pool:
                pending=pool.submit(call,path+"/merge","owner","PUT",merge,409)
                try:
                    smoke.wait_for(ready.is_file,proc,root/"closure-server.log")
                    assert [i["iid"] for i in call(path+"/closes_issues")]==[1]
                    # Independent saves may interleave. Each changes only the submitted field.
                    updates=[pool.submit(call,path,who,"PUT",fields) for who,fields in
                             [("author",{"description":"Fixes #2"}),("owner",{"title":"Reviewed title"})]]
                    for update in updates: update.result(timeout=5)
                    assert call(path,"author","PUT",{"draft":True})["draft"]
                finally:
                    resume.touch()
                pending.result(timeout=10)
            assert [i["iid"] for i in call(path+"/closes_issues")]==[2]
            assert all(call(issues+"/"+str(n))["state"]=="opened" for n in (1,2))
            waiting=call(path)
            assert waiting["draft"] and waiting["work_in_progress"] and waiting["title"]=="Draft: Reviewed title"
            native_item=call("/api/projects/owner/demo/reviews")["items"][0]
            native_path="/api/projects/owner/demo/reviews/"+native_item["id"]
            assert not call(native_path)["can_merge"]
            assert call(native_path+"/mergeability")["status"]=="draft"
            call(native_path+"/merge","owner","POST",call(native_path)["revisions"],405)
            call(path+"/merge","owner","PUT",merge,405)
            assert [r["iid"] for r in call(mrs+"?draft=True")]==[mr["iid"]]
            assert call(mrs+"?wip=no")==[] and call(mrs+"?wip=yes")[0]["draft"]
            call(mrs+"?draft=true&wip=no",want=400)
            for prefix in ("(dRaFt) ","[DRAFT] ", "Draft: [Draft] "):
                assert call(path,"author","PUT",{"title":prefix+"Reviewed title"})["draft"]
            ready_review=call(path,"owner","PUT",{"draft":False})
            assert ready_review["title"]=="Reviewed title" and not ready_review["draft"]
            assert call(mrs+"?draft=true")==[] and call(mrs+"?wip=no")[0]["iid"]==mr["iid"]
            assert call(path+"/merge","owner","PUT",merge)["state"]=="merged"
            assert call(issues+"/1")["state"]=="opened" and call(issues+"/2")["state"]=="closed"
            assert [r["iid"] for r in call(issues+"/2/related_merge_requests")]==[mr["iid"]]
            assert call(issues+"/1/related_merge_requests")==[]
            call(path,"owner","PUT",{"title":"Late edit","description":"Fixes #1","add_labels":"late"},409)
            assert call(path)["labels"]==["review-race"]
            assert call(mrs.rsplit("/",1)[0]+"/labels/review-race?with_counts=true")["open_merge_requests_count"]==0
            bare,=(root/"repos").glob("*.git")
            assert smoke.git(native,"--git-dir",str(bare),"log","-1","--format=%s","main").stdout.strip()==b"Reviewed title"
            smoke.git(native,"--git-dir",str(bare),"fsck","--full")
    print("PASS: edits race a paused Git merge; retry uses the new subject and closes only the new issue; completed MR is immutable")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-review-text-") as tmp:
        exercise(Path(tmp),os.environ.copy())
