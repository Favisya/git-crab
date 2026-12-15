"""Check the fine-grained PAT browser form, stock GraphQL table and actual Git authorization."""

import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from account_settings_browser import ROTATE, TOKENS
import smoke
from work_item_session import password, sign_in

QUERY = Path(__file__).with_name("profile_personal_access_tokens.graphql").read_text()


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env["DATABASE_URL"] = dsn
        for user in ("alice", "peer"):
            smoke.run(smoke.BINARY, "create-user", user, env=env)
        alice_password = password(env, "alice")
        peer_password = password(env, "peer")
        with smoke.application(root, env) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            page, peer = browser.new_page(), browser.new_page()
            sign_in(page, base, "alice", alice_password)
            sign_in(peer, base, "peer", peer_password)
            headers = {"Origin": base}
            owner = page.request.get(base + "/api/v4/user").json()
            projects = []
            for name in ("selected", "other"):
                response = page.request.post(base + "/api/v4/projects", headers=headers, data={
                    "name": name, "visibility": "private", "initialize_with_readme": True,
                })
                assert response.status == 201
                projects.append(response.json())

            page.goto(base + TOKENS)
            page.get_by_role("link", name="Generate fine-grained token").click()
            page.get_by_label("Name", exact=True).fill("Selected project client")
            page.locator('[name="access"]').select_option("SELECTED_MEMBERSHIPS")
            page.locator('[name="resourceIds"]').select_option(f"gid://gitlab/Project/{projects[0]['id']}")
            page.locator('[name="permissions"]').select_option(["read_project", "read_repository", "download_code"])
            page.get_by_role("button", name="Generate token").click()
            secret_field = page.get_by_label("Copy this token before leaving this page.")
            expect(secret_field).to_be_visible()
            key = secret_field.input_value()
            selected, other = (f"/api/v4/projects/{project['id']}" for project in projects)

            def request(path, token=key):
                return peer.request.get(base + path, headers={"PRIVATE-TOKEN": token}).status

            for path in (selected, selected + "/repository/tree", "/api/v4/projects/alice%2Fselected"):
                assert request(path) == 200
            for path in (other, other + "/repository/tree", selected + "/repository/branches", "/api/v4/user"):
                assert request(path) == 403
            assert smoke.git(env, "ls-remote", base + "/alice/selected.git", credentials=smoke.auth("alice", key)).stdout
            assert smoke.git(env, "ls-remote", base + "/alice/other.git", credentials=smoke.auth("alice", key),
                             check=False).returncode
            write = peer.request.post(base + selected + "/repository/branches",
                                      headers={"PRIVATE-TOKEN": key},
                                      data={"branch": "ungranted", "ref": projects[0]["default_branch"]})
            assert write.status == 403
            clone = root / "selected"
            credentials = smoke.auth("alice", key)
            smoke.git(env, "clone", base + "/alice/selected.git", str(clone), credentials=credentials)
            assert smoke.git(env, "push", "origin", "HEAD:refs/heads/ungranted",
                             cwd=clone, credentials=credentials, check=False).returncode

            def records():
                response = page.request.post(base + "/api/graphql", headers=headers, data={
                    "query": QUERY, "variables": {"id": f"gid://gitlab/User/{owner['id']}", "first": 20},
                }).json()
                assert not response.get("errors"), response.get("errors")
                return response["data"]["user"]["personalAccessTokens"]["nodes"]

            original = next(row for row in records() if row["name"] == "Selected project client")
            scope = original["scopes"][0]
            assert original["granular"] and scope["access"] == "SELECTED_MEMBERSHIPS"
            assert scope["__typename"] == "AccessTokenGranularScope"
            assert scope["project"]["fullPath"] == scope["namespace"]["fullPath"] == "alice/selected"
            assert {permission["name"] for permission in scope["permissions"]} == {
                "read_project", "read_repository", "download_code",
            }
            denied = peer.request.post(base + "/api/graphql", headers=headers, data={
                "query": ROTATE, "variables": {"id": original["id"]},
            }).json()
            assert denied.get("errors")

            page.get_by_role("link", name="Back to personal access tokens").click()
            token_row = page.get_by_role("row").filter(has_text="Selected project client")
            page.once("dialog", lambda dialog: dialog.accept())
            token_row.get_by_role("button", name="Rotate").click()
            expect(secret_field).to_be_visible()
            replacement = secret_field.input_value()
            assert request(selected) == 401
            assert request(selected, replacement) == 200
            assert request(other, replacement) == 403
            page.once("dialog", lambda dialog: dialog.accept())
            token_row.get_by_role("button", name="Revoke").click()
            expect(token_row).to_have_count(0)
            assert request(selected, replacement) == 401
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-granular-profile-") as directory:
        exercise(Path(directory), os.environ.copy())
    print("PASS: fine-grained PAT screen, stock GraphQL table, scoped Git/API, owner-only rotation and revocation")
