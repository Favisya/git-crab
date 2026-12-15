"""Compare private projects' package uploads and downloads with a live official Runner job."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import time
from urllib.parse import quote
from urllib.request import Request, urlopen
from uuid import uuid4

from run import api, server, smoke


def exercise(root, env, base, token, peer_token, runner, ce, group_scope=False, publish=False):
    tag = "registry-scope-" + uuid4().hex[:10]

    def call(path, method="GET", payload=None, status=200, credential=token):
        code, value = api(base, credential, path, method, payload)
        assert code == status, (method, path, code, status)
        return value

    with ExitStack() as cleanup:
        def create(suffix, credential, namespace=None):
            namespace = {"namespace_id": namespace} if namespace is not None else {}
            row = call("/projects", "POST", {
                "name": tag + suffix, "visibility": "private", "default_branch": "main",
                "initialize_with_readme": True, "auto_devops_enabled": False,
                **namespace,
            }, status=201, credential=credential)
            path = f"/projects/{row['id']}"
            cleanup.callback(call, path, "DELETE", status=202, credential=credential)
            return row, path

        destination, dest = create("-files", token)
        peer = call("/user", credential=peer_token)
        owner = call("/user")
        setting = dest + "/job_token_scope"
        groups_path = setting + "/groups_allowlist"
        if group_scope:
            def group(suffix, credential, parent=None):
                row = call("/groups", "POST", {
                    "name": tag + suffix, "path": tag + suffix, "visibility": "private",
                    **({"parent_id": parent} if parent is not None else {}),
                }, status=201, credential=credential)
                if ce and parent is None:
                    cleanup.callback(call, f"/groups/{row['id']}", "DELETE", status=202, credential=credential)
                return row

            parent = group("-parent", peer_token)
            child = group("-child", peer_token, parent["id"])
            unrelated = group("-other", token)
            group_link = {"target_group_id": parent["id"]}
            assert call(groups_path) == []
            call(groups_path, "POST", {}, status=400)
            call(groups_path, "POST", {"target_group_id": destination["namespace"]["id"]}, status=404)
            call(groups_path, "POST", group_link, status=400)
            call(f"/groups/{parent['id']}/members", "POST", {"user_id": owner["id"], "access_level": 30},
                 status=201, credential=peer_token)
            source_membership = f"/groups/{parent['id']}/members/{owner['id']}"
            source, origin = create("-build", peer_token, child["id"])
            assert source["path_with_namespace"].startswith(child["full_path"] + "/")
        else:
            source, origin = create("-build", peer_token)
            call(origin + "/members", "POST", {"user_id": owner["id"], "access_level": 30},
                 status=201, credential=peer_token)
            source_membership = origin + f"/members/{owner['id']}"

        def restore_membership():
            call(dest + "/members", "POST", {"user_id": peer["id"], "access_level": 30}, status=201)

        restore_membership()
        allowlist = setting + "/allowlist"
        link = {"target_project_id": source["id"]}
        assert call(setting) == {"inbound_enabled": True, "outbound_enabled": False}
        call(setting, status=403, credential=peer_token)
        call(allowlist, "POST", link, status=403, credential=peer_token)
        assert [row["id"] for row in call(allowlist)] == [destination["id"]]
        assert call(f"/projects/{quote(destination['path_with_namespace'], safe='')}/job_token_scope") == call(setting)
        if group_scope:
            call(groups_path, status=403, credential=peer_token)
            call(groups_path, "POST", group_link, status=403, credential=peer_token)

        address = dest + "/packages/generic/scope/1/fixture.bin"
        data = bytes(range(256)) * 23
        if not publish:
            upload = Request(base + "/api/v4" + address, method="PUT", data=data, headers={
                "PRIVATE-TOKEN": token, "Content-Type": "application/octet-stream",
            })
            with urlopen(upload, timeout=20) as response:
                assert response.status == 201

        success = 201 if publish else 200
        expected = {"before-link": 404}
        if group_scope:
            expected["unrelated"] = 404
        expected["allowed"] = success
        if publish:
            expected["reporter"] = 403
        expected.update({"no-membership": 404, "membership-restored": success})
        if group_scope:
            expected.update({"group-removed": 404, "group-restored": success,
                             "group-removed-with-project": success, "all-links-removed": 404})
        else:
            expected.update({"link-removed": 404, "disable-refused": 404, "scope-reenabled": 404})
        shared = root / "coordination"
        shared.mkdir()
        curl_arguments = f'"$CI_API_V4_URL{address}"'
        if publish:
            (shared / "upload.bin").write_bytes(data)
            curl_arguments = f'--upload-file upload.bin "$CI_API_V4_URL{dest}/packages/generic/scope/$step/fixture.bin"'
        script = f'''
set -eu
cd {shlex.quote(str(shared))}
for step in {" ".join(expected)}; do
  tries=0
  while ! test -f "go-$step"; do
    tries=$((tries + 1))
    test "$tries" -lt 280
    sleep .25
  done
  mode=$(cat "go-$step")
  if test "$mode" = basic; then
    set -- --user "gitlab-ci-token:$CI_JOB_TOKEN"
  else
    set -- --header "JOB-TOKEN: $CI_JOB_TOKEN"
  fi
  status=$(curl --silent --show-error --max-time 15 "$@" -o "body-$step" -w '%{{http_code}}' \
    {curl_arguments})
  if test "$status" = 200; then
    sha256sum "body-$step" | cut -f1 -d' ' >"sum-$step"
  fi
  printf '%s\\n' "$status" >"temporary-$step"
  mv "temporary-$step" "result-$step"
done
'''
        config = {"check_registry": {"tags": [tag], "script": [script]}}
        commit = call(origin + "/repository/commits", "POST", {
            "branch": "main", "commit_message": "Check scoped packages with a running job",
            "actions": [{"action": "create", "file_path": ".gitlab-ci.yml", "content": json.dumps(config)}],
        }, status=201, credential=peer_token)
        registered = call("/user/runners", "POST", {
            "project_id": source["id"], "runner_type": "project_type", "tag_list": [tag],
            "run_untagged": False,
        }, status=201, credential=peer_token)
        cleanup.callback(call, f"/runners/{registered['id']}", "DELETE", status=204, credential=peer_token)
        runner_env = {"PATH": env["PATH"], "LANG": "C.UTF-8", "HOME": str(root), "CI_SERVER_URL": base,
                      "CONFIG_FILE": str(root / "runner.toml"), "RUNNER_BUILDS_DIR": str(root / "builds"),
                      "RUNNER_CACHE_DIR": str(root / "cache")}
        register = subprocess.run([runner, "register", "--non-interactive", "--executor", "shell", "--name", tag],
                                  cwd=root, env=runner_env | {"CI_SERVER_TOKEN": registered["token"]},
                                  capture_output=True, timeout=45)
        assert register.returncode == 0, register.returncode
        with tempfile.TemporaryFile() as log, subprocess.Popen(
            [runner, "run-single", "-r", tag, "--max-builds", "1", "--wait-timeout", "55"],
            cwd=root, env=runner_env, stdout=log, stderr=subprocess.STDOUT,
        ) as process:
            observations = {}

            def observe(step, authenticate="header"):
                (shared / "go-pending").write_text(authenticate)
                (shared / "go-pending").rename(shared / ("go-" + step))
                result = shared / ("result-" + step)
                deadline = time.monotonic() + 58
                while not result.exists():
                    assert process.poll() is None and time.monotonic() < deadline, (step, process.poll())
                    time.sleep(.2)
                status = int(result.read_text())
                if status == 200:
                    assert (shared / ("body-" + step)).read_bytes() == data
                    assert (shared / ("sum-" + step)).read_text().strip() == hashlib.sha256(data).hexdigest()
                observations[step] = status

            try:
                observe("before-link")
                if group_scope:
                    call(groups_path, "POST", {"target_group_id": unrelated["id"]}, status=201)
                    observe("unrelated")
                    assert call(groups_path, "POST", group_link, status=201) == {
                        "source_project_id": destination["id"], "target_group_id": parent["id"],
                    }
                    call(groups_path, "POST", group_link, status=400)
                    pages = [call(groups_path + f"?per_page=1&page={page}") for page in (1, 2)]
                    assert all(len(page) == 1 for page in pages)
                    assert {page[0]["id"]: page[0]["name"] for page in pages} == {
                        parent["id"]: parent["name"], unrelated["id"]: unrelated["name"],
                    }
                    assert all(page[0]["web_url"].startswith(base) for page in pages)
                else:
                    assert call(allowlist, "POST", link, status=201) == {
                        "source_project_id": destination["id"], "target_project_id": source["id"],
                    }
                    call(allowlist, "POST", link, status=400)
                    page = call(allowlist + "?per_page=1&page=2")
                    assert len(page) == 1 and page[0]["path_with_namespace"] == source["path_with_namespace"]
                observe("allowed", "basic")
                if publish:
                    call(dest + f"/members/{peer['id']}", "PUT", {"access_level": 20})
                    observe("reporter")
                call(dest + f"/members/{peer['id']}", "DELETE", status=204)
                observe("no-membership")
                restore_membership()
                observe("membership-restored")
                if group_scope:
                    group_path = groups_path + f"/{parent['id']}"
                    call(group_path, "DELETE", status=403, credential=peer_token)
                    call(group_path, "DELETE", status=204)
                    call(group_path, "DELETE", status=400)
                    observe("group-removed")
                    call(groups_path, "POST", group_link, status=201)
                    observe("group-restored")
                    call(allowlist, "POST", link, status=201)
                    call(group_path, "DELETE", status=204)
                    observe("group-removed-with-project")
                    call(allowlist + f"/{source['id']}", "DELETE", status=204)
                    observe("all-links-removed")
                else:
                    call(allowlist + f"/{source['id']}", "DELETE", status=204)
                    call(allowlist + f"/{source['id']}", "DELETE", status=400)
                    observe("link-removed")
                    call(setting, "PATCH", {"enabled": False}, status=400)
                    assert call(setting)["inbound_enabled"] is True
                    observe("disable-refused")
                    call(setting, "PATCH", {"enabled": True}, status=204)
                    observe("scope-reenabled")
                assert process.wait(timeout=30) == 0
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
        deadline = time.monotonic() + 15
        while True:
            pipelines = call(origin + "/pipelines", credential=peer_token)
            if len(pipelines) == 1 and pipelines[0]["status"] == "success":
                break
            assert time.monotonic() < deadline, [pipeline["status"] for pipeline in pipelines]
            time.sleep(.2)
        assert observations == expected, observations
        status_field = "running_job_upload_status" if publish else "running_job_download_status"
        output = {"target": "GitLab CE" if ce else "Forge", status_field: observations}
        if publish:
            provenance = (source["id"], pipelines[0]["id"], commit["id"], peer["username"])
            check_publication(call, base, dest, provenance, peer_token, source_membership, data, observations, token)
            output["private_source_pipeline_fields_follow_reader_membership"] = True
        print(json.dumps(output, indent=2))


def check_publication(call, base, dest, expected_pipeline, peer_token, source_membership, data, observations, token):
    registry = dest + "/packages"
    versions = {step for step, status in observations.items() if status == 201}

    def provenance(row):
        assert (row["project_id"], row["id"], row["sha"], row["user"]["username"]) == expected_pipeline

    def inspect(show_pipeline):
        packages = call(registry + "?package_name=scope")
        assert {row["version"] for row in packages} == versions
        for package in packages:
            path = registry + f"/{package['id']}"
            detail = call(path)
            files = call(path + "/package_files")
            assert len(files) == 1 and files[0]["file_sha256"] == hashlib.sha256(data).hexdigest()
            history = detail["versions"]
            assert {row["version"] for row in history} == versions - {package["version"]}
            if show_pipeline:
                for entity in (package, detail, *history):
                    provenance(entity["pipeline"])
                [file_pipeline] = files[0]["pipelines"]
                provenance(file_pipeline)
            else:
                assert all("pipeline" not in row and "pipelines" not in row
                           for row in (package, detail, *history, *files))
                url = base + "/api/v4" + registry + f"/generic/scope/{package['version']}/fixture.bin"
                with urlopen(Request(url, headers={"PRIVATE-TOKEN": token}), timeout=15) as response:
                    assert response.read() == data

    inspect(True)
    call(source_membership, "DELETE", status=204, credential=peer_token)
    source_id, pipeline_id, _, _ = expected_pipeline
    call(f"/projects/{source_id}/pipelines/{pipeline_id}", status=404)
    inspect(False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--runner", required=True)
    parser.add_argument("--group", action="store_true", help="Allow a parent group of the source project")
    parser.add_argument("--publish", action="store_true", help="Publish with a job token and verify private provenance")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="scope-job-") as tmp:
        directory = Path(tmp)
        env = os.environ.copy()
        with server(directory, env, args.base) as (base, _, token):
            peer = (env["QA_PEER_TOKEN"] if args.base else
                    smoke.run(smoke.BINARY, "create-user", "registry-builder", env=env).stdout.decode().strip())
            exercise(directory, env, base, token, peer, args.runner, bool(args.base), args.group, args.publish)
