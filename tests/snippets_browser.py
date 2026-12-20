"""Use the GitLab CE editor on personal and project snippets."""
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def exercise(root, env):
    with smoke.cluster(root, env) as db:
        env = env | {"DATABASE_URL": db}
        token = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
        password = work_item_session.password(env, "owner")
        with smoke.application(root, env) as base, sync_playwright() as driver:
            status, body = smoke.api(base, "/api/v4/projects", "Bearer " + token, "POST",
                                     {"name": "demo", "initialize_with_readme": True})
            assert status == 201, status
            project = json.loads(body)
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page()
            guest = browser.new_page()
            work_item_session.sign_in(page, base, "owner", password)
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            main = page.locator("main")
            for personal in (True, False):
                listing = base + "/dashboard/snippets" if personal else project["web_url"] + "/-/snippets"
                name = "Public sample" if personal else "Private sample"
                page.goto(listing)
                main.get_by_role("link", name="New snippet").click()
                title = main.get_by_role("textbox", name="Title", exact=True)
                main.get_by_placeholder("File name (e.g. test.rb)").fill("example.txt")
                main.locator(".monaco-editor .view-lines").first.click()
                page.keyboard.insert_text("example")
                expect(main.locator(".monaco-editor .view-lines").first).to_contain_text("example")
                # CE debounces changes to its source editor for 250 ms.
                title.press_sequentially(name, delay=35)
                if personal:
                    main.get_by_role("radio", name="Public").check(force=True)
                main.get_by_role("button", name="Create snippet").click()
                expect(main.get_by_role("heading", name=name)).to_be_visible(timeout=15000)
                raw = main.get_by_role("link", name="Open raw").get_attribute("href")
                assert page.request.get(base + raw).text() == "example"
                if personal:
                    guest.goto(base + "/explore/snippets")
                    guest.get_by_role("link", name=name).click()
                    expect(guest.get_by_role("heading", name=name)).to_be_visible()
                    expect(guest.get_by_role("link", name="Edit", exact=True)).to_have_count(0)
                else:
                    assert not guest.request.get(base + raw, max_redirects=0).ok
                main.get_by_role("link", name="Edit", exact=True).click()
                expect(title).to_have_value(name)
                title.fill(name + " edited")
                main.get_by_role("button", name="Save changes").click()
                expect(main.get_by_role("heading", name=name + " edited")).to_be_visible()
                page.goto(listing)
                main.get_by_role("tab", name="Public" if personal else "Private").click()
                main.get_by_role("link", name=name + " edited").click()
                main.get_by_test_id("snippets-more-actions-dropdown").get_by_role("button").first.click()
                page.get_by_text("Delete", exact=True).first.click()
                page.get_by_test_id("delete-snippet-button").click()
                expect(main.get_by_test_id("snippets-empty-state")).to_be_visible()
                assert not page.request.get(base + raw, max_redirects=0).ok
            assert not errors, errors
            browser.close()
    print("PASS: CE personal and project snippets, visibility, editing, raw content and deletion")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-snippets-") as directory:
        exercise(Path(directory), os.environ.copy())
