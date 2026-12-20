"""Real GitLab group form requests, public discovery and private ancestry on PostgreSQL."""
import json
import os
from pathlib import Path
import tempfile
from urllib import error, parse, request

import smoke


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        credentials = {}
        for name in ("alice", "bob"):
            token = smoke.run(smoke.BINARY, "create-user", name, env=env).stdout.decode().strip()
            credentials[name] = smoke.auth(name, token)
        with smoke.application(root, env) as base:
            def get(path, user=None):
                status, data = smoke.api(base, "/api/v4/" + path, credentials.get(user))
                return status, json.loads(data)
            def post_form(path, fields, user="alice"):
                req = request.Request(base + "/api/v4/" + path, method="POST", data=parse.urlencode(fields).encode(),
                                      headers={"Authorization": credentials[user], "Content-Type":"application/x-www-form-urlencoded"})
                try:
                    with request.urlopen(req) as out:
                        return out.status, json.load(out)
                except error.HTTPError as out:
                    return out.code, json.load(out)
            def create(name, user="alice", visibility=None, parent=None, **options):
                fields = {"path": name, "name": name, "require_two_factor_authentication": "false", "avatar": ""} | options
                if parent is not None:
                    fields["parent_id"] = str(parent)
                if visibility is not None:
                    fields["visibility"] = visibility
                return post_form("groups", fields, user)
            status, outer = create("shared", visibility="public")
            assert status == 201 and outer["visibility"] == "public", (status, outer)
            status, private = create("private")
            assert status == 201 and private["visibility"] == "private"
            assert create("reject", visibility="public", parent=private["id"])[0] == 400
            status, child = create("child", visibility="public", parent=outer["id"])
            assert status == 201 and child["parent_id"] == outer["id"]
            assert create("hidden", parent=outer["id"])[0] == 201
            assert create("unauthorized", user="bob", visibility="public", parent=outer["id"])[0] in (403, 404)
            status, enforcing = create("mfa-required", require_two_factor_authentication="true",
                                       two_factor_grace_period="2")
            assert status == 201 and enforcing["require_two_factor_authentication"]
            assert enforcing["two_factor_grace_period"] == 2
            status, new_member = get("user", "bob")
            assert status == 200
            status, added = post_form(f"groups/{enforcing['id']}/members", {
                "user_id": new_member["id"], "access_level": 30,
            })
            assert status == 201 and added["id"] == new_member["id"] and added["access_level"] == 30
            policy_path = "/api/v4/groups/" + str(enforcing["id"])
            assert smoke.api(base, policy_path, credentials["alice"], "PUT", {"two_factor_grace_period": -1})[0] == 400
            status, policy = smoke.api(base, policy_path, credentials["alice"], "PUT",
                                      {"require_two_factor_authentication": False})
            assert status == 200 and not json.loads(policy)["require_two_factor_authentication"]
            for user in (None, "bob"):
                assert get("groups/shared", user)[1]["access_level"] == 0
                assert get("groups/private", user)[0] == 404
                assert get("groups/shared%2Fhidden", user)[0] == 404
                assert [g["path"] for g in get("groups/shared/subgroups", user)[1]] == ["child"]
                assert {g["path"] for g in get("groups?search=shared", user)[1]} == {"shared","child"}
            assert {g["path"] for g in get("groups/shared/subgroups","alice")[1]} == {"child","hidden"}
            assert get("namespaces")[0] == 401
            status, project = post_form("projects", {"name":"forms", "namespace_id":outer["id"],
                "initialize_with_readme":"true", "auto_devops_enabled":"false"})
            assert status == 201 and project["visibility"] == "private", (status, project)
            children = "/groups/shared/-/children.json?active=true&sort=name_asc"
            for user in (None, "bob"):
                status, page = smoke.api(base, "/groups/shared", credentials.get(user))
                assert status == 200 and b'js-groups-show-app' in page
                status, rows = smoke.api(base, children, credentials.get(user))
                assert status == 200 and [g["path"] for g in json.loads(rows)] == ["child"]
                # Expanding an unrelated parent or searching cannot disclose private names.
                for query in ("&parent_id=" + str(private["id"]), "&filter=hidden", "&filter=forms"):
                    status, rows = smoke.api(base, children + query, credentials.get(user))
                    assert status == 200 and not json.loads(rows)
            status, rows = smoke.api(base, children, credentials["alice"])
            assert status == 200 and [g["path"] for g in json.loads(rows)] == ["child", "hidden", "forms"]
            path = f"projects/{project['id']}/"
            status, issue = post_form(path+"issues", {"title":"Form issue", "description":"UTF-8 ✓"})
            assert status == 201 and issue["description"] == "UTF-8 ✓", (status, issue)
            status, branch = post_form(path+"repository/branches", {"branch":"review/forms", "ref":"main"})
            assert status == 201 and branch["name"] == "review/forms", (status, branch)
            status, tag = post_form(path+"repository/tags", {"tag_name":"v1", "ref":"review/forms", "message":"from form"})
            assert status == 201 and branch["commit"]["id"] == tag["commit"]["id"], (status, tag)
    print("PASS: form-encoded groups, real public and private discovery, nested visibility and owner-only creation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-groups-public-") as directory:
        exercise(Path(directory), os.environ.copy())
