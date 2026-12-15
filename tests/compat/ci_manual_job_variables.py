"""Compare manual job variables across Play, retries, Runner assignment and project roles."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import api, disposable_server, smoke


JOB = """
query JobVariables($path: ID!, $id: JobID!) {
  project(fullPath: $path) {
    job(id: $id) { id status manualJob manualVariables { nodes { key value } } }
  }
}
"""
FIELDS = "errors job { id status manualJob manualVariables { nodes { key value } } }"
PLAY = "mutation Play($input: JobPlayInput!) { jobPlay(input: $input) { " + FIELDS + " } }"
RETRY = "mutation Retry($input: JobRetryInput!) { jobRetry(input: $input) { " + FIELDS + " } }"


def graphql(base, token, query, variables):
    request = Request(
        base + "/api/graphql",
        method="POST",
        headers={"PRIVATE-TOKEN": token, "Content-Type": "application/json"},
        data=json.dumps({"query": query, "variables": variables}).encode(),
    )
    with urlopen(request, timeout=30) as response:
        return json.load(response)


def exercise(root, env, base, owner, reporter, runner, external):
    tag = "manual-ci-" + uuid4().hex[:8]

    def call(token, path, method="GET", data=None, expected=200):
        status, body = api(base, token, path, method, data)
        acceptable = expected if isinstance(expected, tuple) else (expected,)
        assert status in acceptable, (method, path, status, expected)
        return body

    def manual_variables(job):
        assert job["manualJob"]
        return {node["key"]: node["value"] for node in job["manualVariables"]["nodes"]}

    with ExitStack() as cleanup:
        project = call(owner, "/projects", "POST", {
            "name": tag, "visibility": "private", "default_branch": "main",
            "initialize_with_readme": True,
        }, 201)
        scope = f"/projects/{project['id']}"
        if external:
            cleanup.callback(api, base, owner, scope, "DELETE")
        user = call(reporter, "/user")
        member = scope + f"/members/{user['id']}"
        call(owner, scope + "/members", "POST", {"user_id": user["id"], "access_level": 30}, 201)
        call(owner, scope + "/protected_branches/main", "DELETE", expected=(204, 404))
        call(owner, scope, "PUT", {"ci_pipeline_variables_minimum_override_role": "maintainer"})
        call(owner, scope + "/variables", "POST", {
            "key": "CONFIGURED_TEST_VALUE", "value": "synthetic-project-value",
            "masked": True, "protected": False,
        }, 201)
        call(owner, scope + "/repository/commits", "POST", {
            "branch": "main", "commit_message": "Manual job variables fixture",
            "actions": [{
                "action": "create", "file_path": ".gitlab-ci.yml", "content": f"""
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
verify:
  when: manual
  allow_failure: true
  tags: [{tag}]
  script:
    - test "$CI_JOB_MANUAL" = "true"
    - test "$CONFIGURED_TEST_VALUE" = "synthetic-project-value"
    - 'printf "verified=%s\\n" "$OVERRIDE_TEST_VALUE"'
""",
            }],
        }, 201)
        pipeline = call(owner, scope + "/pipeline", "POST", {
            "ref": "main", "variables": [{"key": "OVERRIDE_TEST_VALUE", "value": "pipeline-default"}],
        }, 201)

        def job_entity(id):
            return call(owner, scope + f"/jobs/{id}")

        jobs_path = scope + f"/pipelines/{pipeline['id']}/jobs"
        job, = wait_for(lambda: call(owner, jobs_path), "job did not appear")
        first = f"gid://gitlab/Ci::Build/{job['id']}"
        wait_for(lambda: job_entity(job["id"])["status"] == "manual", "job did not become manual")

        def variables(token, id):
            result = graphql(base, token, JOB, {"path": project["path_with_namespace"], "id": id})
            assert not result.get("errors"), result
            subject = result["data"]["project"]
            return manual_variables(subject["job"]) if subject and subject["job"] else None

        def execute(token, operation, id, value=None):
            data = {"id": id}
            if value is not None:
                data["variables"] = [{"key": "OVERRIDE_TEST_VALUE", "value": value}]
            return graphql(base, token, operation, {"input": data})

        def run_attempt(id, marker):
            number = int(id.rsplit("/", 1)[-1])
            wait_for(lambda: job_entity(number)["status"] == "pending", "attempt did not queue")
            assert run_job(root, env, base, owner, project["id"], "main", tag, runner,
                           {"verify"}, ("verified=" + marker).encode(), "api", settle_timeout=12)
            assert job_entity(number)["status"] == "success"

        assert variables(reporter, first) == {}
        try:
            denied = execute(reporter, PLAY, first, "must-deny")
            assert denied.get("errors") and denied["data"]["jobPlay"] is None, denied
        except HTTPError as error:
            # Pinned CE lets the job service access-denied exception reach its HTTP handler.
            assert external and error.code == 500, error.code
        assert job_entity(job["id"])["status"] == "manual"
        played = execute(owner, PLAY, first, "manual-first")["data"]["jobPlay"]
        assert not played["errors"] and played["job"]["id"] == first
        run_attempt(first, "manual-first")
        call(owner, member, "PUT", {"access_level": 20})
        assert variables(reporter, first) == {"OVERRIDE_TEST_VALUE": "manual-first"}

        inherited = execute(owner, RETRY, first)["data"]["jobRetry"]
        assert not inherited["errors"]
        second = inherited["job"]["id"]
        assert second != first and manual_variables(inherited["job"]) == {
            "OVERRIDE_TEST_VALUE": "manual-first",
        }
        run_attempt(second, "manual-first")
        changed = execute(owner, RETRY, second, "manual-new")["data"]["jobRetry"]
        assert not changed["errors"]
        third = changed["job"]["id"]
        assert third not in (first, second)
        run_attempt(third, "manual-new")
        assert variables(reporter, third) == {"OVERRIDE_TEST_VALUE": "manual-new"}
        assert variables(reporter, first) == variables(reporter, second) == {
            "OVERRIDE_TEST_VALUE": "manual-first",
        }
        call(owner, member, "DELETE", expected=204)
        assert variables(reporter, third) is None
        print("Manual job overrides, Runner precedence, detached retry values and role revocation passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Test GitLab URL with QA_TOKEN and QA_FORK_TOKEN for separate users")
    parser.add_argument("--runner", type=Path, default=os.environ.get("GITLAB_RUNNER"))
    args = parser.parse_args()
    if not args.runner:
        parser.error("set GITLAB_RUNNER or pass --runner")
    with disposable_server(args.base, prefix="ci-manual-variables-") as (root, env, base, _, owner):
        if args.base:
            reporter = env["QA_FORK_TOKEN"]
        else:
            reporter = smoke.run(smoke.BINARY, "create-user", "reporter", env=env).stdout.decode().strip()
        exercise(root, env, base, owner, reporter, args.runner, args.base is not None)
