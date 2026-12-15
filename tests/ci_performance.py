"""Measure job and pipeline discovery on a disposable Forge or CE service using a deterministic repository."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time
import uuid

import performance
import smoke


def run(args, root):
    env = os.environ | {"GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
                        "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_TERMINAL_PROMPT": "0"}
    token = env["BENCH_TOKEN"]
    base = args.base.rstrip("/")
    api = performance.api_client(base, token)
    project = api("POST", "/projects", {"name": "ci-read-bench-" + uuid.uuid4().hex[:12],
                                        "visibility": "private", "initialize_with_readme": False})
    scope = "/projects/" + str(project["id"])
    url = base + "/" + project["path_with_namespace"] + ".git"
    creds = smoke.auth(env["BENCH_USER"], token)
    work = root / "repository"
    smoke.git(env, "init", "-q", "-b", "main", str(work))

    def git(*args):
        return smoke.git(env, *args, cwd=work, credentials=creds).stdout.decode().strip()

    git("config", "user.name", "CI Benchmark")
    git("config", "user.email", "ci@example.invalid")
    config = "".join(f"task{i:02d}:\n  tags: [ci-bench-inactive]\n  script: echo {i}\n" for i in range(16))
    (work / ".gitlab-ci.yml").write_text(config)
    git("add", ".gitlab-ci.yml")
    git("commit", "-qm", "Sixteen queued jobs")
    branches = ["main", "one", "two", "three"]
    shas = {}
    for branch in branches:
        if branch != "main":
            git("switch", "-qc", branch, "main")
            (work / "branch").write_text(branch)
            git("add", "branch")
            git("commit", "-qm", f"Queue {branch}")
        shas[branch] = git("rev-parse", "HEAD")
        git("push", url, branch)
    deadline = time.monotonic() + 90
    while True:
        items = api("GET", scope + "/jobs?per_page=100")
        if len(items) == 64 and all(j["status"] == "pending" for j in items):
            break
        if time.monotonic() > deadline:
            raise RuntimeError(f"Expected 64 pending jobs; observed {len(items)} jobs")
        time.sleep(.4)
    assert {j["ref"] for j in items} == set(branches)
    ids = [j["id"] for j in items[:50]]
    sample_job = items[0]
    tests = [
        ("jobs_50", "/jobs?per_page=50", lambda data: [j["id"] for j in data] == ids and
         all(j["commit"]["id"] == shas[j["ref"]] and j["pipeline"]["ref"] == j["ref"] for j in data)),
        ("latest", "/pipelines/latest?ref=two", lambda data: data["sha"] == shas["two"] and data["ref"] == "two"),
        ("job", "/jobs/" + str(sample_job["id"]), lambda data: data["id"] == sample_job["id"] and
         data["commit"]["id"] == shas[sample_job["ref"]]),
    ]
    metrics = performance.measure_endpoints(args, api, scope, tests, raw=True)
    args.output.write_text(json.dumps({"label": args.label, "branches": shas, "pipelines": 4, "jobs": 64,
                                      "warmup_per_case": args.warmup, "results": metrics}, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=40)
    parser.add_argument("--warmup", type=int, default=8)
    args = parser.parse_args()
    if min(args.samples, args.warmup) < 1:
        parser.error("counts must be positive")
    with tempfile.TemporaryDirectory(prefix="ci-job-bench-") as temp:
        run(args, Path(temp))
