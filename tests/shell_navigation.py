"""Exercise project/global navigation on a signed-in server, including narrow screens.

SHELL_ACCOUNT is a JSON file with base, username and password for a test account.
SHELL_PROJECT is the namespace/project path of a project that account can read.
The same test runs on unmodified GitLab CE and on this server.
"""
from pathlib import Path
import json
import os
import re

from playwright.sync_api import expect, sync_playwright


def exercise(browser, account, project):
    base = account["base"].rstrip("/")
    context = browser.new_context(viewport={"width": 1440, "height": 900}, locale="en-US")
    page = context.new_page()
    page.goto(base + "/users/sign_in")
    page.get_by_test_id("username-field").fill(account["username"])
    page.get_by_test_id("password-field").fill(account["password"])
    page.get_by_test_id("sign-in-button").click()
    page.wait_for_url(lambda url: "/users/sign_in" not in url)
    page.goto(base + "/" + project.strip("/"))
    sidebar = page.get_by_test_id("super-sidebar")
    expect(sidebar).to_be_visible()
    expect(sidebar.get_by_role("link", name=project.split("/")[-1])).to_be_visible()
    topbar = page.locator("header").first
    assert topbar.bounding_box()["height"] == 48
    assert sidebar.bounding_box()["width"] == 240
    bread = page.get_by_test_id("breadcrumb-links")
    expect(bread).to_contain_text(project.split("/")[-1])
    assert abs(bread.bounding_box()["x"] - 253) <= 1
    assert abs(bread.bounding_box()["y"] - 57) <= 1

    plan = sidebar.locator('[data-testid="menu-section-button"][data-qa-section-name="Plan"]')
    plan.click()
    section = sidebar.locator('[data-testid="menu-section"][data-qa-section-name="Plan"]')
    expect(section.get_by_role("link", name="Wiki", exact=True)).to_have_attribute("href", "/" + project + "/-/wikis")
    section.get_by_role("link", name="Wiki", exact=True).click()
    page.wait_for_url(lambda url: "/-/wikis" in url)
    create = page.get_by_test_id("new-menu-toggle")
    create.click()
    new_work_item = page.get_by_role("button", name="New work item", exact=True).or_(
        page.get_by_role("link", name="New work item", exact=True)
    )
    expect(new_work_item).to_be_visible()
    page.keyboard.press("Escape")
    page.get_by_test_id("super-topbar-search-button").click()
    search = page.get_by_test_id("global-search-input")
    expect(search).to_be_focused()
    expect(page.locator('[data-testid="places-item-link"][data-qa-places-item="Your work"]')).to_be_visible()
    page.keyboard.press("Escape")
    expect(search).to_be_hidden()
    page.get_by_test_id("super-sidebar-collapse-button").click()
    expect(sidebar).to_have_class(re.compile("super-sidebar-is-icon-only"))
    page.get_by_test_id("super-sidebar-collapse-button").click()

    page.set_viewport_size({"width": 390, "height": 844})
    expect(sidebar).to_have_attribute("inert", "")
    toggle = topbar.locator('[aria-controls="super-sidebar"], [data-testid="super-sidebar-toggle-button"]').first
    toggle.click()
    expect(sidebar.get_by_role("link", name=project.split("/")[-1])).to_be_in_viewport()
    page.keyboard.press("Escape")
    expect(sidebar).to_have_attribute("inert", "")
    context.close()


if __name__ == "__main__":
    credentials = json.loads(Path(os.environ["SHELL_ACCOUNT"]).read_text())
    with sync_playwright() as runner:
        browser = runner.chromium.launch(executable_path=os.environ.get("CHROMIUM"))
        exercise(browser, credentials, os.environ["SHELL_PROJECT"])
        browser.close()
    print("PASS desktop and mobile project navigation, breadcrumbs, search, create and sidebar controls")
