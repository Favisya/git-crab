"""Keep one official shell Runner job active across a coordinator process restart."""

import argparse
from contextlib import ExitStack
import io
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from uuid import uuid4
import zipfile

from run import api, smoke


def wait_for(check, description, timeout=40):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(.2)
    raise AssertionError(description)


def marker_count(trace, marker):
    # Runner can put a timestamp and a stream identifier before the shell output.
    value = marker.encode()
    return sum(line.endswith(value) for line in trace.splitlines())


def exercise(root, env, binary, old_binary=None):
    token = smoke.run(old_binary or smoke.BINARY, "create-user", "tester", env=env).stdout.decode().strip()
    label = "restart-" + uuid4().hex[:10]
    outage = root / "outage"
    wrote_during_outage = root / "wrote-during-outage"
    finish = root / "finish"
    executions = root / "executions"
    runner_log = root / "runner.log"
    begin, during, end = (f"{label}-{phase}" for phase in ("begin", "offline", "end"))

    with ExitStack() as runner_context:
        with smoke.application(root, env, with_process=True, binary=old_binary) as (base, old_server):
            def call(path, method="GET", payload=None, expected=200):
                status, data = api(base, token, path, method, payload)
                assert status == expected, (method, path, status, expected)
                return data

            project = call("/projects", "POST", {"name": label, "visibility": "private",
                           "initialize_with_readme": True}, 201)
            scope = f"/projects/{project['id']}"
            registered = call("/user/runners", "POST", {"runner_type": "project_type", "project_id": project["id"],
                              "tag_list": [label], "run_untagged": False}, 201)
            runner_env = {"HOME": str(root), "PATH": env["PATH"], "LANG": "C.UTF-8", "CI_SERVER_URL": base,
                          "CONFIG_FILE": str(root / "runner.toml"), "CI_SERVER_TOKEN": registered["token"],
                          "RUNNER_BUILDS_DIR": str(root / "builds"), "RUNNER_CACHE_DIR": str(root / "cache")}
            registration = subprocess.run([binary, "register", "--non-interactive", "--executor", "shell", "--name", label],
                                          env=runner_env, cwd=root, capture_output=True, timeout=35)
            assert registration.returncode == 0, "official Runner registration failed"
            del runner_env["CI_SERVER_TOKEN"]

            work = root / "client"
            credentials = smoke.auth("tester", token)
            smoke.git(env, "clone", base + "/" + project["path_with_namespace"] + ".git", str(work), credentials=credentials)
            (work / ".gitlab-ci.yml").write_text(f"""
resume:
  tags: [{label}]
  script: |
    set -eu
    echo started >> {shlex.quote(str(executions))}
    echo {begin}
    while ! test -f {shlex.quote(str(outage))}; do sleep 0.1; done
    echo {during}
    touch {shlex.quote(str(wrote_during_outage))}
    while ! test -f {shlex.quote(str(finish))}; do sleep 0.1; done
    echo {end}
    mkdir -p result
    echo "$CI_COMMIT_SHA" > result/sha.txt
  artifacts:
    paths: [result/sha.txt]
""")
            smoke.git(env, "add", ".gitlab-ci.yml", cwd=work)
            smoke.git(env, "-c", "user.name=Runner QA", "-c", "user.email=qa@example.invalid",
                      "commit", "-m", "Resume the active trace across restart", cwd=work)
            sha = smoke.git(env, "rev-parse", "HEAD", cwd=work).stdout.decode().strip()
            smoke.git(env, "push", "origin", "HEAD", cwd=work, credentials=credentials)
            pipeline = wait_for(lambda: call(f"{scope}/pipelines?sha={sha}"), "pipeline not created")[0]
            pipeline_path = f"{scope}/pipelines/{pipeline['id']}"
            jobs = wait_for(lambda: call(pipeline_path + "/jobs"), "job not queued")
            assert len(jobs) == 1 and jobs[0]["name"] == "resume"
            job_id = jobs[0]["id"]
            job_path = f"{scope}/jobs/{job_id}"

            def download(suffix):
                status, data = smoke.api(base, "/api/v4" + job_path + suffix, "Bearer " + token)
                assert status == 200 and registered["token"].encode() not in data
                return data

            def no_reassignment():
                status, _ = smoke.api(base, "/api/v4/jobs/request", None, "POST", {
                    "token": registered["token"], "system_id": "s_competing_" + uuid4().hex[:12],
                })
                assert status == 204, "a second manager received an active job"

            runner = runner_context.enter_context(smoke.process(
                [binary, "run-single", "-r", label, "--max-builds", "1", "--wait-timeout", "45"], runner_env, runner_log))
            runner_context.callback(outage.touch)
            runner_context.callback(finish.touch)

            def initial_trace():
                data = download("/trace")
                return data if marker_count(data, begin) else None

            prefix = wait_for(initial_trace, "Runner did not send its initial trace", timeout=75)
            active = call(job_path)
            assert active["status"] == "running" and active["runner"]["id"] == registered["id"]
            manager = active["runner_manager"]["system_id"]
            assert manager and active["runner_manager"]["version"] == "19.6.0"
            no_reassignment()
            old_server.kill()
            old_server.wait(timeout=10)

        assert runner.poll() is None and not wrote_during_outage.exists()
        outage.touch()
        wait_for(wrote_during_outage.exists, "shell did not write during the outage")

        def rejected_trace():
            log = runner_log.read_text(errors="replace")
            return re.search(r"Appending trace to coordinator[^\n]+connection refused", log)

        wait_for(rejected_trace, "Runner did not observe a failed trace upload during the outage", timeout=75)
        assert runner.poll() is None

        with smoke.application(root, env, with_process=True, port=urlsplit(base).port) as (restarted, new_server):
            assert restarted == base and new_server.pid != old_server.pid
            resumed = call(job_path)
            assert resumed["id"] == job_id and resumed["status"] == "running"
            assert resumed["runner"]["id"] == registered["id"] and resumed["runner_manager"]["system_id"] == manager
            assert call(f"/runners/{registered['id']}")["access_level"] == "not_protected"
            assert download("/trace").startswith(prefix)
            no_reassignment()
            wait_for(lambda: marker_count(download("/trace"), during), "buffered trace did not resume", timeout=75)

            finish.touch()
            assert runner.wait(timeout=70) == 0, "Runner did not complete the job"
            job = call(job_path)
            assert job["id"] == job_id and job["status"] == "success" and job["commit"]["id"] == sha
            assert job["runner_manager"]["system_id"] == manager and call(pipeline_path)["status"] == "success"
            all_attempts = call(pipeline_path + "/jobs?include_retried=true")
            assert [attempt["id"] for attempt in all_attempts] == [job_id]
            assert executions.read_text().splitlines() == ["started"]
            final_trace = download("/trace")
            assert final_trace.startswith(prefix)
            assert all(marker_count(final_trace, marker) == 1 for marker in (begin, during, end))
            with zipfile.ZipFile(io.BytesIO(download("/artifacts"))) as archive:
                assert archive.read("result/sha.txt") == (sha + "\n").encode()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--baseline-forge", type=Path, help="Use this Forge binary before restarting into FORGE_BIN")
    args = parser.parse_args()
    runner = args.runner.resolve()
    version = subprocess.check_output([runner, "--version"], text=True, timeout=15)
    assert re.search(r"^Version:\s+19\.6\.0$", version, re.MULTILINE), "expected GitLab Runner 19.6.0"
    with tempfile.TemporaryDirectory(prefix="forge-runner-restart-") as directory:
        root, env = Path(directory), os.environ.copy()
        with smoke.cluster(root, env) as db:
            exercise(root, env | {"DATABASE_URL": db}, runner,
                     args.baseline_forge.resolve() if args.baseline_forge else None)
    print("PASS: the official Runner retried trace delivery after Forge restarted, preserved one job and manager, and uploaded its ZIP")
