"""Exercise the CE branch chooser and shared create/edit form with real Git refs."""
import json
import os
import re
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def exercise(root, env):
    with smoke.cluster(root, env) as db:
        env = env | {"DATABASE_URL": db}
        token = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
        with smoke.application(root, env) as base, sync_playwright() as driver:
            def create(collection, **fields):
                code, raw = smoke.api(base, "/api/v4/" + collection, "Bearer " + token, "POST", fields)
                assert code == 201, (collection, code)
                return json.loads(raw)

            project = create("projects", name="forms", initialize_with_readme=True)
            scope = f"projects/{project['id']}"
            create(scope + "/repository/files/change", branch="feature/docs", start_branch="main",
                   content="Documentation", commit_message="Document setup")
            create(scope + "/milestones", title="Launch")
            create(scope + "/labels", name="UX", color="#AABBDD")

            def details():
                code, raw = smoke.api(base, "/api/v4/" + scope + "/merge_requests/1", "Bearer " + token)
                assert code == 200
                return json.loads(raw)

            path = "/owner/forms/-/merge_requests"
            assert smoke.api(base, path + "/new")[0] in (401, 404)
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(locale="en-US")
            page.set_default_timeout(45000)
            expect.set_options(timeout=30000)
            work_item_session.sign_in(page, base, "owner", work_item_session.password(env, "owner"))
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(base + path + "/new")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:merge_requests:creations:new")
            page.get_by_test_id("base-dropdown-toggle").filter(has_text="Select source branch").click()
            page.get_by_text("feature/docs", exact=True).click()
            page.get_by_test_id("compare-branches-button").click()
            title = page.get_by_test_id("issuable-form-title-field")
            expect(title).to_have_value("Document setup")
            title.fill("Review documentation")
            editor = page.locator("form.merge-request-form")
            editor.locator('textarea:visible,[contenteditable="true"]:visible').first.fill("Setup notes")
            page.get_by_test_id("assign-to-me-link").click()
            page.locator(".issue-milestone button").first.click()
            page.get_by_text("Launch", exact=True).click()
            page.get_by_test_id("issuable-label-dropdown").click()
            page.get_by_text("UX", exact=True).click()
            title.click()
            page.get_by_test_id("issuable-create-button").click()
            page.wait_for_url(base + path + "/1")
            created = details()
            assert created["source_branch"] == "feature/docs" and created["target_branch"] == "main"
            assert created["title"] == "Review documentation"
            assert created["description"].strip() == "Setup notes"
            assert created["assignee"]["username"] == "owner"
            assert created["milestone"]["title"] == "Launch"
            assert created["labels"] == ["UX"]

            page.goto(base + path + "/1/edit")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:merge_requests:edit")
            expect(title).to_have_value(created["title"])
            title.fill("Updated documentation")
            page.get_by_role("button", name="Save changes", exact=True).click()
            page.wait_for_url(base + path + "/1")
            updated = details()
            assert updated["title"] == "Updated documentation"
            for key in ["description", "assignee", "labels", "milestone", "source_branch", "target_branch"]:
                assert created[key] == updated[key], key
            page.set_viewport_size({"width": 390, "height": 844})
            summary = page.locator(".merge-request-sticky-header .detail-page-description")
            expect(summary.get_by_test_id("author-link")).to_have_attribute("href", "/owner")
            expect(summary).to_contain_text("requested to merge")
            expect(summary.locator("time.js-timeago[datetime]")).to_be_visible()
            copy = summary.get_by_role("button", name="Copy branch name")
            expect(copy).to_have_attribute("data-clipboard-text", "feature/docs")
            expect(copy).to_be_visible()
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            page.locator(".detail-page-header .js-sidebar-toggle").click()
            expect(page.get_by_test_id("issuable-sidebar")).not_to_have_class(re.compile("right-sidebar-collapsed"))
            expect(page.get_by_test_id("sidebar-milestones")).to_contain_text("Launch")
            assert smoke.api(base, path + "/1")[0] in (401, 404)
            code, _ = smoke.api(base, "/api/v4/" + scope, "Bearer " + token, "PUT",
                                {"visibility": "public", "merge_requests_access_level": "enabled"})
            assert code == 200
            guest = browser.new_page(locale="en-US")
            assert guest.goto(base + path + "/1").status == 200
            expect(guest.locator("body")).to_have_attribute("data-page", "projects:merge_requests:show")
            expect(guest.get_by_test_id("title-content")).to_have_text(updated["title"])
            expect(guest.get_by_test_id("description-content")).to_contain_text("Setup notes")
            expect(guest.get_by_test_id("edit-title-button")).to_have_count(0)
            expect(guest.get_by_test_id("comment-field")).to_have_count(0)
            assert smoke.api(base, path + "/1/edit")[0] in (401, 404)
            assert not errors, errors
            browser.close()
    print("PASS: CE branch comparison, merge request creation and editing with metadata")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-merge-request-forms-") as directory:
        exercise(Path(directory), os.environ.copy())
