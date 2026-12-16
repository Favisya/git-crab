"""Check public help navigation, public CE deep links and the actual application limits."""
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke


def check(root, env):
    with smoke.cluster(root, env) as dsn:
        with smoke.application(root, env | {"DATABASE_URL": dsn, "FORGE_MAX_GIT_REQUEST_BYTES": "7654321"}) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(viewport={"width": 1440, "height": 900})
            page.goto(base + "/users/sign_in")
            expect(page.get_by_role("link", name="Explore", exact=True)).to_have_attribute("href", "/explore")
            page.get_by_role("link", name="Help", exact=True).click()
            main = page.get_by_role("main")
            expect(main.get_by_role("heading", name="GitCrab", exact=True)).to_be_visible()
            expect(main.get_by_role("heading", name="GitLab Docs")).to_be_visible()
            link = main.get_by_role("link", name="Use GitLab", exact=True)
            response = page.request.get(base + link.get_attribute("href"), max_redirects=0)
            assert (response.status, response.headers["location"]) == (302, "https://docs.gitlab.com/19.6/user/")
            response = page.request.get(base + "/help/docs", max_redirects=0)
            assert (response.status, response.headers["location"]) == (302, "https://docs.gitlab.com")
            assert page.request.get(base + "/help/bad.json", max_redirects=0).status == 404
            main.get_by_role("button", name="Use shortcuts").click()
            expect(page.get_by_role("dialog", name="Keyboard shortcuts")).to_be_visible()
            page.keyboard.press("Escape")
            expect(page.get_by_role("dialog", name="Keyboard shortcuts")).to_be_hidden()
            main.get_by_role("button", name="Use the search bar on the top of this page").click()
            expect(page.get_by_test_id("global-search-input")).to_be_focused()
            page.keyboard.press("Escape")
            main.get_by_role("link", name="Check the current instance configuration.").click()
            expect(main.get_by_role("heading", name="Instance Configuration")).to_be_visible()
            expect(main.get_by_role("cell", name="7654321")).to_be_visible()
            page.set_viewport_size({"width": 390, "height": 844})
            page.goto(base + "/help")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp), os.environ.copy())
    print("PASS: login help, actual release links, keyboard navigation, instance limits and mobile width")
