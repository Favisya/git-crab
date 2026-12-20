"""Exercise GitLab CE wiki browsing, editing and cloning against a real Git wiki."""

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
            page = browser.new_page(viewport={"width": 1660, "height": 1050})
            expect.set_options(timeout=30000)
            failures = []
            page.on("pageerror", lambda error: failures.append(str(error)))
            wiki = project["web_url"] + "/-/wikis"
            page.goto(wiki)
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("A real wiki home.")
            expect(page.get_by_test_id("wiki-edit-button")).to_have_count(0)
            page.get_by_test_id("view-all-pages-button").click()
            expect(page.locator(".wiki-page-details").get_by_test_id("wiki-page-link")).to_have_text("Home")
            page.locator(".wiki-page-details").get_by_test_id("wiki-page-link").click()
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
            title = page.get_by_test_id("wiki-title-textbox")
            expect(title).to_be_visible()
            expect(title).to_have_value("")
            title.fill("Quick start")
            editor = page.locator("textarea#wiki_content")
            editor.fill("Getting started")
            page.get_by_test_id("wiki-submit-button").click()
            page.get_by_test_id("wiki-message-textbox").fill("Publish getting started")
            page.get_by_test_id("wiki-confirm-message").click()
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("Getting started")
            status, content = smoke.api(base, api + "/Quick-start", owner_auth)
            assert status == 200 and "Getting started" in json.loads(content)["content"]
            page.goto(wiki + "/Quick-start/edit")
            expect(title).to_have_value("Quick start")
            editor.fill("Updated instructions")
            page.get_by_test_id("wiki-submit-button").click()
            page.get_by_test_id("wiki-confirm-message").click()
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("Updated instructions")
            assert "Updated instructions" in json.loads(smoke.api(base, api + "/Quick-start", owner_auth)[1])["content"]
            assert smoke.api(base, api + "/Quick-start", owner_auth, "DELETE")[0] == 204
            page.goto(wiki)
            page.get_by_test_id("wiki-more-dropdown").get_by_test_id("base-dropdown-toggle").click()
            page.get_by_test_id("page-delete-button").click()
            confirmation = page.get_by_role("dialog", name='Delete page "Home"?')
            expect(confirmation).to_be_visible()
            confirmation.get_by_test_id("confirm-deletion-button").click()
            expect(page.get_by_test_id("wiki-empty-state")).to_be_visible()
            assert smoke.api(base, api, owner_auth)[1] == b"[]"
            confluence = f"/api/v4/projects/{project['id']}/integrations/confluence"
            cloud = "https://docs.atlassian.net/wiki/spaces/project?view=all&start=0"
            assert smoke.api(base, confluence, owner_auth, "PUT", {"confluence_url": cloud})[0] == 200
            guest = browser.new_page()
            guest.on("pageerror", lambda error: failures.append(str(error)))
            guest.goto(wiki + "/-/confluence")
            expect(guest.locator("body")).to_have_attribute("data-page", "projects:confluences:show")
            empty = guest.get_by_test_id("wiki-empty-state")
            expect(empty.get_by_role("heading")).to_have_text("Confluence is enabled")
            expect(empty.get_by_test_id("empty-state-description")).to_contain_text("Confluence Workspace integration")
            expect(empty.get_by_role("link", name="Go to Confluence")).to_have_attribute("href", cloud)
            assert empty.locator("img").evaluate("(image) => image.naturalWidth > 0")
            assert smoke.api(base, confluence, owner_auth, "DELETE")[0] == 204
            assert guest.goto(wiki + "/-/confluence").status == 404
            assert not failures, failures
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-wiki-ui-") as scratch:
        exercise(Path(scratch), os.environ.copy())
    print("PASS: upstream CE wiki browse, create, edit, real Git clone, authorization, deletion and Confluence")
