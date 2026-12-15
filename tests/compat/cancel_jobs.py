"""Check queued pipeline cancellation and a real shell Runner's graceful active job cancellation."""
import argparse
import json
import subprocess
import time
from uuid import uuid4

from run import disposable_server, smoke


def exercise(root, env, base, token):
    def api(path, method="GET", data=None, expected=200):
        status, raw = smoke.api(base, "/api/v4" + path, "Bearer " + token, method, data)
        assert status == expected, (method, path, status, expected)
        return json.loads(raw) if raw else None

    def wait(check, seconds=70):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            result = check()
            if result:
                return result
            time.sleep(.3)
        raise AssertionError("CI state did not converge")

    tag = "cancel-" + uuid4().hex[:12]
    project = api("/projects", "POST", {"name":tag, "initialize_with_readme":True}, 201)
    scope = "/projects/" + str(project["id"])
    config = (f"default:\n  tags: [{tag}]\nstages: [test, deploy]\nactive:\n  stage: test\n"
              "  script:\n    - echo work-started-$CI_JOB_ID\n    - sleep 80\n"
              "    - echo work-ended-$CI_JOB_ID\n"
              "  after_script: echo cleanup-observed-$CI_JOB_STATUS\n"
              "later:\n  stage: deploy\n  script: echo later\n")
    commit = api(scope + "/repository/commits", "POST", {"branch":"main","commit_message":"Cancellation fixture",
                 "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]},201)
    rows = wait(lambda: api(scope + "/pipelines?sha=" + commit["id"]))
    queued = scope + "/pipelines/" + str(rows[0]["id"])
    wait(lambda: any(job["status"]=="pending" for job in api(queued + "/jobs")))
    api(queued + "/cancel", "POST")
    wait(lambda: api(queued)["status"] == "canceled")
    assert {j["status"] for j in api(queued + "/jobs")} == {"canceled"}
    assert api(queued + "/cancel","POST")["status"] == "canceled"
    manual = api(scope + "/pipeline", "POST", {"ref":"main"}, 201)
    pipeline = scope + "/pipelines/" + str(manual["id"])
    runner = api("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type",
                  "tag_list":[tag],"run_untagged":False},201)
    renv={"HOME":str(root),"PATH":env["PATH"],"LANG":"C.UTF-8","CI_SERVER_URL":base,"CI_SERVER_TOKEN":runner["token"],
          "CONFIG_FILE":str(root/"config.toml"),"RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    binary=env["GITLAB_RUNNER"]
    proc=None
    try:
        res=subprocess.run([binary,"register","--non-interactive","--executor","shell","--name","cancel-test"],env=renv,cwd=root,
                           capture_output=True,timeout=35)
        assert res.returncode == 0
        del renv["CI_SERVER_TOKEN"]
        proc=subprocess.Popen([binary,"run-single","-r","cancel-test","--max-builds","1","--wait-timeout","35"],
                              env=renv,cwd=root,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        job=wait(lambda:next((j for j in api(pipeline+"/jobs") if j["name"]=="active" and j["status"]=="running"),None))
        jobpath=scope+"/jobs/"+str(job["id"])
        def trace():
            code, data=smoke.api(base,"/api/v4"+jobpath+"/trace","Bearer "+token)
            return data if code==200 else b""
        wait(lambda:("work-started-"+str(job["id"])).encode() in trace())
        canceled=api(jobpath+"/cancel","POST",expected=201)
        assert canceled["status"] in ("canceling","canceled"),canceled["status"]
        wait(lambda: api(pipeline)["status"]=="canceled")
        assert proc.wait(timeout=32)==0
        wait(lambda: b"cleanup-observed-canceled" in trace())
        assert ("work-ended-"+str(job["id"])).encode() not in trace()
        jobs={j["name"]:j["status"] for j in api(pipeline+"/jobs")}
        assert jobs=={"active":"canceled","later":"skipped"},jobs
        assert api(jobpath+"/cancel","POST",expected=201)["status"]=="canceled"
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=5)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait()
        api("/runners/"+str(runner["id"]),"DELETE",expected=204)
    print("PASS: queued pipeline canceled twice, running shell interrupted, canceled after_script trace retained, downstream stage skipped")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='job-cancel-') as (root, env, base, user, token):
        exercise(root,env,base,token)
