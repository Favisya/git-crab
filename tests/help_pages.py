"""Check public help navigation, public CE deep links and the actual application limits."""
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


def check(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn, "FORGE_MAX_GIT_REQUEST_BYTES": "7654321"}
        smoke.run(smoke.BINARY, "create-user", "reader", env=env)
        with smoke.application(root, env) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(viewport={"width": 1440, "height": 900})
            page.emulate_media(color_scheme="dark")
            assert page.goto(base + "/-/this-route-is-absent/missing").status == 404
            expect(page.locator("html.gl-system.gl-dark")).to_have_count(1)
            expect(page.locator(".error-container h1")).to_have_text("404: Page not found")
            expect(page.get_by_role("link", name="Sign In / Register")).to_be_visible()
            assert page.locator('img[alt="404"]').evaluate("image => image.naturalWidth > 0")
            api = page.request.get(base + "/api/v4/this-route-is-absent", headers={"Accept": "text/html"})
            assert api.status == 404 and b"error-container" not in api.body()
            page.goto(base + "/users/sign_in")
            expect(page.locator("html.gl-system.gl-dark")).to_have_count(1)
            page.emulate_media(color_scheme="light")
            expect(page.locator("html.gl-dark")).to_have_count(0)
            expect(page.get_by_role("link", name="Explore", exact=True)).to_have_attribute("href", "/explore")
            page.get_by_role("link", name="Help", exact=True).click()
            expect(page.locator("body")).to_have_attribute("data-page", "help:index")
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
            shortcuts = page.get_by_role("dialog", name="Keyboard shortcuts")
            expect(shortcuts).to_be_visible()
            shortcuts.get_by_role("button", name="Close", exact=True).click()
            expect(shortcuts).to_be_hidden()
            main.get_by_role("button", name="Use the search bar on the top of this page").click()
            expect(page.get_by_test_id("global-search-input")).to_be_focused()
            page.keyboard.press("Escape")
            main.get_by_role("link", name="Check the current instance configuration.").click()
            expect(main.get_by_role("heading", name="Instance Configuration")).to_be_visible()
            expect(main.get_by_role("cell", name="7654321")).to_be_visible()
            page.set_viewport_size({"width": 390, "height": 844})
            page.goto(base + "/help")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            sign_in(page, base, "reader", password(env, "reader"))
            assert page.goto(base + "/-/this-route-is-absent").status == 404
            expect(page.locator(".error-container h1")).to_have_text("404: Page not found")
            page.goto(base + "/help/")
            expect(main.locator("h1.gl-heading-1")).to_contain_text("GitCrab")
            assert page.goto(base + "/admin").status == 404
            expect(page.locator(".error-container h1")).to_have_text("404: Page not found")
            page.get_by_role("link", name="Sign out and sign in with a different account").click()
            expect(page.get_by_test_id("username-field")).to_be_visible()
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp), os.environ.copy())
    print("PASS: CE help, shortcuts, configuration, mobile layout, guest and member 404s and API isolation")
