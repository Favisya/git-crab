"""Run required and optional manual jobs and a tolerated failure with an unmodified shell Runner."""
import argparse
import json
import subprocess
import time
from uuid import uuid4

from run import disposable_server, smoke


def exercise(root,env,base,token):
    def api(path,method="GET",data=None,status=200):
        code,raw=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
        assert code==status,(method,path,code,status)
        return json.loads(raw) if raw and code<400 else None

    def wait(check):
        deadline=time.monotonic()+45
        while time.monotonic()<deadline:
            value=check()
            if value:return value
            time.sleep(.25)
        raise TimeoutError("job or pipeline did not reach expected state")

    tag="manual-job-"+uuid4().hex[:12]
    project=api("/projects","POST",{"name":tag,"initialize_with_readme":True},201)
    scope="/projects/"+str(project["id"])
    def seed(branch,contents):
        row=api(scope+"/repository/commits","POST",{"branch":branch,"start_branch":"main","commit_message":"Exercise "+branch,
                "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":f"default: {{tags: [{tag}]}}\n"+contents}]},201)
        pipe=wait(lambda:api(scope+"/pipelines?sha="+row["id"]))[0]
        return scope+"/pipelines/"+str(pipe["id"]),row["id"]

    def jobs(path):
        return {j["name"]:j for j in api(path+"/jobs")}

    def play(job,status=200):
        return api(scope+"/jobs/"+str(job["id"])+"/play","POST",status=status)

    path,head=seed("gate","""stages: [setup, warning, verify]
optional:
  stage: setup
  when: manual
  script: exit 4
approval:
  stage: setup
  when: manual
  allow_failure: false
  script: echo "$CI_COMMIT_SHA" > approved.txt
  artifacts: {paths: [approved.txt]}
warning:
  stage: warning
  allow_failure: true
  script: exit 5
verify:
  stage: verify
  script: cat approved.txt
""")
    wait(lambda:api(path)["status"]=="manual")
    initial=jobs(path)
    assert {n:j["status"] for n,j in initial.items()}=={"optional":"manual","approval":"manual","warning":"created","verify":"created"}
    assert initial["optional"]["allow_failure"] and not initial["approval"]["allow_failure"] and initial["warning"]["allow_failure"]
    play(initial["verify"],400)
    started=play(initial["approval"])
    assert started["id"]==initial["approval"]["id"]
    play(initial["approval"],400)
    registered=api("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type","tag_list":[tag],"run_untagged":False},201)
    renv={"HOME":str(root),"LANG":"C.UTF-8","PATH":env["PATH"],"CI_SERVER_URL":base,"CONFIG_FILE":str(root/"config.toml"),
          "RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    def runner(args,register=False):
        proc=subprocess.run([env["GITLAB_RUNNER"],*args],cwd=root,env=renv|({"CI_SERVER_TOKEN":registered["token"]} if register else {}),
                            timeout=150,capture_output=True)
        assert proc.returncode==0,(args[0],proc.returncode)
    def execute(n):
        runner(["run-single","-r","manual","--max-builds",str(n),"--wait-timeout","35"])
    try:
        runner(["register","--non-interactive","--executor","shell","--name","manual"],True)
        execute(3)
        wait(lambda:api(path)["status"]=="success")
        complete=jobs(path)
        assert complete["warning"]["status"]=="failed" and complete["verify"]["status"]=="success"
        code,trace=smoke.api(base,"/api/v4"+scope+"/jobs/"+str(complete["verify"]["id"])+"/trace","Bearer "+token)
        assert code==200 and head.encode() in trace
        play(initial["optional"])
        execute(1)
        wait(lambda:api(path)["status"]=="success" and jobs(path)["optional"]["status"]=="failed")
        detached,_=seed("optional","stages: [a, b]\none: {stage: a, when: manual, script: echo one}\ntwo: {stage: b, when: manual, script: echo two}\n")
        wait(lambda:api(detached)["status"]=="skipped")
        assert all(j["status"]=="manual" and j["allow_failure"] for j in jobs(detached).values())
    finally:
        api("/runners/"+str(registered["id"]),"DELETE",status=204)
    print("PASS: required approval, single play, optional manual and automatic failures, two-stage artifact, optional-only pipeline skipped")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='ci-manual-') as (root, env, base, user, token):
        exercise(root,env,base,token)
