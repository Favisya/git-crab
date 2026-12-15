"""Upgrade a real queued push and restore its pre-upgrade backup before creating a new API pipeline."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time

import smoke


def exercise(root, old):
    current = smoke.BINARY
    live, recovered = root/"live", root/"restored"
    live.mkdir()
    recovered.mkdir()
    env = os.environ.copy()
    snapshot = root/"snapshot"
    def call(base, route, token, method="GET", data=None, expected=200):
        status, body = smoke.api(base, "/api/v4"+route, "Bearer "+token, method, data)
        assert status == expected, (method, route, expected, status)
        return json.loads(body) if body else None

    def verify(dest, dsn):
        env["DATABASE_URL"] = dsn
        with smoke.application(dest, env) as base:
            original = call(base, scope+"/pipelines/"+str(pid), token)
            assert original["sha"] == sha and original["source"] == "push" and not original["tag"]
            checkout = call(base, "/jobs/request", token, "POST", {"token":runner["token"],"system_id":"s_upgrade"}, 201)
            assert checkout["git_info"]["sha"] == sha and checkout["id"] == job
            private_refs = smoke.git(env, "--git-dir", str(next((dest/"repos").glob("*.git"))),
                                    "for-each-ref", "--format=%(objectname)", "refs/forge/ci").stdout.splitlines()
            assert private_refs == [sha.encode()]
            added = call(base, scope+"/pipeline", token, "POST", {"ref":"main"}, 201)
            assert added["source"] == "api" and added["iid"] == original["iid"]+1 and added["sha"] == sha
            assert {p["id"] for p in call(base,scope+"/pipelines?source=push",token)} == {pid}
            assert {p["id"] for p in call(base,scope+"/pipelines?source=api",token)} == {added["id"]}

    with smoke.cluster(live,env) as dsn:
        env["DATABASE_URL"] = dsn
        smoke.BINARY = str(old.resolve())
        try:
            token = smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
            with smoke.application(live,env) as base:
                project=call(base,"/projects",token,"POST",{"name":"queued","initialize_with_readme":True},201)
                scope="/projects/"+str(project["id"])
                runner=call(base,"/user/runners",token,"POST",{"runner_type":"project_type","project_id":project["id"]},201)
                sha=call(base,scope+"/repository/commits",token,"POST",{"branch":"main","commit_message":"Upgrade me",
                         "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":"check:\n  script: echo ready\n"}]},201)["id"]
                for _ in range(100):
                    if pipelines:=call(base,scope+"/pipelines?sha="+sha,token):break
                    time.sleep(.2)
                assert len(pipelines)==1
                pid=pipelines[0]["id"]
                job=call(base,f"{scope}/pipelines/{pid}/jobs",token)[0]["id"]
            smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",snapshot,env=env)
        finally:
            smoke.BINARY=current
        verify(live,dsn)
    with smoke.cluster(recovered,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.run(current,"restore","--source",snapshot,"--repos",recovered/"repos",env=env)
        verify(recovered,dsn)
    print("PASS: live upgrade and restored backup retain Git SHA, job/runner IDs and push source, then create a distinct API pipeline")


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--old",type=Path,required=True)
    with tempfile.TemporaryDirectory(prefix="ci-source-upgrade-") as tmp:
        exercise(Path(tmp),p.parse_args().old)
