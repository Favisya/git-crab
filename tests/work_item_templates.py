"""Project-local templates, CE issue date widgets, and the template REST contract."""
import argparse
import json
import os
import secrets
import tempfile
import time
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def contract(base, token):
    auth = "Bearer " + token
    def api(path, method="GET", data=None, status=200, credential=auth):
        code, raw = smoke.api(base, "/api/v4" + path, credential, method, data)
        assert code == status, (method, path, code, status)
        return json.loads(raw) if raw else None

    project = api("/projects", "POST", {
        "name": "issue-templates-" + secrets.token_hex(5), "visibility": "private",
        "initialize_with_readme": True, "default_branch": "main",
    }, 201)
    scope = "/projects/" + str(project["id"])
    assert api(scope + "/templates/issues") == []
    actions = []
    for path, body in [
        (".gitlab/issue_templates/Fix.md", "# Reproduction\nDescribe the problem."),
        (".gitlab/issue_templates/Default.md", "Default instructions"),
        (".gitlab/issue_templates/nested/private.md", "Not in the list"),
        (".gitlab/issue_templates/other.txt", "Not a Markdown template"),
        (".gitlab/merge_request_templates/Review.md", "Review checklist"),
    ]:
        actions.append({"action":"create","file_path":path,"content":body})
    api(scope+"/repository/commits","POST",{"branch":"main","commit_message":"Project description templates","actions":actions},201)
    # Omnibus expires its cached template names from post-receive work.
    deadline = time.monotonic() + 45
    listed = api(scope+"/templates/issues")
    while not listed and time.monotonic() < deadline:
        time.sleep(0.5)
        listed = api(scope+"/templates/issues")
    assert listed == [{"key":"Default","name":"Default"},{"key":"Fix","name":"Fix"}], listed
    assert api(scope+"/templates/issues?per_page=1&page=2") == listed[1:]
    template = api(scope+"/templates/issues/Fix")
    assert template == {"name":"Fix","content":"# Reproduction\nDescribe the problem."}, template
    assert api(scope+"/templates/merge_requests/Review") == {"name":"Review","content":"Review checklist"}
    api(scope+"/templates/issues/Missing",status=404)
    api(scope+"/templates/issues/Fix",status=404,credential=None)
    return project, template


def browser_check(base, project, env):
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
        page = browser.new_page(locale="en-US")
        work_item_session.sign_in(page,base,"alice",work_item_session.password(env,"alice"))
        scope = base + "/" + project["path_with_namespace"] + "/-/work_items"
        page.goto(scope + "/new")
        form = page.locator("main")
        expect(page.locator("body")).to_have_attribute("data-page","projects:work_items:new")
        expect(form.get_by_test_id("markdown-editor-form-field")).to_have_value("Default instructions")
        form.get_by_test_id("work-item-title-input").fill("Custom template")
        form.get_by_test_id("template-dropdown").click()
        page.once("dialog", lambda dialog:dialog.accept())
        form.get_by_test_id("template-item").filter(has_text="Fix").click()
        expect(form.get_by_test_id("markdown-editor-form-field")).to_have_value("# Reproduction\nDescribe the problem.")
        dates = page.get_by_test_id("work-item-due-dates")
        dates.get_by_test_id("edit-button").click()
        for field, value in [("start", "2031-02-01"), ("due", "2031-02-03")]:
            picker = dates.locator(f"#{field}-date-input")
            picker.fill(value)
            picker.press("Tab")
        dates.get_by_role("button", name="Apply").click()
        form.get_by_test_id("create-button").click()
        page.wait_for_url(scope + "/1")
        expect(page.locator("main h1").filter(has_text="Reproduction")).to_have_text("Reproduction")
        expect(page.locator("main")).to_contain_text("Describe the problem.")
        expect(dates).to_contain_text("Start: Feb 1, 2031")
        expect(dates).to_contain_text("Due: Feb 3, 2031")
        dates.get_by_test_id("edit-button").click()
        start = dates.locator("#start-date-input")
        start.fill("2031-02-02")
        start.press("Tab")
        with page.expect_response(lambda response: response.url.endswith("/api/graphql")
                                  and "startAndDueDateWidget" in (response.request.post_data or "")):
            dates.get_by_role("button", name="Apply").click()
        page.reload()
        expect(dates).to_contain_text("Start: Feb 2, 2031")
        expect(dates).to_contain_text("Due: Feb 3, 2031")
        browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Disposable authenticated GitLab instance (creates a private test project)")
    args = parser.parse_args()
    if args.base:
        contract(args.base, os.environ["GITLAB_QA_ACCESS_TOKEN"])
    else:
        with tempfile.TemporaryDirectory(prefix="work-item-templates-") as tmp:
            root = Path(tmp)
            env = os.environ.copy()
            with smoke.cluster(root, env) as db:
                env["DATABASE_URL"] = db
                token = smoke.run(smoke.BINARY,"create-user","alice",env=env).stdout.decode().strip()
                with smoke.application(root,env) as base:
                    project, _ = contract(base,token)
                    browser_check(base,project,env)
    print("PASS: real repository templates, list pagination, separate issue and merge request sets, metadata, missing names and private ACL")


if __name__ == "__main__":
    main()
