"""Verify a private checkout, trace, and ZIP with the official Docker Runner and local images."""

import argparse
from contextlib import ExitStack
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from uuid import uuid4
import zipfile

from run import api, server, smoke


def pinned_image(value):
    if not re.fullmatch(r"[^@\s]+@sha256:[0-9a-f]{64}", value):
        raise argparse.ArgumentTypeError("supply a locally installed image by digest")
    return value


def docker(args, *command):
    return subprocess.check_output(["docker", "--host", args.docker_host, *command],
                                   text=True, timeout=45)


def wait_for(check, description, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(.35)
    raise AssertionError(description)


def cleanup_job(args, sha):
    label = f"label=com.gitlab.gitlab-runner.job.sha={sha}"
    containers = docker(args, "container", "ls", "--all", "--quiet", "--filter", label).split()
    if containers:
        docker(args, "container", "rm", "--force", "--volumes", *containers)
    volumes = docker(args, "volume", "ls", "--quiet", "--filter", label).split()
    if volumes:
        docker(args, "volume", "rm", *volumes)


def exercise(args, root, env, base, user, token, cleanup):
    def call(path, method="GET", data=None, expected=200):
        status, payload = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return payload

    label = "docker-runner-" + uuid4().hex[:10]
    settings = {"name": label, "visibility": "private", "initialize_with_readme": True}
    if args.base:
        settings["shared_runners_enabled"] = False
    project = call("/projects", "POST", settings, 201)
    scope = f"/projects/{project['id']}"
    cleanup.callback(call, scope, "DELETE", expected=202)
    registration = call("/user/runners", "POST", {"runner_type": "project_type", "project_id": project["id"],
                        "tag_list": [label], "run_untagged": False}, 201)
    cleanup.callback(call, f"/runners/{registration['id']}", "DELETE", expected=204)

    config = root / "config.toml"
    runner_env = {"HOME": str(root), "PATH": env["PATH"], "LANG": "C.UTF-8", "CI_SERVER_URL": base,
                  "CONFIG_FILE": str(config), "CI_SERVER_TOKEN": registration["token"]}

    def invoke(command, *options, timeout):
        result = subprocess.run([args.runner, command, *options], cwd=root, env=runner_env,
                                capture_output=True, text=True, timeout=timeout)
        output = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", result.stdout + result.stderr)
        output = output.replace(registration["token"], "[redacted]").replace(token, "[redacted]")
        output = re.sub(r"(?i)(?:gl(?:rt|cbt|pat)-|(?:token|runner)=)[^\s\x22]+", "[redacted]", output)
        assert result.returncode == 0, (command, result.returncode, output[-3000:])
        return output

    invoke("register", "--non-interactive", "--executor", "docker", "--name", label,
           "--docker-host", args.docker_host, "--docker-image", args.image, "--docker-helper-image", args.helper_image,
           "--docker-pull-policy", "never", "--docker-allowed-pull-policies", "never",
           "--docker-network-mode", "host", "--docker-disable-cache", timeout=35)
    del runner_env["CI_SERVER_TOKEN"]

    work = root / "client"
    credentials = smoke.auth(user, token)
    smoke.git(env, "clone", base + "/" + project["path_with_namespace"] + ".git", str(work), credentials=credentials)
    (work / "docker-fixture.txt").write_text(label + "\n")
    (work / ".gitlab-ci.yml").write_text(f"""
docker-proof:
  tags: [{label}]
  image:
    name: {json.dumps(args.image)}
    entrypoint: [""]
    pull_policy: never
  script: |
    set -eu
    test "$(id -u)" -ne 0
    test "$(cat docker-fixture.txt)" = {label}
    echo "docker-fixture-$CI_COMMIT_SHA"
    mkdir artifact
    echo "$CI_COMMIT_SHA" > artifact/sha.txt
  artifacts:
    paths: [artifact/sha.txt]
""")
    smoke.git(env, "add", "docker-fixture.txt", ".gitlab-ci.yml", cwd=work)
    smoke.git(env, "-c", "user.name=Runner QA", "-c", "user.email=qa@example.invalid",
              "commit", "-m", f"Verify private Docker checkout {label}", cwd=work)
    sha = smoke.git(env, "rev-parse", "HEAD", cwd=work).stdout.decode().strip()
    cleanup.callback(cleanup_job, args, sha)
    smoke.git(env, "push", "origin", "HEAD", cwd=work, credentials=credentials)
    pipeline = wait_for(lambda: call(f"{scope}/pipelines?sha={sha}"), "pipeline not created")[0]
    path = f"{scope}/pipelines/{pipeline['id']}"
    queued = wait_for(lambda: call(path + "/jobs"), "job not created")
    assert len(queued) == 1 and queued[0]["name"] == "docker-proof"

    runner_log = invoke("run-single", "-r", label, "--max-builds", "1", "--wait-timeout", "45", timeout=160)
    job_path = f"{scope}/jobs/{queued[0]['id']}"
    job = call(job_path)
    assert job["status"] == "success" and call(path)["status"] == "success", runner_log[-3000:]
    assert job["commit"]["id"] == sha and job["runner"]["id"] == registration["id"]
    assert job["runner_manager"]["version"] == "19.6.0"
    def download(resource):
        status, data = smoke.api(base, "/api/v4" + job_path + resource, "Bearer " + token)
        assert status == 200 and registration["token"].encode() not in data
        return data

    trace = download("/trace")
    assert b"Using Docker executor" in trace and b"Checking out " + sha[:8].encode() in trace
    assert ("docker-fixture-" + sha).encode() in trace
    with zipfile.ZipFile(io.BytesIO(download("/artifacts"))) as archive:
        assert [entry.filename for entry in archive.infolist() if not entry.is_dir()] == ["artifact/sha.txt"]
        assert archive.read("artifact/sha.txt") == (sha + "\n").encode()
    return {"runner": "19.6.0", "executor": "docker", "image": args.image,
            "helper_image": args.helper_image, "pull_policy": "never", "unprivileged_job": True,
            "pipeline": "success", "job": "success", "correct_git_sha": True,
            "trace": True, "zip_entry": "artifact/sha.txt"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Existing disposable GitLab. Set QA_USERNAME and QA_TOKEN.")
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--image", type=pinned_image, required=True)
    parser.add_argument("--helper-image", type=pinned_image, required=True)
    parser.add_argument("--docker-host", default="unix:///var/run/docker.sock")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if not args.docker_host.startswith("unix://"):
        parser.error("the reported checkout URL requires Docker on the same host")
    args.runner = args.runner.resolve()
    version = subprocess.check_output([args.runner, "--version"], text=True, timeout=15)
    assert re.search(r"^Version:\s+19\.6\.0$", version, re.MULTILINE), "expected GitLab Runner 19.6.0"
    docker(args, "image", "inspect", args.image, args.helper_image)
    with tempfile.TemporaryDirectory(prefix="forge-docker-runner-") as directory:
        root, env = Path(directory), os.environ.copy()
        with server(root, env, args.base) as (base, user, token), ExitStack() as cleanup:
            result = exercise(args, root, env, base, user, token, cleanup)
    if args.output:
        args.output.write_text(json.dumps(result, indent=2) + "\n")
    print("PASS: official Docker Runner executed as non-root, checked out the private SHA, streamed a trace and uploaded a ZIP")
