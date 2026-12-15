"""Verify SHA-pinned local CI includes and inherited jobs with the official shell Runner."""
import argparse
import subprocess
import time
from uuid import uuid4

from run import api, disposable_server, smoke


def wait(check):
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(.25)
    raise TimeoutError("Pipeline did not reach its expected state")


def exercise(root, env, base, token):
    tag = "compose-"+uuid4().hex[:12]
    def call(path, method="GET", data=None, status=200):
        code, result = api(base, token, path, method, data)
        assert code == status, (method, path, status, code)
        return result
    project = call("/projects","POST",{"name":tag,"initialize_with_readme":True},201)
    scope = "/projects/"+str(project["id"])
    root_ci = f"""include:
  - local: /config/entry.yml
  - local: '/steps/**/*.yml'
default: {{tags: [{tag}]}}
run:
  extends: [.base, .second]
  variables: {{OVERRIDE: root}}
"""
    def command(version):
        return f"test \"$OVERRIDE/$FIRST/$SECOND\" = root/first/second && echo composed-{version}-$CI_COMMIT_SHA"
    files = {".gitlab-ci.yml":root_ci,
             "config/entry.yml":"include: /templates/common.yml\n",
             "templates/common.yml":".base:\n  variables: {OVERRIDE: lowest, FIRST: first}\n  script: exit 1\n",
             "steps/deep/base.yml":".second:\n  variables: {OVERRIDE: next, SECOND: second}\n  script: "+command("one")+"\n",
             "steps/build.yml":"build: {stage: build, script: echo build}\n",
             "steps/excluded.yaml":"wrong: {script: exit 1}\n"}
    def commit(actions, branch="main"):
        d={"branch":branch,"commit_message":"Compose at "+uuid4().hex[:6],"actions":actions}
        if branch!="main": d["start_branch"]="main"
        sha=call(scope+"/repository/commits","POST",d,201)["id"]
        pipeline=wait(lambda: call(scope+"/pipelines?sha="+sha))[0]
        return sha, scope+"/pipelines/"+str(pipeline["id"])
    one, old_pipe = commit([{"action":"create", "file_path":k, "content":v} for k,v in files.items()])
    def jobs(path):
        return {j["name"]:j for j in call(path+"/jobs")}
    assert set(wait(lambda: jobs(old_pipe)))=={"run","build"}
    registered = call("/user/runners","POST",{"runner_type":"project_type","project_id":project["id"],
                                               "tag_list":[tag],"run_untagged":False},201)
    ctx = {"PATH":env["PATH"],"HOME":str(root),"LANG":"C.UTF-8","CI_SERVER_URL":base,
           "CONFIG_FILE":str(root/"runner.toml"),"RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    def runner(*args, register=False):
        result=subprocess.run([env["GITLAB_RUNNER"],*args], cwd=root,env=ctx|({"CI_SERVER_TOKEN":registered["token"]} if register else {}),
                              capture_output=True,timeout=120)
        assert result.returncode==0,(args[0],result.returncode)
    def execute(count):
        runner("run-single","-r","compose","--max-builds",str(count),"--wait-timeout","25")
    def verify(path,version,sha):
        wait(lambda:call(path)["status"]=="success")
        job=jobs(path)["run"]
        code,trace=smoke.api(base,"/api/v4"+scope+"/jobs/"+str(job["id"])+"/trace","Bearer "+token)
        assert code==200 and ("composed-"+version+"-"+sha).encode() in trace
        return job
    try:
        runner("register","--non-interactive","--executor","shell","--name","compose",register=True)
        execute(2)
        previous=verify(old_pipe,"one",one)
        changed=files["steps/deep/base.yml"].replace(command("one"), command("two"))
        two,new_pipe=commit([{"action":"update","file_path":"steps/deep/base.yml","content":changed}])
        execute(2)
        assert two!=one
        verify(new_pipe,"two",two)
        call(scope+"/jobs/"+str(previous["id"])+"/retry","POST",status=201)
        execute(1)
        assert verify(old_pipe,"one",one)["id"]!=previous["id"]
        for branch,config in (("missing","include: absent.yml"),("cycle","include: .gitlab-ci.yml"),
                              ("wrong-extension","include: README.md")):
            _,bad=commit([{"action":"update","file_path":".gitlab-ci.yml","content":config+"\n"}],branch)
            wait(lambda:call(bad)["status"]=="failed")
            assert jobs(bad)=={}
    finally:
        call("/runners/"+str(registered["id"]),"DELETE",status=204)
    print("PASS: nested and wildcard local includes, ordered multi-parent inheritance, root variable overrides, pinned checkout and scripts on old retry, missing, cyclic and non-YAML includes")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='local-includes-') as (root, env, base, user, token):
        exercise(root,env,base,token)
