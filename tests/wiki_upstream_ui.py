"""Exercise GitLab CE's wiki action menu against Forge and the real wiki Git repository."""

import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright
import smoke
from work_item_session import password, sign_in


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        owner_token = smoke.run(smoke.BINARY, "create-user", "editor", env=env).stdout.decode().strip()
        owner_auth = smoke.auth("editor", owner_token)
        secret = password(env, "editor")
        with smoke.application(root, env) as base, sync_playwright() as playwright:
            status, content = smoke.api(
                base, "/api/v4/projects", owner_auth, "POST",
                {"name": "wiki-stock", "visibility": "public"},
            )
            assert status == 201, (status, content)
            project = json.loads(content)
            api = f"/api/v4/projects/{project['id']}/wikis"
            status, content = smoke.api(
                base, api, owner_auth, "POST", {"title": "Home", "content": "A real wiki home."},
            )
            assert status == 201, (status, content)
            browser = playwright.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page()
            failures = []
            page.on("pageerror", lambda error: failures.append(str(error)))
            wiki = project["web_url"] + "/-/wikis"
            page.goto(wiki)
            menu = page.get_by_test_id("wiki-more-dropdown")
            menu.get_by_test_id("base-dropdown-toggle").click()
            expect(page.get_by_test_id("page-delete-button")).to_have_count(0)
            expect(page.get_by_test_id("page-new-button")).to_have_count(0)
            page.get_by_test_id("page-clone-button").click()
            clone = page.get_by_role("dialog")
            expect(clone.get_by_test_id("wiki-clone-modal-title")).to_be_visible()
            clone_url = project["http_url_to_repo"].removesuffix(".git") + ".wiki.git"
            assert f"git clone {clone_url}" in clone.locator("input").evaluate_all(
                "(inputs) => inputs.map(input => input.value)"
            )
            expect(clone.get_by_test_id("wiki-copy-http-url-button")).to_be_visible()
            smoke.git(env, "clone", clone_url, root / "wiki-clone", credentials=owner_auth)
            assert "A real wiki home." in next((root / "wiki-clone").glob("*.md")).read_text()

            sign_in(page, base, "editor", secret)
            page.goto(wiki)
            page.get_by_test_id("wiki-more-dropdown").get_by_test_id("base-dropdown-toggle").click()
            page.get_by_test_id("page-new-button").click()
            expect(page.get_by_test_id("wiki-title-textbox")).to_be_focused()
            page.goto(wiki)
            page.get_by_test_id("wiki-more-dropdown").get_by_test_id("base-dropdown-toggle").click()
            page.get_by_test_id("page-delete-button").click()
            confirmation = page.get_by_role("dialog", name='Delete page "Home"?')
            expect(confirmation).to_be_visible()
            confirmation.get_by_test_id("confirm-deletion-button").click()
            expect(page.get_by_test_id("wiki-empty-state")).to_be_visible()
            assert smoke.api(base, api, owner_auth)[1] == b"[]"
            assert not failures, failures
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-wiki-ui-") as scratch:
        exercise(Path(scratch), os.environ.copy())
    print("PASS: upstream wiki actions, real Git clone, authorization and deletion")
