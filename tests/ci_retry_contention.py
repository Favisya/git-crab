"""Exercise retry serialization, historical credentials and retry-author permissions on real PostgreSQL and Git."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import smoke


def exercise(root):
    env = os.environ.copy()
    with smoke.cluster(root, env) as db:
        env["DATABASE_URL"] = db
        users = {u:smoke.run(smoke.BINARY, "create-user", u, env=env).stdout.decode().strip() for u in ("owner","dev","reader")}
        with smoke.application(root, env) as base:
            def request(path, method="GET", body=None, user="owner"):
                return smoke.api(base, "/api/v4"+path, "Bearer "+users[user], method, body)
            def api(path, method="GET", body=None, user="owner", status=200):
                code,data=request(path,method,body,user)
                assert code==status, (method,path,code,status)
                return json.loads(data) if data else None
            def sql(query):
                return smoke.run("psql","-XAtq",db,"-c",query,env=env).stdout.decode().strip()
            project=api("/projects","POST",{"name":"attempts","initialize_with_readme":True},status=201)
            scope="/projects/"+str(project["id"])
            def member(user,role):
                return smoke.api(base,"/api/projects/owner/attempts/members/"+user,smoke.auth("owner",users["owner"]),"PUT",{"role":role})[0]
            assert member("dev","writer")==204 and member("reader","reader")==204
            registered=api("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type","run_untagged":True},status=201)
            def claim():
                status,raw=smoke.api(base,"/api/v4/jobs/request",None,"POST",{"token":registered["token"],"system_id":"s_123456789012"})
                assert status==201,status
                return json.loads(raw)
            def finish(job,state):
                status,_=smoke.api(base,"/api/v4/jobs/"+str(job["id"]),None,"PUT",{"token":job["token"],"state":state})
                assert status==200,status
            api(scope+"/repository/commits","POST",{"branch":"topic","start_branch":"main","commit_message":"Attempts",
                "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":"first: {script: echo first}\n"}]},status=201)
            for _ in range(100):
                current=api(scope+"/pipelines?ref=topic")
                if current: break
                time.sleep(.1)
            pid=current[0]["id"]
            pipeline=scope+"/pipelines/"+str(pid)
            initial=claim()
            finish(initial,"failed")
            job=scope+"/jobs/"+str(initial["id"])
            api(job+"/retry","POST",user="reader",status=403)
            api(job+"/retry","POST",{"inputs":{"target":"x"}},status=400)
            repo=project["http_url_to_repo"]
            def can_read(raw):
                return smoke.git(env,"ls-remote",repo,credentials=smoke.auth("gitlab-ci-token",raw),check=False).returncode==0
            assert not can_read(initial["token"])
            with ThreadPoolExecutor(6) as executor:
                attempts=list(executor.map(lambda _:request(job+"/retry","POST",user="dev")[0],range(6)))
            assert sorted(attempts)==[201,403,403,403,403,403],attempts
            second=claim()
            assert second["id"]!=initial["id"] and second["token"]!=initial["token"]
            assert next(v["value"] for v in second["variables"] if v["key"]=="GITLAB_USER_LOGIN")=="dev"
            assert can_read(second["token"])
            assert smoke.api(base,"/api/projects/owner/attempts/members/dev",smoke.auth("owner",users["owner"]),"DELETE")[0]==204
            assert not can_read(second["token"])
            finish(second,"failed")
            # Hold the actual pipeline row in a separate SQL session. The first API request has
            # acquired the retry lease and is waiting for this row; another retry must return 409.
            with subprocess.Popen(["psql","-XqAt",db],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as holder:
                holder.stdin.write(f"BEGIN; SELECT id FROM ci_pipelines WHERE id={pid} FOR UPDATE;\n")
                holder.stdin.flush()
                assert holder.stdout.readline().strip()==str(pid)
                with ThreadPoolExecutor(1) as executor:
                    pending=executor.submit(request,pipeline+"/retry","POST")
                    try:
                        for _ in range(100):
                            if sql("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock' AND query LIKE 'SELECT branch,tag FROM ci_pipelines%'")=="1": break
                            time.sleep(.05)
                        else:raise TimeoutError("concurrent retry did not reach pipeline lock")
                        assert request(pipeline+"/retry","POST")[0]==409
                    finally:
                        holder.stdin.write("COMMIT;\n\\q\n");holder.stdin.flush()
                    assert pending.result(timeout=5)[0]==201
            third=claim()
            finish(third,"success")
            assert api(pipeline)["status"]=="success"
            assert {j["id"] for j in api(pipeline+"/jobs?include_retried=true")}=={x["id"] for x in (initial,second,third)}
            assert [j["id"] for j in api(pipeline+"/jobs")]==[third["id"]]
    print("PASS: six competing retries produced one new job, retrying user governed checkout, revocation took effect, overlapping pipeline retry returned 409")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="retry-race-") as tmp:
        exercise(Path(tmp))
