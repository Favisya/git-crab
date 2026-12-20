"""Use the upstream CE preferences form, language listbox and text editor controls."""

import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in

PREFERENCES = "/-/profile/preferences"


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        token = smoke.run(smoke.BINARY, "create-user", "alice", env=env).stdout.decode().strip()
        secret = password(env, "alice")

        with smoke.application(root, env) as base, sync_playwright() as driver:
            status, _ = smoke.api(base, "/api/v4/projects", smoke.auth("alice", token), "POST",
                                  {"name": "example", "initialize_with_readme": True})
            assert status == 201
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            page = browser.new_page()
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            sign_in(page, base, "alice", secret)
            page.get_by_test_id("user-menu-toggle").click()
            page.get_by_test_id("preferences-item").click()
            expect(page).to_have_url(base + PREFERENCES)
            expect(page.locator("body")).to_have_attribute("data-page", "profiles:preferences:show")
            expect(page.locator("html")).to_have_attribute("lang", "en")
            form = page.locator("#profile-preferences-form")
            enabled = form.get_by_label("Enable default text editor")
            plain = form.locator("#user_text_editor_plain_text_editor")
            enabled.press("Space")
            expect(plain).to_be_disabled()
            enabled.press("Space")
            # The CE profile bundle immediately submits changes to radio fields.
            with page.expect_response(base + PREFERENCES) as editor_save:
                form.locator("label[for=user_text_editor_plain_text_editor]").click()
            assert editor_save.value.ok
            expect(plain).to_be_checked()
            form.get_by_role("combobox", name="Language English").click()
            page.get_by_role("option", name="Russian", exact=False).click()
            with page.expect_response(base + PREFERENCES) as language_save:
                form.get_by_role("button", name="Save changes").click()
            assert language_save.value.ok
            expect(page.get_by_text("Preferences saved.").last).to_be_visible()
            assert page.request.get(base + "/api/v4/user").json()["preferred_language"] == "ru"
            page.reload()
            expect(page.locator("html")).to_have_attribute("lang", "ru")
            expect(plain).to_be_checked()
            expect(form.locator('input[name="user[preferred_language]"]')).to_have_value("ru")

            assert page.request.put(base + PREFERENCES, form={"user[preferred_language]": "en"},
                                    headers={"Origin": "https://different.example"}).status == 403
            assert page.request.put(base + PREFERENCES, form={"user[preferred_language]": "unknown"},
                                    headers={"Origin": base}).status == 422
            with browser.new_context() as fresh:
                tab = fresh.new_page()
                sign_in(tab, base, "alice", secret)
                tab.goto(base + "/alice/example/-/releases/new")
                expect(tab.locator("html")).to_have_attribute("lang", "ru")
                assert tab.evaluate("window.gon.text_editor") == "plain_text_editor"
            assert not errors, errors
            browser.close()
    print("PASS: CE preferences, language persistence, text editor selection and same-origin validation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-preferences-") as directory:
        exercise(Path(directory), os.environ.copy())
