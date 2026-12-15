"""Verify that debug job traces require Developer after an official Shell Runner execution."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


MARKER = b"stock-debug-access-fixture"


def exercise(root, env, base, owner, reporter, runner, external):
    tag = "debug-access-" + uuid4().hex[:8]

    def call(token, path, method="GET", payload=None, expected=200):
        status, body = api(base, token, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        project = call(owner, "/projects", "POST", {
            "name": tag, "visibility": "private", "initialize_with_readme": True,
            "default_branch": "main",
        }, 201)
        scope = f"/projects/{project['id']}"
        if external:
            cleanup.callback(api, base, owner, scope, "DELETE")
        account = call(reporter, "/user")["id"]
        call(owner, scope + "/members", "POST", {"user_id": account, "access_level": 20}, 201)
        member = scope + f"/members/{account}"
        variants = {
            "normal": {},
            "trace_debug": {"CI_DEBUG_TRACE": "true"},
            "service_debug": {"CI_DEBUG_SERVICES": "true"},
        }
        config = {"workflow": {"rules": [{"if": '$CI_PIPELINE_SOURCE == "api"'}]}}
        config.update({
            name: {"tags": [tag], "script": ["echo " + MARKER.decode()], "variables": variables}
            for name, variables in variants.items()
        })
        call(owner, scope + "/repository/commits", "POST", {
            "branch": "main", "commit_message": "Debug trace access fixture",
            "actions": [{"action": "create", "file_path": ".gitlab-ci.yml",
                         "content": json.dumps(config)}],
        }, 201)
        pipeline = call(owner, scope + "/pipeline", "POST", {"ref": "main"}, 201)
        assert run_job(root, env, base, owner, project["id"], "main", tag, runner,
                       set(variants), MARKER, "api", settle_timeout=18)
        jobs = call(owner, scope + f"/pipelines/{pipeline['id']}/jobs")

        def reads(token, expected):
            for job in jobs:
                path = scope + f"/jobs/{job['id']}"
                status, content = smoke.api(base, "/api/v4" + path + "/trace", "Bearer " + token)
                assert status == expected[job["name"]], (job["name"], status)
                assert (MARKER in content) == (status == 200), (job["name"], status)
                call(token, path)

        unrestricted = dict.fromkeys(variants, 200)
        reads(owner, unrestricted)
        reads(reporter, unrestricted | {"trace_debug": 403, "service_debug": 403})
        call(owner, member, "PUT", {"access_level": 30})
        reads(reporter, unrestricted)
        call(owner, member, "PUT", {"access_level": 20})
        reads(reporter, unrestricted | {"trace_debug": 403, "service_debug": 403})
        print("Debug trace permissions, live roles and unchanged job metadata passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Test GitLab URL with QA_TOKEN and QA_FORK_TOKEN for separate users")
    parser.add_argument("--runner", type=Path, default=os.environ.get("GITLAB_RUNNER"))
    args = parser.parse_args()
    if not args.runner:
        parser.error("set GITLAB_RUNNER or pass --runner")
    with disposable_server(args.base, prefix="ci-debug-trace-") as (root, env, base, _, owner):
        if args.base:
            reporter = env["QA_FORK_TOKEN"]
        else:
            reporter = smoke.run(smoke.BINARY, "create-user", "reporter", env=env).stdout.decode().strip()
        exercise(root, env, base, owner, reporter, args.runner, args.base is not None)
