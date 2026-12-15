"""Benchmark Git and API requests on a disposable Forge or GitLab instance."""
import argparse
import concurrent.futures
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import platform
import random
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit
import uuid

import smoke


def api_client(base, token):
    origin = urlsplit(base)
    local = threading.local()
    def api(method, path, payload=None):
        if not hasattr(local, "connection"):
            client = http.client.HTTPSConnection if origin.scheme == "https" else http.client.HTTPConnection
            local.connection = client(origin.hostname, origin.port, timeout=30)
        headers = {"PRIVATE-TOKEN": token, "Content-Type": "application/json"}
        local.connection.request(method, "/api/v4" + path, json.dumps(payload) if payload is not None else None, headers)
        response = local.connection.getresponse()
        body = response.read()
        if response.status not in (200, 201):
            raise RuntimeError(f"{method} {path} returned {response.status}")
        return json.loads(body)

    return api


def distribution(values):
    ordered = sorted(values)
    return {"n": len(ordered), "p50_ms": round(statistics.median(ordered), 3),
            "p95_ms": round(ordered[math.ceil(0.95*len(ordered))-1], 3)}


def measure_endpoints(args, api, project_api, tests, *, raw=False):
    results = {}
    for label, path, verify in tests:
        def measure(_):
            start = time.perf_counter_ns()
            data = api("GET", project_api + path)
            elapsed = (time.perf_counter_ns() - start) / 1e6
            if not verify(data):
                raise RuntimeError("Unexpected body in " + label)
            return elapsed
        for concurrency in (1, 4):
            with concurrent.futures.ThreadPoolExecutor(concurrency) as executor:
                list(executor.map(measure, range(args.warmup)))
                start = time.perf_counter()
                timings = list(executor.map(measure, range(args.samples)))
                duration = time.perf_counter() - start
            results[f"{label}_c{concurrency}"] = distribution(timings) | {"requests_per_sec": round(len(timings)/duration, 2)}
            if raw:
                results[f"{label}_c{concurrency}"]["samples_ms"] = [round(t, 3) for t in timings]
    return results


def run(args, root, env, base, username, token):
    api = api_client(base, token)
    name = "forge-bench-" + uuid.uuid4().hex[:12]
    project = api("POST", "/projects", {"name": name, "visibility": "private", "initialize_with_readme": False})
    project_api = "/projects/" + str(project["id"])
    remote = base + "/" + project["path_with_namespace"] + ".git"
    credentials = smoke.auth(username, token)
    client = root / "client"
    def git(*argv):
        return smoke.git(env, *argv, cwd=client, credentials=credentials).stdout.decode().strip()
    smoke.git(env, "init", "-q", "-b", "main", str(client))
    rng = random.Random(1962)
    git("config", "user.name", "Benchmark")
    git("config", "user.email", "bench@example.invalid")
    for i in range(64):
        (client / f"file-{i:02d}.bin").write_bytes(rng.randbytes(8192))
        git("add", ".")
        git("commit", "-qm", f"Commit {i:02d}")
    head = git("rev-parse", "HEAD")
    for i in range(1, 32):
        git("branch", f"feature-{i:02d}", f"HEAD~{i}")
    git("push", "--all", remote)

    tests = [
        ("branch", "/repository/branches/main", lambda data: data["commit"]["id"] == head),
        ("branches", "/repository/branches?per_page=50", lambda data: len(data) == 32),
        ("commit", "/repository/commits/main", lambda data: data["id"] == head),
        ("history", "/repository/commits?per_page=20", lambda data: len(data) == 20 and data[0]["id"] == head),
    ]
    results = measure_endpoints(args, api, project_api, tests)
    def clone(i):
        dest = root / f"clone-{i}"
        start = time.perf_counter_ns()
        smoke.git(env, "clone", "-q", "--no-checkout", remote, str(dest), credentials=credentials)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        assert smoke.git(env, "rev-parse", "HEAD", cwd=dest).stdout.decode().strip() == head
        shutil.rmtree(dest)
        return elapsed
    clone("warmup")
    results["clone_c1"] = distribution([clone(i) for i in range(args.clones)])
    digest = None
    if not args.base:
        with open(smoke.BINARY, "rb") as binary:
            digest = hashlib.file_digest(binary, "sha256").hexdigest()
    print(json.dumps({"build":args.label, "transport":urlsplit(base).scheme, "kernel":platform.release(),
                      "git":subprocess.check_output(["git","--version"],text=True).strip(),
                      "cpu_quota":Path("/sys/fs/cgroup/cpu.max").read_text().strip() if Path("/sys/fs/cgroup/cpu.max").exists() else None,
                      "server_binary_sha256":digest,
                      "workload":{"commits":64,"branches":32,"files":64,"bytes_per_file":8192,"head":head,
                                  "http_warmup":args.warmup, "http_keep_alive":True,"clone_warmup":1},
                      "measurements":results}, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--label", required=True)
    parser.add_argument("--samples", type=int, default=80)
    parser.add_argument("--warmup", type=int, default=12)
    parser.add_argument("--clones", type=int, default=12)
    parser.add_argument("--base", help="Use an already running disposable GitLab-compatible server")
    args = parser.parse_args()
    if min(args.samples, args.warmup, args.clones) < 1:
        parser.error("Counts must be positive")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        env = os.environ | {"GIT_AUTHOR_DATE":"2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE":"2026-01-01T00:00:00Z", "GIT_CONFIG_GLOBAL":"/dev/null"}
        if args.base:
            run(args, root, env, args.base.rstrip("/"), env["BENCH_USER"], env["BENCH_TOKEN"])
        else:
            with smoke.cluster(root, env) as db:
                env["DATABASE_URL"] = db
                user = "bench"
                token = smoke.run(smoke.BINARY, "create-user", user, env=env).stdout.decode().strip()
                with smoke.application(root, env) as base:
                    run(args, root, env, base, user, token)
