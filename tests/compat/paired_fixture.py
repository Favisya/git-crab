"""Provision and compare the same Git, collaboration, registry and CI fixture on CE and Forge."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_inputs import request
from ci_pipeline_needs_graphql import DOCUMENT, graph, graphql
from generic_packages import registry_request
from run import PIN, api, git, server, smoke

CI_CONFIG = """\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
stages: [setup, check]
default:
  tags: [paired-fixture-dag]
assemble:
  stage: setup
  script: echo assemble
independent:
  stage: check
  needs: []
  script: echo independent
verify:
  stage: check
  needs: [assemble]
  script: echo verify
"""
PACKAGE = b"paired fixture\x00version 1.0.0\n"
ACTORS = {
    "owner": "auth.json",
    "developer": "ci.json",
    "reporter": "migration.json",
    "outsider": "runner.json",
}


def repository(work):
    return {
        "head": git(work, "symbolic-ref", "HEAD"),
        "refs": sorted(git(work, "show-ref", "--dereference").splitlines()),
        "commits": sorted(git(work, "rev-list", "--parents", "--all").splitlines()),
    }


def seed_repository(root, env):
    work = root / "seed"
    identity = env | {
        "GIT_AUTHOR_NAME": "Paired Fixture",
        "GIT_COMMITTER_NAME": "Paired Fixture",
        "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
        "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
    }
    smoke.git(identity, "init", "--object-format=sha1", "-b", "main", work)

    def commit(day, message):
        date = f"2000-01-0{day}T12:00:00Z"
        smoke.git(identity, "add", ".", cwd=work)
        smoke.git(identity | {"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date},
                  "commit", "-m", message, cwd=work)

    (work / "README.md").write_text("# Paired fixture\n", encoding="utf-8")
    (work / ".gitlab-ci.yml").write_text(CI_CONFIG, encoding="utf-8")
    commit(1, "Create the paired fixture")
    smoke.git(identity, "switch", "-c", "review", cwd=work)
    (work / "feature.txt").write_text("A proposed change.\n", encoding="utf-8")
    commit(2, "Propose a change for review")
    smoke.git(identity, "switch", "main", cwd=work)
    (work / "README.md").write_text("# Paired fixture\n\nMain continues independently.\n", encoding="utf-8")
    commit(3, "Continue work on main")
    smoke.git(identity | {"GIT_COMMITTER_DATE": "2000-01-04T12:00:00Z"},
              "tag", "-a", "v1.0.0", "-m", "Paired fixture release", cwd=work)
    return work


def exercise(root, env, base, actors, label, seed, document, stock):
    generated = {}
    seed_graph = repository(seed)
    diff_refs = {
        "base_sha": git(seed, "merge-base", "main", "review"),
        "start_sha": git(seed, "rev-parse", "main"),
        "head_sha": git(seed, "rev-parse", "review"),
    }

    def remember(name, row):
        generated[name] = {key: row[key] for key in ("id", "iid", "created_at", "updated_at") if key in row}
        return row

    def call(path, method="GET", payload=None, expected=200, role="owner"):
        code, body = request(base, actors[role]["token"], path, method, payload)
        assert code == expected, (role, method, path, code, expected, body[:300])
        return json.loads(body) if body else None

    accounts = {role: call("/user", role=role) for role in ACTORS}
    generated["accounts"] = {
        role: {key: row[key] for key in ("id", "username")} for role, row in accounts.items()
    }
    assert len({row["id"] for row in accounts.values()}) == len(ACTORS)
    for role, account in accounts.items():
        assert actors[role]["username"] == account["username"], role

    def person(row):
        role, = [role for role, account in accounts.items() if account["id"] == row["id"]]
        assert accounts[role]["username"] == row["username"], role
        return role

    def credentials(role):
        return smoke.auth(actors[role]["username"], actors[role]["token"])

    def group_record(row, parent, path, name, visibility):
        assert row["parent_id"] == (parent["id"] if parent else None), row
        assert row["full_path"] == path and row["name"] == name and row["visibility"] == visibility, row
        return {
            "path": row["full_path"],
            "parent": parent["full_path"] if parent else None,
            "name": row["name"],
            "visibility": row["visibility"],
        }

    with ExitStack() as cleanup:
        parent = remember("root_group", call("/groups", "POST", {
            "name": "Paired fixture", "path": label, "visibility": "public",
        }, 201))
        parent_path = f"/groups/{parent['id']}"
        if stock:
            cleanup.callback(call, parent_path, "DELETE", expected=202)
        groups = {"root": group_record(call(parent_path), None, label, "Paired fixture", "public")}
        for role, access in (("developer", 30), ("reporter", 20)):
            member = call(parent_path + "/members", "POST", {
                "user_id": accounts[role]["id"], "access_level": access,
            }, 201)
            assert person(member) == role and member["access_level"] == access, member

        projects = {}
        for visibility in ("private", "public"):
            child = remember(visibility + "_group", call("/groups", "POST", {
                "name": visibility.title(), "path": visibility, "parent_id": parent["id"],
                "visibility": visibility,
            }, 201))
            child_path = f"/groups/{child['id']}"
            groups[visibility] = group_record(call(child_path), parent, f"{label}/{visibility}",
                                              visibility.title(), visibility)
            project = remember(visibility + "_project", call("/projects", "POST", {
                "name": "service", "path": "service", "namespace_id": child["id"],
                "visibility": visibility, "default_branch": "main", "auto_devops_enabled": False,
                "initialize_with_readme": False,
            }, 201))
            scope = f"/projects/{project['id']}"
            if stock:
                cleanup.callback(call, scope, "DELETE", expected=202)
            qualified = f"{label}/{visibility}/service"
            assert project["path_with_namespace"] == qualified and project["namespace"]["id"] == child["id"], project
            repo_url = base + "/" + qualified + ".git"
            smoke.git(env, "push", repo_url, "refs/heads/main", "refs/tags/v1.0.0",
                      credentials=credentials("owner"), cwd=seed)
            dev = smoke.git(env, "push", repo_url, "refs/heads/review",
                            credentials=credentials("developer"), cwd=seed)
            denied = smoke.git(env, "push", repo_url, "refs/heads/main:refs/heads/reporter-denied",
                               credentials=credentials("reporter"), cwd=seed, check=False)
            assert denied.returncode != 0, "Reporter wrote a Git ref"
            clone = root / visibility
            smoke.git(env, "clone", "--mirror", repo_url, clone, credentials=credentials("reporter"))
            data = repository(clone)
            assert data == seed_graph, (visibility, data, seed_graph)
            outsider_git = smoke.git(env, "ls-remote", repo_url,
                                     credentials=credentials("outsider"), cwd=seed, check=False)
            anonymous_git = smoke.git(env, "ls-remote", repo_url, cwd=seed, check=False)
            assert (outsider_git.returncode == 0) == (visibility == "public"), visibility
            assert (anonymous_git.returncode == 0) == (visibility == "public"), visibility

            record = call(scope)
            member_rows = call(scope + "/members/all")
            roles = {person(row): row["access_level"] for row in member_rows}
            assert roles == {"owner": 50, "developer": 30, "reporter": 20}, (visibility, roles)
            assert record["namespace"]["id"] == child["id"] and record["default_branch"] == "main"
            assert record["visibility"] == visibility

            issue = remember(visibility + "_issue", call(scope + "/issues", "POST", {
                "title": "Validate paired delivery", "description": "Review the fixture contents.",
                "assignee_ids": [accounts["developer"]["id"]],
            }, 201))
            issue_path = f"{scope}/issues/{issue['iid']}"
            remember(visibility + "_issue_note", call(issue_path + "/notes", "POST",
                     {"body": "The checked-out tree matches."}, 201, role="reporter"))
            current_issue = call(issue_path)
            issue_notes = call(issue_path + "/notes")

            mr = remember(visibility + "_mr", call(scope + "/merge_requests", "POST", {
                "title": "Review the proposed change", "description": "Compare the diverging branches.",
                "source_branch": "review", "target_branch": "main",
            }, 201, role="developer"))
            mr_path = f"{scope}/merge_requests/{mr['iid']}"
            remember(visibility + "_mr_note", call(mr_path + "/notes", "POST",
                     {"body": "Ready for review."}, 201, role="reporter"))
            current_mr = wait_for(lambda: row if ((row := call(mr_path)).get("diff_refs") or {}).get("head_sha") else None,
                                  "merge request diff refs did not appear")
            assert current_mr["diff_refs"] == diff_refs, current_mr["diff_refs"]
            mr_notes = call(mr_path + "/notes")
            for key, rows in (("issue_note", issue_notes), ("mr_note", mr_notes)):
                note, = [row for row in rows if not row["system"]]
                assert note["id"] == generated[visibility + "_" + key]["id"]

            packages = scope + "/packages"
            file_path = packages + "/generic/paired-tools/1.0.0/fixture.bin"
            assert registry_request(base, file_path, actors["developer"]["token"], "PUT", PACKAGE)[0] == 201
            package, = call(packages + "?package_type=generic&package_name=paired-tools")
            remember(visibility + "_package", package)
            package_file, = call(f"{packages}/{package['id']}/package_files")
            remember(visibility + "_package_file", package_file)
            code, headers, downloaded = registry_request(base, file_path, actors["reporter"]["token"])
            digest = hashlib.sha256(PACKAGE).hexdigest()
            assert code == 200 and downloaded == PACKAGE and headers["X-Checksum-Sha256"] == digest
            assert package_file["file_sha256"] == digest and package_file["size"] == len(PACKAGE)

            pipeline = remember(visibility + "_pipeline", call(scope + "/pipeline", "POST",
                                {"ref": "review"}, 201, role="developer"))
            assert pipeline["sha"] == diff_refs["head_sha"] and pipeline["source"] == "api"

            def read_pipeline():
                row = graphql(base, actors["reporter"]["token"], document, qualified, pipeline["iid"])
                return row if row and row["pipeline"] else None

            pipeline_graph = wait_for(read_pipeline, "pipeline dependency graph did not appear")
            assert pipeline_graph["id"] == f"gid://gitlab/Project/{project['id']}"
            assert pipeline_graph["pipeline"]["id"] == f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"
            nodes, job_ids = graph(pipeline_graph["pipeline"])
            generated[visibility + "_jobs"] = job_ids
            jobs = call(f"{scope}/pipelines/{pipeline['id']}/jobs")
            assert {row["name"]: row["id"] for row in jobs} == job_ids
            assert nodes == [
                [[{"name": "assemble", "scheduling": "stage", "needs": []}]],
                [[{"name": "independent", "scheduling": "dag", "needs": []}],
                 [{"name": "verify", "scheduling": "dag", "needs": ["assemble"]}]],
            ], nodes
            mr_endpoints = {
                "mr_list": scope + "/merge_requests",
                "mr": mr_path,
                "mr_notes": mr_path + "/notes",
                "mr_note": f"{mr_path}/notes/{generated[visibility + '_mr_note']['id']}",
            }
            read_endpoints = {"project": scope, "issue": issue_path} | mr_endpoints
            outsider_api = {name: api(base, actors["outsider"]["token"], path)[0]
                            for name, path in read_endpoints.items()}
            anonymous_api = {name: smoke.api(base, "/api/v4" + path)[0]
                             for name, path in mr_endpoints.items()}
            if stock:
                expected = 404 if visibility == "private" else 200
                assert outsider_api == dict.fromkeys(outsider_api, expected), outsider_api
                assert anonymous_api == {
                    "mr_list": expected, "mr": expected, "mr_notes": 401, "mr_note": 401,
                }, anonymous_api
            projects[visibility] = {
                "path": record["path_with_namespace"], "visibility": record["visibility"],
                "default_branch": record["default_branch"],
                "roles": roles, "git": data,
                "acl": {"outsider_http": outsider_api, "anonymous_mr_http": anonymous_api,
                        "outsider_git_read_exit": outsider_git.returncode,
                        "anonymous_git_read_exit": anonymous_git.returncode,
                        "reporter_git_write_exit": denied.returncode, "developer_git_write_exit": dev.returncode},
                "issue": {key: current_issue[key] for key in ("title", "description", "state")}
                | {"author": person(current_issue["author"]),
                   "assignees": sorted(person(row) for row in current_issue["assignees"]),
                   "notes": [{"body": row["body"], "author": person(row["author"])}
                             for row in issue_notes if not row["system"]]},
                "mr": {key: current_mr[key] for key in
                       ("title", "description", "state", "source_branch", "target_branch", "diff_refs")}
                | {"author": person(current_mr["author"]),
                   "notes": [{"body": row["body"], "author": person(row["author"])}
                             for row in mr_notes if not row["system"]]},
                "package": {key: package[key] for key in ("name", "version", "package_type", "status")}
                | {key: package_file[key] for key in ("file_name", "size", "file_sha256")},
                "ci": {key: pipeline[key] for key in ("sha", "ref", "source")}
                | {"graph": nodes, "jobs": {row["name"]: row["stage"] for row in jobs}},
            }

        subgroups = call(parent_path + "/subgroups")
        assert sorted(row["id"] for row in subgroups) == sorted(
            generated[visibility + "_group"]["id"] for visibility in projects
        )
        outsider = actors["outsider"]["token"]
        private_group_read = api(base, outsider, f"/groups/{generated['private_group']['id']}")[0]
        private_graph = graphql(base, outsider, document, projects["private"]["path"],
                                generated["private_pipeline"]["iid"])
        assert private_group_read == 404 and private_graph is None
        return {
            "generated": generated,
            "values": {"groups": groups, "projects": projects,
                       "private_group_outsider_http": private_group_read,
                       "private_ci_graph_outsider": private_graph},
        }


def differing_values(stock, forge, path=""):
    if isinstance(stock, dict) and isinstance(forge, dict) and stock.keys() == forge.keys():
        for key in stock:
            yield from differing_values(stock[key], forge[key], f"{path}.{key}" if path else key)
    elif stock != forge:
        yield path, {"ce": stock, "forge": forge}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ce-base", required=True, help="Disposable stock GitLab CE instance")
    parser.add_argument("--ce-actors", required=True, type=Path,
                        help="Directory with auth.json, ci.json, migration.json and runner.json username/token records")
    parser.add_argument("--upstream", required=True, type=Path, help="Pinned upstream GitLab CE checkout")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, "rev-parse", "HEAD") == PIN
    assert git(args.upstream, "diff", "HEAD", "--", str(DOCUMENT)) == ""
    document = (args.upstream / DOCUMENT).read_text(encoding="utf-8")
    ce = {role: json.loads((args.ce_actors / name).read_text(encoding="utf-8"))
          for role, name in ACTORS.items()}
    label = "ce-pair-" + uuid4().hex[:12]

    with TemporaryDirectory(prefix="paired-ce-fixture-") as temporary:
        root = Path(temporary)
        env = os.environ | {"GIT_CONFIG_GLOBAL": str(root / "gitconfig"), "GIT_CONFIG_NOSYSTEM": "1",
                            "GIT_TERMINAL_PROMPT": "0"}
        seed = seed_repository(root, env)
        ce_work = root / "ce"
        ce_work.mkdir()
        ce_env = env | {"QA_USERNAME": ce["owner"]["username"], "QA_TOKEN": ce["owner"]["token"]}
        with server(ce_work, ce_env, args.ce_base) as (base, _, token):
            status, version = api(base, token, "/version")
            assert status == 200 and version["enterprise"] is False, version
            assert version["version"] == (args.upstream / "VERSION").read_text().strip(), version
            assert len(version["revision"]) >= 7 and PIN.startswith(version["revision"]), version
            stock = exercise(ce_work, ce_env, base, ce, label, seed, document, stock=True)

        forge_work = root / "forge"
        forge_work.mkdir()
        with server(forge_work, env, None) as (base, owner, token):
            actors = {"owner": {"username": owner, "token": token}}
            for role in ("developer", "reporter", "outsider"):
                username = "fixture-" + role
                actors[role] = {"username": username, "token": smoke.run(
                    smoke.BINARY, "create-user", username, env=env,
                ).stdout.decode().strip()}
            forge = exercise(forge_work, env, base, actors, label, seed, document, stock=False)
        with open(smoke.BINARY, "rb") as binary:
            digest = hashlib.file_digest(binary, "sha256").hexdigest()
        changes = dict(differing_values(stock["values"], forge["values"]))
        report = {
            "ce_upstream": PIN, "forge_binary_sha256": digest,
            "ce_version": {key: version[key] for key in ("version", "revision", "enterprise")},
            "git_client": git(seed, "--version"),
            "fixture_revision": git(Path(__file__).resolve().parents[2], "rev-parse", "HEAD"),
            "seed": repository(seed), "namespace": label,
            "ce": stock, "forge": forge, "differences": changes,
        }
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    assert not changes, f"semantic differences in {', '.join(changes)}; see {args.output}"
    print("PASS: paired CE/Forge fixtures have equivalent topology, Git, ACL, review, package and CI values")


if __name__ == "__main__":
    main()
