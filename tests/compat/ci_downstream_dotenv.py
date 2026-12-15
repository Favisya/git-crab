"""Verify narrow downstream dotenv behavior against pinned CE and the Forge binary."""

import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, disposable_server, git, smoke

PRODUCER_MARKER = b"dotenv-report-written"
CONSUMER_MARKER = b"dotenv-forward-verified"
OPTIONAL_MARKER = b"dotenv-report-written-before-failure"


@contextmanager
def restartable_forge():
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="ci-dotenv-restart-") as directory:
        root = Path(directory)
        with smoke.cluster(root, env) as dsn, ExitStack() as servers:
            env["DATABASE_URL"] = dsn
            token = smoke.run(smoke.BINARY, "create-user", "tester", env=env).stdout.decode().strip()
            base = servers.enter_context(smoke.application(root, env))
            port = urlsplit(base).port

            def restart():
                servers.close()
                assert servers.enter_context(smoke.application(root, env, port=port)) == base

            yield root, env, base, "tester", token, restart


def exercise(root, env, base, username, token, official_runner, restart=None, peer_token=None):
    suffix = uuid4().hex[:8]
    source_label = f"dotenv-source-{suffix}"
    failure_label = f"dotenv-failure-{suffix}"
    target_label = f"dotenv-target-{suffix}"
    env = env | {
        "GIT_AUTHOR_NAME": "CI dotenv fixture", "GIT_AUTHOR_EMAIL": "ci-dotenv@example.invalid",
        "GIT_COMMITTER_NAME": "CI dotenv fixture", "GIT_COMMITTER_EMAIL": "ci-dotenv@example.invalid",
    }

    def call(method, path, body=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, body)
        allowed = expected if isinstance(expected, tuple) else (expected,)
        assert code in allowed, (method, path, code, allowed)
        return result

    with ExitStack() as cleanup:
        def create(name):
            project = call("POST", "/projects", {
                "name": name, "visibility": "private", "initialize_with_readme": True,
                "default_branch": "main", "auto_devops_enabled": False,
                "ci_pipeline_variables_minimum_override_role": "maintainer",
            }, 201)
            route = f"/projects/{project['id']}"
            cleanup.callback(call, "DELETE", route, expected=(202, 204))
            return project, route

        def push(project, files):
            path = root / project["path"]
            remote = f"{base}/{project['path_with_namespace']}.git"
            credentials = smoke.auth(username, token)
            smoke.git(env, "clone", "--branch", "main", remote, path, credentials=credentials)
            for name, content in files.items():
                (path / name).write_text(content)
            smoke.git(env, "add", ".", cwd=path)
            smoke.git(env, "commit", "-m", "Record dotenv fixture", cwd=path)
            sha = smoke.git(env, "rev-parse", "HEAD", cwd=path).stdout.decode().strip()
            smoke.git(env, "push", "-o", "ci.skip", remote, "HEAD:refs/heads/main",
                      cwd=path, credentials=credentials)
            return sha

        source, source_route = create(source_label)
        target, target_route = create(target_label)
        push(target, {".gitlab-ci.yml": f"""
inspect:
  tags: [{target_label}]
  script:
    - test "$CI_PIPELINE_SOURCE" = pipeline
    - test "$DOTENV_FIXTURE" = from-report
    - test "$COLLISION" = from-api
    - test -n "$PRODUCER_JOB"
    - test "$OPTIONAL_REPORT" = available
    - test "$REPORT_EXPANSION" = before--after
    - echo {CONSUMER_MARKER.decode()}
"""})

        sha = push(source, {
            "child.yml": "inspect: {script: echo child}\n",
            ".gitlab-ci.yml": f"""
stages: [produce, dispatch]
variables:
  DOTENV_FIXTURE: from-yaml
  COLLISION: from-yaml
produce:
  stage: produce
  tags: [{source_label}]
  script:
    - 'printf "DOTENV_FIXTURE=from-report\\nCOLLISION=from-report\\nPRODUCER_JOB=%s" "$CI_JOB_ID" > sample.env'
    - >-
      printf '\\357\\273\\277REPORT_EXPANSION=before-${{FORGE_UNDEFINED_DOTENV_TEST}}-after\\n' > z-extra.env
    - echo {PRODUCER_MARKER.decode()}
  artifacts:
    access: none
    reports:
      dotenv: [sample.env, z-extra.env]
optional_producer:
  stage: produce
  tags: [{failure_label}]
  allow_failure: true
  script:
    - echo 'OPTIONAL_REPORT=available' > optional.env
    - echo {OPTIONAL_MARKER.decode()}
    - exit 7
  artifacts:
    reports:
      dotenv: optional.env
normal_child:
  stage: dispatch
  trigger:
    include: child.yml
explicit_child:
  stage: dispatch
  needs: [produce]
  trigger:
    include: child.yml
    forward: {{pipeline_variables: true}}
no_artifact_child:
  stage: dispatch
  needs: [{{job: produce, artifacts: false}}]
  trigger:
    include: child.yml
    forward: {{pipeline_variables: true}}
explicit_target:
  stage: dispatch
  trigger:
    project: '{target["path_with_namespace"]}'
    forward: {{pipeline_variables: true}}
""",
        })
        parent = call("POST", source_route + "/pipeline", {
            "ref": "main", "variables": [{"key": "COLLISION", "value": "from-api"}],
        }, 201)
        assert parent["sha"] == sha, (parent["sha"], sha)
        parent_route = source_route + f"/pipelines/{parent['id']}"
        initial = call("GET", parent_route + "/jobs")
        producer, = (job for job in initial if job["name"] == "produce")
        planned, = (
            row for row in call("GET", parent_route + "/bridges") if row["name"] == "explicit_child"
        )
        call("POST", source_route + f"/jobs/{planned['id']}/retry", expected=403)
        call("POST", target_route + f"/jobs/{planned['id']}/retry", expected=404)

        def runner(project, label, job, marker, source, status="success"):
            route = f"/projects/{project['id']}"
            try:
                assert run_job(root, env, base, token, project["id"], "main", label,
                               official_runner, {job}, marker, source, settle_timeout=20, expected_status=status)
            except AssertionError as error:
                states = []
                for pipeline in call("GET", route + f"/pipelines?ref=main&source={source}"):
                    for row in call("GET", route + f"/pipelines/{pipeline['id']}/jobs"):
                        if row["name"] != job:
                            continue
                        _, trace = smoke.api(base, "/api/v4" + route + f"/jobs/{row['id']}/trace", "Bearer " + token)
                        states.append({
                            "status": row["status"], "failure_reason": row.get("failure_reason"),
                            "script_marker": marker in trace,
                            "artifact_rejected": b"Uploading artifacts" in trace and b"400 Bad Request" in trace,
                        })
                raise AssertionError(f"Runner did not complete expected {job}: {states}") from error

        runner(source, source_label, "produce", PRODUCER_MARKER, "api")
        runner(source, failure_label, "optional_producer", OPTIONAL_MARKER, "api", "failed")
        producer_route = source_route + f"/jobs/{producer['id']}"
        artifacts = call("GET", producer_route)["artifacts"]
        report, = (item for item in artifacts if item["file_type"] == "dotenv")
        assert report["file_format"] == "gzip" and report["size"] > 0
        call("GET", producer_route + "/artifacts", expected=(403, 404))
        names = {"normal_child", "explicit_child", "no_artifact_child", "explicit_target"}

        def bridges(exclude_id=None):
            current = {
                row["name"]: row for row in call("GET", parent_route + "/bridges")
                if row["id"] != exclude_id
            }
            if names.issubset(current) and all(
                current[name]["status"] == "success" and current[name]["downstream_pipeline"]
                for name in names
            ):
                return current
            return None

        def variables(row, project_route):
            target_id = row["downstream_pipeline"]["id"]
            items = call("GET", project_route + f"/pipelines/{target_id}/variables")
            return {item["key"]: item["value"] for item in items}

        def latest(name, previous, status):
            candidates = [
                row for row in call("GET", parent_route + "/bridges")
                if row["name"] == name and row["id"] > previous
            ]
            row = max(candidates, key=lambda row: row["id"], default=None)
            return row if row and row["status"] == status else None

        first = wait_for(bridges, "initial dotenv bridges did not create their downstream pipelines")
        disabled = variables(first["normal_child"], source_route)
        assert disabled.get("DOTENV_FIXTURE") == "from-yaml" and "PRODUCER_JOB" not in disabled
        assert disabled.get("COLLISION") == "from-yaml"
        no_artifact = variables(first["no_artifact_child"], source_route)
        assert no_artifact.get("DOTENV_FIXTURE") == "from-yaml" and "PRODUCER_JOB" not in no_artifact
        assert no_artifact.get("COLLISION") == "from-api"
        for bridge_key, project_route in [("explicit_child", source_route), ("explicit_target", target_route)]:
            inherited = variables(first[bridge_key], project_route)
            assert inherited.get("DOTENV_FIXTURE") == "from-report"
            assert inherited.get("COLLISION") == "from-api"
            assert inherited.get("PRODUCER_JOB") == str(producer["id"])
            assert inherited.get("REPORT_EXPANSION") == "before--after"
            if bridge_key == "explicit_target":
                assert inherited.get("OPTIONAL_REPORT") == "available"
            else:
                assert "OPTIONAL_REPORT" not in inherited
        runner(target, target_label, "inspect", CONSUMER_MARKER, "pipeline")

        repeated_producer = call("POST", source_route + f"/jobs/{producer['id']}/retry", expected=201)
        assert repeated_producer["id"] != producer["id"]
        runner(source, source_label, "produce", PRODUCER_MARKER, "api")
        if restart:
            restart()
        first_bridge = first["explicit_child"]
        repeated_bridge = call("POST", source_route + f"/jobs/{first_bridge['id']}/retry", expected=201)
        assert repeated_bridge["id"] != first_bridge["id"]
        second = wait_for(lambda: bridges(first_bridge["id"]), "retried bridge did not settle")
        report = variables(second["explicit_child"], source_route)
        assert report.get("PRODUCER_JOB") == str(repeated_producer["id"]), report.keys()
        assert second["explicit_child"]["downstream_pipeline"]["id"] != first_bridge["downstream_pipeline"]["id"]
        previous_id = first_bridge["downstream_pipeline"]["id"]
        assert call("GET", source_route + f"/pipelines/{previous_id}")["id"] == previous_id
        denied_target = second["explicit_target"]
        if peer_token:
            peer = call("GET", "/user", credential=peer_token)["id"]
            for project_route in [source_route, target_route]:
                call("POST", project_route + "/members", {"user_id": peer, "access_level": 40}, 201)
                wait_for(
                    lambda: api(base, peer_token, project_route, "GET")[0] == 200,
                    "new project grant did not become visible",
                )
            route = source_route + f"/jobs/{denied_target['id']}/retry"
            call("POST", route, expected=201, credential=peer_token)
            allowed = wait_for(
                lambda: latest("explicit_target", denied_target["id"], "success"),
                "bridge retried by permitted peer did not settle",
            )
            forwarded = variables(allowed, target_route)
            assert forwarded.get("PRODUCER_JOB") == str(repeated_producer["id"])
            call("DELETE", target_route + f"/members/{peer}", expected=204)
            wait_for(
                lambda: api(base, peer_token, target_route, "GET")[0] == 404,
                "revoked target grant remained readable",
            )
            before_revoke = len(call("GET", target_route + "/pipelines?source=pipeline"))
            route = source_route + f"/jobs/{allowed['id']}/retry"
            call("POST", route, expected=201, credential=peer_token)
            denied_target = wait_for(
                lambda: latest("explicit_target", allowed["id"], "failed"),
                "bridge retried after target membership revocation did not fail",
            )
            assert denied_target.get("failure_reason") == "downstream_bridge_project_not_found"
            assert denied_target["downstream_pipeline"] is None
            assert len(call("GET", target_route + "/pipelines?source=pipeline")) == before_revoke
        call("PUT", target_route, {"ci_pipeline_variables_minimum_override_role": "no_one_allowed"})
        target_count = len(call("GET", target_route + "/pipelines?source=pipeline"))
        call("POST", source_route + f"/jobs/{denied_target['id']}/retry", expected=201)
        denied = wait_for(
            lambda: latest("explicit_target", denied_target["id"], "failed"),
            "target variable policy did not stop the retried bridge",
        )
        refusal = denied.get("failure_reason")
        assert refusal == "downstream_pipeline_creation_failed", refusal
        assert denied["downstream_pipeline"] is None
        assert len(call("GET", target_route + "/pipelines?source=pipeline")) == target_count
        call("DELETE", source_route + f"/jobs/{repeated_producer['id']}/artifacts", expected=204)
        current_bridge = second["explicit_child"]
        call("POST", source_route + f"/jobs/{current_bridge['id']}/retry", expected=201)
        third = wait_for(
            lambda: latest("explicit_child", current_bridge["id"], "success"),
            "bridge after report deletion did not settle",
        )
        final_report = variables(third, source_route)
        assert final_report.get("DOTENV_FIXTURE") == "from-yaml"
        assert final_report.get("COLLISION") == "from-api" and "PRODUCER_JOB" not in final_report
        return {
            "sha": sha, "runner": "official GitLab Runner",
            "default_skips_dotenv": True, "explicit_child": True, "explicit_multi_project": True,
            "artifacts_false_skips_dotenv": True, "download_access_none_still_inherits": True,
            "api_override_priority": True, "latest_source_retry_report_selected": True,
            "allowed_failure_report_follows_configured_dependencies": True,
            "multimember_bom_and_unavailable_report_reference": True,
            "deleted_report_not_reused": True, "target_policy_revalidated_on_retry": True,
            "target_policy_failure_reason": refusal,
            "pending_and_foreign_bridge_retries_denied": True, "prior_downstream_kept": True,
        } | ({"report_survives_restart_before_bridge_retry": True} if restart else {}) | (
            {"target_membership_revocation_stops_forwarding": True} if peer_token else {}
        )


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--base", help="Disposable GitLab CE with QA_USERNAME, QA_TOKEN and QA_PEER_TOKEN")
    cli.add_argument("--restart", action="store_true", help="Restart isolated Forge before retrying a bridge")
    cli.add_argument("--upstream", type=Path, required=True)
    cli.add_argument("--runner", type=Path, required=True)
    cli.add_argument("--output", type=Path, required=True)
    args = cli.parse_args()
    assert git(args.upstream, "rev-parse", "HEAD") == PIN
    if args.restart and args.base:
        cli.error("--restart is available for the isolated Forge server")
    if args.restart:
        with restartable_forge() as (root, env, base, username, token, restart):
            peer = smoke.run(smoke.BINARY, "create-user", "dotenv-peer", env=env).stdout.decode().strip()
            report = exercise(root, env, base, username, token, args.runner, restart, peer)
    else:
        with disposable_server(args.base, prefix="ci-downstream-dotenv-") as (root, env, base, username, token):
            peer = env["QA_PEER_TOKEN"] if args.base else smoke.run(
                smoke.BINARY, "create-user", "dotenv-peer", env=env,
            ).stdout.decode().strip()
            report = exercise(root, env, base, username, token, args.runner, peer_token=peer)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print("PASS: downstream dotenv, latest retry, artifact deletion and official Runner")
