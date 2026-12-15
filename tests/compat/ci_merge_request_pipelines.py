"""Check detached fork MR pipelines through REST and the official Runner."""

import argparse
import json
import os
from contextlib import ExitStack
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import api, disposable_server, smoke


MARKER = b"detached-mr-checkout-verified"


def config(tag, target, fork):
    return f'''
branch:
  script: echo branch
  rules:
    - if: '$CI_PIPELINE_SOURCE == "push"'
verify:
  only: [merge_requests]
  tags: [{tag}]
  script:
    - 'test "$CI_PIPELINE_SOURCE" = merge_request_event'
    - 'test "$CI_MERGE_REQUEST_EVENT_TYPE" = detached'
    - 'test "$CI_MERGE_REQUEST_REF_PATH" = refs/merge-requests/1/head'
    - 'test "$CI_MERGE_REQUEST_PROJECT_PATH" = {target}'
    - 'test "$CI_MERGE_REQUEST_SOURCE_PROJECT_PATH" = {fork}'
    - 'test "$CI_MERGE_REQUEST_SOURCE_BRANCH_NAME" = feature'
    - 'test "$CI_MERGE_REQUEST_TARGET_BRANCH_NAME" = main'
    - 'test "$CI_COMMIT_REF_NAME" = feature'
    - 'test "${{CI_COMMIT_BRANCH+present}}" != present'
    - 'test "${{PROTECTED_MR_SCOPE+present}}" != present'
    - 'test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"'
    - 'test -f feature.txt'
    - echo {MARKER.decode()}
'''


def exercise(root, env, base, owner, contributor, runner, external):
    tag = "mr-ci-" + uuid4().hex[:8]

    def call(token, path, method="GET", data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        user = call(contributor, "/user")
        target = call(owner, "/projects", "POST", {
            "name": tag, "visibility": "private", "default_branch": "main",
            "initialize_with_readme": True,
        }, 201)
        target_path = f"/projects/{target['id']}"
        if external:
            cleanup.callback(api, base, owner, target_path, "DELETE")
        member = target_path + f"/members/{user['id']}"
        call(owner, target_path + "/members", "POST", {
            "user_id": user["id"], "access_level": 20,
        }, 201)
        status, fork = api(base, contributor, target_path + "/fork", "POST", {"visibility": "private"})
        assert status in {201, 202}, ("create fork", status)
        fork_path = f"/projects/{fork['id']}"
        if external:
            cleanup.callback(api, base, contributor, fork_path, "DELETE")
        wait_for(lambda: api(base, contributor, fork_path + "/repository/branches/main")[0] == 200,
                 "fork branch did not become available")

        commit = call(contributor, fork_path + "/repository/commits", "POST", {
            "branch": "feature", "start_branch": "main", "commit_message": "Detached MR fixture",
            "actions": [
                {"action": "create", "file_path": "feature.txt", "content": "fixture"},
                {"action": "create", "file_path": ".gitlab-ci.yml", "content": config(
                    tag, target["path_with_namespace"], fork["path_with_namespace"],
                )},
            ],
        }, 201)["id"]
        mr = call(contributor, fork_path + "/merge_requests", "POST", {
            "source_branch": "feature", "target_branch": "main", "target_project_id": target["id"],
            "title": "Detached MR fixture",
        }, 201)
        request = target_path + f"/merge_requests/{mr['iid']}/pipelines"
        target_ref = f"refs/merge-requests/{mr['iid']}/head"
        assert mr["iid"] == 1, mr["iid"]

        def verify_pipeline(result, project, reference):
            assert (result["source"], result["project_id"], result["ref"], result["sha"]) == (
                "merge_request_event", project["id"], reference, commit,
            ), result

        automatic = wait_for(lambda: next((row for row in call(contributor, request)
                                 if row["source"] == "merge_request_event"), None),
                             "fork MR did not start a detached pipeline")
        verify_pipeline(automatic, fork, "feature")
        from_fork = call(contributor, request, "POST")
        from_target = call(owner, request, "POST")
        verify_pipeline(from_fork, fork, "feature")
        verify_pipeline(from_target, target, target_ref)

        call(owner, fork_path, expected=404)
        assert {row["project_id"] for row in call(owner, request)} == {target["id"]}
        assert {row["project_id"] for row in call(contributor, request)} == {target["id"], fork["id"]}
        policy = "ci_allow_fork_pipelines_to_run_in_parent_project"
        assert call(owner, target_path, "PUT", {policy: False})[policy] is False
        call(owner, request, "POST", expected=400)
        verify_pipeline(call(contributor, request, "POST"), fork, "feature")
        call(owner, target_path, "PUT", {policy: True})

        call(owner, member, "PUT", {"access_level": 30})
        verify_pipeline(call(contributor, request, "POST"), target, target_ref)
        call(owner, member, "PUT", {"access_level": 20})
        verify_pipeline(call(contributor, request, "POST"), fork, "feature")

        for token, project, route, result, ref in [
            (contributor, fork, fork_path, from_fork, "feature"),
            (owner, target, target_path, from_target, target_ref),
        ]:
            call(token, route + "/variables", "POST", {
                "key": "PROTECTED_MR_SCOPE", "value": "synthetic", "protected": True,
            }, 201)
            job, = call(token, route + f"/pipelines/{result['id']}/jobs")
            assert job["ref"] == job["pipeline"]["ref"] == ref
            query = urlencode({"ref": ref})
            assert any(row["id"] == job["id"] for row in call(token, route + "/jobs?" + query))
            assert not call(token, route + "/jobs?ref=missing-ref")
            assert run_job(root, env, base, token, project["id"], ref, tag, runner,
                           {"verify"}, MARKER, "merge_request_event", settle_timeout=12)
        call(owner, member, "DELETE", expected=204)
        call(contributor, request, "POST", expected=404)
        print(json.dumps({"sha": commit, "source_checkout": "success", "target_checkout": "success",
                          "policy_update_and_membership": "pass", "refs": ["feature", target_ref]}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Test GitLab URL with QA_TOKEN and QA_FORK_TOKEN for separate users")
    parser.add_argument("--runner", type=Path, default=os.environ.get("GITLAB_RUNNER"))
    args = parser.parse_args()
    if not args.runner:
        parser.error("set GITLAB_RUNNER or pass --runner")
    with disposable_server(args.base, prefix="ci-mr-pipeline-") as (root, env, base, _, owner):
        if args.base:
            contributor = env["QA_FORK_TOKEN"]
        else:
            contributor = smoke.run(smoke.BINARY, "create-user", "contributor", env=env).stdout.decode().strip()
        exercise(root, env, base, owner, contributor, args.runner, args.base is not None)
