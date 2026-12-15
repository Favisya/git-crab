"""Run a same-pipeline dependency graph and verify artifact selection with the official GitLab Runner."""
import argparse
import subprocess
import time
from uuid import uuid4

from run import api, disposable_server, smoke


def until(check):
    end=time.monotonic()+50
    while time.monotonic()<end:
        value=check()
        if value:
            return value
        time.sleep(.25)
    raise TimeoutError("Dependency graph did not reach expected status")


def exercise(root,env,base,token):
    tag="needs-"+uuid4().hex[:12]
    def call(path,method="GET",data=None,status=200):
        code,body=api(base,token,path,method,data)
        assert code==status,(path,method,code,status)
        return body
    project=call("/projects","POST",{"name":tag,"initialize_with_readme":True},201)
    project_id=project["id"]
    scope="/projects/"+str(project_id)
    def seed(branch,config):
        commit=call(scope+"/repository/commits","POST",{"branch":branch,"start_branch":"main","commit_message":"Exercise "+branch,
            "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":f"default: {{tags: [{tag}]}}\n"+config}]},201)
        pipeline=until(lambda:call(scope+"/pipelines?sha="+commit["id"]))[0]
        return scope+"/pipelines/"+str(pipeline["id"]),commit["id"]
    def jobs(path):
        return {j["name"]:j for j in call(path+"/jobs?per_page=100")}
    def states(path):
        return {n:j["status"] for n,j in jobs(path).items()}
    path,sha=seed("graph",'''stages: [gate, build, deploy]
approval:
  stage: gate
  when: manual
  allow_failure: false
  script: echo approved
producer:
  stage: build
  needs: []
  script: echo "$CI_COMMIT_SHA" > payload
  artifacts: {paths: [payload]}
consumer:
  stage: build
  needs: [producer]
  script: test "$(cat payload)" = "$CI_COMMIT_SHA" && echo "artifact-$CI_COMMIT_SHA"
metadata:
  stage: deploy
  needs: [{job: producer, artifacts: false}, {job: absent, optional: true}]
  script: test ! -e payload
finish:
  stage: deploy
  script: echo complete
''')
    initial=until(lambda:(s if (s:=states(path)).get("producer")=="pending" and s.get("approval")=="manual" else None))
    assert initial=={"approval":"manual","producer":"pending","consumer":"created","metadata":"created","finish":"created"},initial
    registered=call("/user/runners","POST",{"runner_type":"project_type","project_id":project_id,"tag_list":[tag],"run_untagged":False},201)
    renv={"PATH":env["PATH"],"LANG":"C.UTF-8","HOME":str(root),"CONFIG_FILE":str(root/"runner.toml"),
          "CI_SERVER_URL":base,"RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    def runner(*args,register=False):
        proc=subprocess.run([env["GITLAB_RUNNER"],*args],cwd=root,env=renv|({"CI_SERVER_TOKEN":registered["token"]} if register else {}),capture_output=True,timeout=135)
        assert proc.returncode==0,(args[0],proc.returncode)
    def execute(n):
        runner("run-single","-r","graph","--max-builds",str(n),"--wait-timeout","25")
    try:
        runner("register","--non-interactive","--executor","shell","--name","graph",register=True)
        execute(3)
        until(lambda:states(path).get("metadata")=="success")
        assert states(path)=={"approval":"manual","producer":"success","metadata":"success","consumer":"success","finish":"created"},states(path)
        until(lambda:call(path)["status"]=="manual")
        completed=jobs(path)
        status,trace=smoke.api(base,"/api/v4"+scope+"/jobs/"+str(completed["consumer"]["id"])+"/trace","Bearer "+token)
        assert status==200 and ("artifact-"+sha).encode() in trace
        call(scope+"/jobs/"+str(completed["approval"]["id"])+"/play","POST")
        execute(2)
        until(lambda:call(path)["status"]=="success")
        retry=call(scope+"/jobs/"+str(completed["consumer"]["id"])+"/retry","POST",status=201)
        execute(1)
        assert until(lambda:call(scope+"/jobs/"+str(retry["id"]))["status"]=="success")
        assert retry["id"]!=completed["consumer"]["id"]
        optional,_=seed("optional", """stages: [a,b,c]
gate: {stage: a, when: manual, script: echo gate}
down: {stage: b, needs: [gate], script: echo down}
leaf: {stage: c, needs: [down], script: echo leaf}
""")
        until(lambda:states(optional)=={"gate":"manual","down":"skipped","leaf":"skipped"})
        gate=jobs(optional)["gate"]
        call(scope+"/jobs/"+str(gate["id"])+"/play","POST")
        until(lambda:states(optional)=={"gate":"pending","down":"created","leaf":"created"})
        execute(3)
        until(lambda:all(s=="success" for s in states(optional).values()))
        failed,_=seed("failure","""stages: [a,b]
bad: {stage: a, script: exit 1}
ok: {stage: a, script: echo ok}
bad-child: {stage: b, needs: [bad], script: echo blocked}
ok-child: {stage: b, needs: [ok], script: echo independent}
""")
        execute(3)
        until(lambda:states(failed)=={"bad":"failed","bad-child":"skipped","ok":"success","ok-child":"success"})
        assert call(failed)["status"]=="failed"
    finally:
        call("/runners/"+str(registered["id"]),"DELETE",status=204)
    print("PASS: later-stage immediate job, same-stage dependency artifact, disabled artifact transfer, optional absent job, required manual barrier, real checkout and successful retry; optional manual chain reactivation and independent execution after peer failure")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='forge-needs-') as (root, env, base, user, token):
        exercise(root,env,base,token)
