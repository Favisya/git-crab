"""User-specific pin persistence, request validation, parallel panel updates, PostgreSQL restore and Chromium.

With SHELL_ACCOUNT and SHELL_PROJECT, run the same browser interactions against an existing reference instance.
The browser adds and removes the Milestones pin and restores the initial state on success.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright
import smoke


def browser_pins(browser, base, project, account, auth_token=False):
    def new_context():
        if auth_token:
            return browser.new_context(viewport={"width": 1440, "height": 900}, http_credentials=account)
        ctx = browser.new_context(viewport={"width": 1440, "height": 900})
        page = ctx.new_page()
        page.goto(base + "/users/sign_in")
        page.get_by_test_id("username-field").fill(account["username"])
        page.get_by_test_id("password-field").fill(account["password"])
        page.get_by_test_id("sign-in-button").click()
        page.wait_for_url(lambda url: "/users/sign_in" not in url)
        page.close()
        return ctx

    for add in (True, False):
        ctx = new_context()
        page = ctx.new_page()
        page.goto(base + "/" + project)
        sidebar = page.get_by_test_id("super-sidebar")
        pins = sidebar.get_by_test_id("pinned-nav-items")
        milestone = pins.get_by_role("link", name="Milestones", exact=True)
        if add:
            expect(milestone).to_have_count(0)
            sidebar.locator('[data-testid=menu-section-button][data-qa-section-name=Plan]').click()
            row = sidebar.locator('[data-testid=menu-section][data-qa-section-name=Plan]').get_by_test_id("nav-item").filter(
                has=page.get_by_role("link", name="Milestones", exact=True))
            row.hover()
            toggle = row.get_by_role("button", name="Pin Milestones", exact=True)
        else:
            expect(milestone).to_be_visible()
            row = pins.get_by_test_id("nav-item").filter(has=page.get_by_role("link", name="Milestones", exact=True))
            row.hover()
            toggle = row.get_by_role("button", name="Unpin Milestones", exact=True)
        with page.expect_response(lambda r:r.request.method=="PUT" and r.url.endswith("/-/users/pins")) as response:
            if add and auth_token:
                toggle.press("Space")
            else:
                toggle.click()
        assert response.value.status == 200, response.value.status
        assert ("milestones" in response.value.json()) == add
        if add:
            expect(milestone).to_be_visible()
            if auth_token:
                with page.expect_response(lambda r:r.request.method=="PUT" and r.url.endswith("/-/users/pins")) as moved:
                    milestone.press("Alt+ArrowUp")
                assert moved.value.status == 200
                assert moved.value.json()[-2:] == ["milestones", "pipelines"]
        else:
            expect(milestone).to_have_count(0)
            page.reload()
            expect(pins.get_by_role("link", name="Members", exact=True)).to_be_visible()
            expect(milestone).to_have_count(0)
        ctx.close()


def exercise(root, env, browser):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        users = {u:smoke.run(smoke.BINARY, "create-user", u, env=env).stdout.decode().strip() for u in ("pinowner","pinother")}
        owner = smoke.auth("pinowner",users["pinowner"])
        other = smoke.auth("pinother",users["pinother"])
        with smoke.application(root, env) as base:
            def get(panel, actor=owner):
                status, raw = smoke.api(base, "/api/account/navigation/pins?panel="+panel, actor)
                assert status == 200, (status,raw)
                return json.loads(raw)

            def put(payload, actor=owner):
                return smoke.api(base,"/-/users/pins",actor,"PUT",payload)

            defaults = get("project")
            assert defaults == ["project_overview","members","project_issue_list","branches","project_merge_request_list","pipelines"]
            assert smoke.api(base,"/api/account/navigation/pins?panel=project")[0] == 401
            assert put({"panel":"project","menu_item_ids":[]}, None)[0] == 401
            assert smoke.api(base,"/api/v4/projects",owner,"POST",{"name":"pins","initialize_with_readme":True})[0] == 201
            browser_pins(browser, base, "pinowner/pins", {"username":"pinowner","password":users["pinowner"]}, auth_token=True)
            assert get("project") == defaults
            for payload in (
                {"panel":"project","menu_item_ids":["wiki","wiki"]},
                {"panel":"invalid","menu_item_ids":[]},{"panel":"project","menu_item_ids":[{}]},
                {"random_param":"random_value"},
            ):
                assert put(payload)[0] == 400
            assert put({"panel":"project","menu_item_ids":[],"filler":"x"*102400})[0] == 413
            assert get("project")==defaults
            with ThreadPoolExecutor(max_workers=3) as pool:
                results=list(pool.map(put, ({"panel":p,"menu_item_ids":[p,"custom"]} for p in ("project","group","organization"))))
            assert all(code==200 for code,_ in results)
            for panel in ("project","group","organization"):
                assert get(panel)==[panel,"custom"]
            assert get("project",other)==defaults
            assert put({"panel":"project","menu_item_ids":[]})[0]==200 and get("project")==[]
        backup=root/"pins-backup"
        smoke.run(smoke.BINARY,"backup","--repos",root/"repos","--destination",backup,env=env)
        restored=root/"restored"
        restored.mkdir()
        with smoke.cluster(restored,env) as fresh:
            fresh_env=env|{"DATABASE_URL":fresh}
            smoke.run(smoke.BINARY,"restore","--source",backup,"--repos",restored/"repos",env=fresh_env)
            with smoke.application(restored,fresh_env) as base:
                assert get("group")==["group","custom"] and get("project")==[] and get("project",other)==defaults


if __name__=="__main__":
    with sync_playwright() as driver:
        browser=driver.chromium.launch(executable_path=os.environ.get("CHROMIUM"))
        if "SHELL_ACCOUNT" in os.environ:
            cred=json.loads(Path(os.environ["SHELL_ACCOUNT"]).read_text())
            browser_pins(browser,cred["base"].rstrip("/"),os.environ["SHELL_PROJECT"],cred)
        else:
            with tempfile.TemporaryDirectory(prefix="forge-navigation-pins-") as temp:
                exercise(Path(temp),os.environ.copy(),browser)
        browser.close()
    print("PASS navigation pins")
