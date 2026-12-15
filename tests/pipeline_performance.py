"""Time a complete private two-stage pipeline, validating its SHA, artifact, and job traces on each sample."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile
import time
import uuid
import zipfile

import performance
import smoke


CONFIG = """default:
  tags: [paired-ci-benchmark]
stages: [build, test]
producer:
  stage: build
  script:
    - test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"
    - cp payload.bin assembled.bin
    - echo "$CI_PIPELINE_ID-$CI_COMMIT_SHA" >> assembled.bin
  artifacts:
    paths: [assembled.bin]
consumer:
  stage: test
  script:
    - test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"
    - sha256sum assembled.bin
"""


def run(args, root):
    base = args.base.rstrip("/")
    token = os.environ["BENCH_TOKEN"]
    api = performance.api_client(base, token)
    project = api("POST", "/projects", {"name": "pipeline-bench-" + uuid.uuid4().hex[:12], "visibility": "private"})
    assert project["visibility"] == "private"
    scope = "/projects/" + str(project["id"])
    remote = base + "/" + project["path_with_namespace"] + ".git"
    repo = root / "repository"
    stamp = "2026-01-01T00:00:00Z"
    env = os.environ | {"GIT_AUTHOR_DATE": stamp, "GIT_COMMITTER_DATE": stamp, "GIT_CONFIG_GLOBAL": "/dev/null"}
    creds = smoke.auth(env["BENCH_USER"], token)
    smoke.git(env, "init", "-b", "main", str(repo))
    payload = random.Random(1962).randbytes(65536)
    (repo / "payload.bin").write_bytes(payload)
    (repo / ".gitlab-ci.yml").write_text(CONFIG)
    smoke.git(env, "add", ".", cwd=repo)
    smoke.git(env, "-c", "user.name=CI Benchmark", "-c", "user.email=ci@example.invalid",
              "commit", "-m", "Verify artifact across two stages", cwd=repo)
    head = smoke.git(env, "rev-parse", "HEAD", cwd=repo).stdout.decode().strip()
    smoke.git(env, "push", remote, "HEAD:refs/heads/main", credentials=creds, cwd=repo)
    deadline = time.monotonic() + 90
    while not (rows := api("GET", scope + "/pipelines?sha=" + head)):
        if time.monotonic() > deadline:
            raise TimeoutError("push did not create the warmup pipeline")
        time.sleep(.2)
    assert len(rows) == 1
    pushed = rows[0]
    runner = api("POST", "/user/runners", {"runner_type": "project_type", "project_id": project["id"],
                                           "tag_list": ["paired-ci-benchmark"], "run_untagged": False})
    command = [os.environ["GITLAB_RUNNER"]]
    runner_env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "HOME": str(root), "CI_SERVER_URL": base,
                  "CONFIG_FILE": str(root / "config.toml"), "RUNNER_BUILDS_DIR": str(root / "builds"),
                  "RUNNER_CACHE_DIR": str(root / "cache")}
    observations = []

    def finish(row, process):
        path = scope + "/pipelines/" + str(row["id"])
        deadline = time.monotonic() + 120
        while True:
            state = api("GET", path)
            if state["status"] == "success":
                return time.perf_counter()
            if state["status"] in ("canceled", "failed", "skipped") or time.monotonic() > deadline or process.poll() not in (None, 0):
                raise RuntimeError(f"Pipeline {row['id']} ended or timed out at {state['status']}")
            time.sleep(args.poll_ms / 1000)

    def verify(row):
        jobs = api("GET", scope + "/pipelines/" + str(row["id"]) + "/jobs")
        assert len(jobs) == 2 and {j["name"] for j in jobs} == {"producer", "consumer"}
        assert all(j["status"] == "success" and j["commit"]["id"] == head for j in jobs)
        paths = {j["name"]: "/api/v4" + scope + "/jobs/" + str(j["id"]) for j in jobs}
        auth = "Bearer " + token
        code, archive = smoke.api(base, paths["producer"] + "/artifacts", auth)
        assert code == 200
        expected = payload + f"{row['id']}-{head}\n".encode()
        with zipfile.ZipFile(io.BytesIO(archive)) as artifact:
            assert artifact.read("assembled.bin") == expected
        code, trace = smoke.api(base, paths["consumer"] + "/trace", auth)
        assert code == 200 and (hashlib.sha256(expected).hexdigest() + "  assembled.bin").encode() in trace

    try:
        reg = subprocess.run(command + ["register", "--non-interactive", "--executor", "shell", "--name", "paired-ci"],
                             env=runner_env | {"CI_SERVER_TOKEN": runner["token"]}, cwd=root,
                             capture_output=True, timeout=45)
        if reg.returncode:
            raise RuntimeError("Runner registration failed")
        count = 2 * (args.samples + args.warmup)
        with (root / "runner.log").open("wb") as runner_log, subprocess.Popen(
            command + ["run-single", "-r", "paired-ci", "--max-builds", str(count), "--wait-timeout", "60"],
            env=runner_env, cwd=root, stdout=runner_log, stderr=subprocess.STDOUT
        ) as worker:
            try:
                for index in range(args.warmup + args.samples):
                    started = time.perf_counter()
                    row = pushed if index == 0 else api("POST", scope + "/pipeline", {"ref": "main"})
                    submitted = time.perf_counter()
                    assert row["sha"] == head
                    finished = finish(row, worker)
                    verify(row)
                    if index >= args.warmup:
                        observations.append({"submit_ms": round((submitted-started)*1000, 3),
                                             "submit_to_success_ms": round((finished-started)*1000, 3)})
                if worker.wait(timeout=30):
                    raise RuntimeError("Runner exited unsuccessfully")
            finally:
                if worker.poll() is None:
                    worker.terminate()
                    try:
                        worker.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        worker.kill()
    finally:
        code, _ = smoke.api(base, "/api/v4/runners/" + str(runner["id"]), "Bearer " + token, "DELETE")
        assert code == 204
    result = {"target": args.label, "head": head, "payload_bytes": len(payload), "warmup": args.warmup,
              "poll_ms": args.poll_ms, "executor": "shell", "samples": observations,
              "summary": {key: performance.distribution([s[key] for s in observations]) for key in observations[0]}}
    args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--warmup", type=int, default=2)
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--poll-ms", type=int, default=200)
    args = parser.parse_args()
    if min(args.warmup, args.samples, args.poll_ms) < 1:
        parser.error("warmup, samples and polling interval must be positive")
    with tempfile.TemporaryDirectory(prefix="pipeline-benchmark-") as temporary:
        run(args, Path(temporary))
