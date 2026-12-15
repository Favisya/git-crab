"""Run pipelines started with the API on a branch and tag using the official shell Runner."""
import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from uuid import uuid4

from run import server, smoke


def exercise(root, env, base, user, token):
    def api(path, method="GET", data=None, expected=200):
        code, body = smoke.api(base, "/api/v4" + path, "Bearer " + token, method, data)
        assert code == expected, (method, path, expected, code)
        return json.loads(body) if body else None

    project = api("/projects", "POST", {"name": "manual-ci-" + uuid4().hex[:10], "initialize_with_readme": True}, 201)
    scope = "/projects/" + str(project["id"])
    api(scope + "/pipeline", "POST", {"ref": "main"}, 400)
    api(scope + "/pipeline", "POST", {"ref": "missing"}, 400)
    runner_tag = "api-" + uuid4().hex[:8]
    config = (f"check:\n  tags: [{runner_tag}]\n  script:\n"
              "    - test \"$(git rev-parse HEAD)\" = \"$CI_COMMIT_SHA\"\n"
              "    - echo \"source=$CI_PIPELINE_SOURCE branch=$CI_COMMIT_BRANCH tag=$CI_COMMIT_TAG\"\n")
    commit = api(scope + "/repository/commits", "POST", {"branch": "main", "commit_message": "Run manual pipelines",
                 "actions": [{"action": "create", "file_path": ".gitlab-ci.yml", "content": config}]}, 201)
    tag_commit = api(scope + "/repository/tags", "POST", {"tag_name": "v1", "ref": "main", "message": "Release test"}, 201)
    assert tag_commit["commit"]["id"] == commit["id"]

    def trigger(ref):
        job = api(scope + "/pipeline", "POST", {"ref": ref}, 201)
        assert job["source"] == "api" and job["sha"] == commit["id"] and job["ref"] == ref
        assert job["tag"] == (ref == "v1") and job["before_sha"] == "0" * 40
        return job
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        manual = list(pool.map(trigger, ["main", "v1"]))
    assert len({p["iid"] for p in manual}) == 2
    assert {p["id"] for p in api(scope + "/pipelines?source=api")} == {p["id"] for p in manual}
    runner = api("/user/runners", "POST", {"runner_type": "project_type", "project_id": project["id"],
                 "tag_list": [runner_tag], "run_untagged": False}, 201)
    run_env = {"PATH":env["PATH"], "HOME":str(root), "LANG":"C.UTF-8", "CI_SERVER_URL":base,
               "RUNNER_BUILDS_DIR":str(root/"builds"), "RUNNER_CACHE_DIR":str(root/"cache"),
               "CONFIG_FILE":str(root/"config.toml"), "CI_SERVER_TOKEN":runner["token"]}
    def invoke(*args):
        out = subprocess.run([env["GITLAB_RUNNER"], *args], cwd=root, env=run_env,
                             capture_output=True,timeout=160)
        assert out.returncode == 0, (args[0],out.returncode)
    try:
        invoke("register","--non-interactive","--executor","shell","--name","manual-local")
        del run_env["CI_SERVER_TOKEN"]
        stop = time.monotonic() + 100
        for pipeline in manual:
            while True:
                state = api(scope + "/pipelines/" + str(pipeline["id"]))["status"]
                if state == "success":
                    break
                assert state not in ("failed","canceled") and time.monotonic() < stop, (pipeline["ref"],state)
                invoke("run-single","-r","manual-local","--max-builds","1","--wait-timeout","3")
            jobs = api(scope + "/pipelines/" + str(pipeline["id"]) + "/jobs")
            code, trace = smoke.api(base, "/api/v4"+scope+"/jobs/"+str(jobs[0]["id"])+"/trace", "Bearer "+token)
            expected = b"source=api branch= tag=v1" if pipeline["tag"] else b"source=api branch=main tag="
            assert code == 200 and expected in trace, (pipeline["ref"],code)
    finally:
        api("/runners/"+str(runner["id"]),"DELETE",expected=204)
    print("PASS: branch and annotated tag API pipelines, concurrent IIDs, source filtering, exact Runner checkouts and CI variables")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--base")
    with tempfile.TemporaryDirectory(prefix="forge-pipeline-api-") as tmp:
        root, env = Path(tmp), os.environ.copy()
        with server(root, env, args.parse_args().base) as (base, user, token):
            exercise(root, env, base, user, token)
