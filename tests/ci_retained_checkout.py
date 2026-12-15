"""An official Runner checks out a queued private commit after the branch is gone and Git GC ran."""
from pathlib import Path
import argparse
from uuid import uuid4
import json
import os
import subprocess
import sys
import tempfile
import time

sys.path.insert(0,str(Path(__file__).resolve().parent/"compat"))
from run import server,smoke


def exercise(root,env,base,user,token,with_local_gc,deleted):
    def api(path,method="GET",data=None,status=200):
        code,raw=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
        assert code==status,(path,code)
        return json.loads(raw) if raw else None
    proj=api("/projects","POST",{"name":"pinned-ci-"+uuid4().hex[:10],"initialize_with_readme":True},201)
    scope="/projects/"+str(proj["id"])
    client=root/"client"
    url=base+"/"+proj["path_with_namespace"]+".git"
    cred=smoke.auth(user,token)
    smoke.git(env,"clone",url,str(client),credentials=cred)
    def git(*args,**kwargs):
        return smoke.git(env,*args,cwd=client,credentials=cred,**kwargs)
    git("config","user.name","CI QA");git("config","user.email","qa@example.invalid")
    git("switch","-c","temporary")
    (client/".gitlab-ci.yml").write_text("build:\n  tags: [local-queue]\n  script:\n    - test \"$(git rev-parse HEAD)\" = \"$CI_COMMIT_SHA\"\n    - echo \"retained-$CI_COMMIT_SHA\"\n")
    (client/"queued.txt").write_text("This commit is on the temporary branch only.\n")
    git("add",".");git("commit","-m","Queue the original SHA")
    git("push","origin","temporary")
    sha=git("rev-parse","HEAD").stdout.decode().strip()
    def wait(fn):
        for _ in range(120):
            value=fn()
            if value:return value
            time.sleep(.2)
        raise AssertionError("state did not converge")
    pipeline=wait(lambda:api(scope+"/pipelines?sha="+sha))[0]
    if deleted:
        git("push","origin","--delete","temporary")
        assert b'temporary' not in git("ls-remote","--heads",url).stdout
    else:
        git("rm",".gitlab-ci.yml");git("commit","-m","Move the branch without creating another pipeline")
        git("push","origin","temporary")
        assert git("rev-parse","HEAD").stdout.decode().strip()!=sha
    assert b'refs/forge' not in git("ls-remote",url).stdout
    if with_local_gc:
        bare=next((root/"repos").glob("*.git"))
        def local(*args):return smoke.git(env,"--git-dir",str(bare),*args).stdout
        # All reachable public refs have lost this commit, while GC still preserves the pipeline's private pin.
        if deleted: assert local("branch","--contains",sha)==b""
        local("reflog","expire","--expire=now","--all")
        local("gc","--prune=now")
        assert local("cat-file","-t",sha)==b"commit\n"
    r=api("/user/runners","POST",{"project_id":proj["id"],"runner_type":"project_type","tag_list":["local-queue"],"run_untagged":False},201)
    runner=env["GITLAB_RUNNER"];config=root/"config.toml"
    runenv={"HOME":str(root),"PATH":env["PATH"],"CONFIG_FILE":str(config),"CI_SERVER_URL":base,
            "RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    try:
        registration=subprocess.run([runner,"register","--non-interactive","--executor","shell","--name","queued"],
                   cwd=root,env=runenv|{"CI_SERVER_TOKEN":r["token"]},capture_output=True,timeout=35)
        assert registration.returncode==0
        result=subprocess.run([runner,"run-single","-r","queued","--max-builds","1","--wait-timeout","35"],
                              env=runenv,cwd=root,capture_output=True,timeout=100)
        assert result.returncode==0
        def terminal():
            detail=api(scope+"/pipelines/"+str(pipeline["id"]))
            return detail if detail["status"] in ("failed","success","skipped","canceled") else None
        detail=wait(terminal)
        assert detail["status"]==("failed" if deleted else "success"),detail["status"]
        jobs=api(scope+"/pipelines/"+str(pipeline["id"])+"/jobs")
        status,body=smoke.api(base,"/api/v4"+scope+"/jobs/"+str(jobs[0]["id"])+"/trace","Bearer "+token)
        assert status==200
        if deleted:
            assert b"couldn't find remote ref refs/heads/temporary" in body, "Expected the same missing branch as CE"
        else:
            assert ("retained-"+sha).encode() in body
    finally:
        api("/runners/"+str(r["id"]),"DELETE",status=204)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("--base");args=p.parse_args()
    for deleted in (False,True):
        with tempfile.TemporaryDirectory(prefix="forge-queued-checkout-") as tmp:
            root,env=Path(tmp),os.environ.copy()
            with server(root,env,args.base) as (base,user,token):exercise(root,env,base,user,token,not args.base,deleted)
    print("PASS: moved branch checked out the exact queued SHA; deleted branch reports missing source ref"+("" if args.base else "; pinned object survived Git GC"))
