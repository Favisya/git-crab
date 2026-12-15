"""Project-local description templates, including a real browser creation and the CE REST contract."""
import argparse
import json
import os
import secrets
import tempfile
import time
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

import smoke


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


def browser_check(base, project, token, env):
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
        page = browser.new_page(http_credentials={"username":"alice","password":token},locale="en-US")
        scope = base + "/" + project["path_with_namespace"] + "/-/work_items"
        page.goto(scope + "/new")
        form = page.locator("#issue-create")
        expect(form.locator("[name=description]")).to_have_value("Default instructions")
        form.get_by_test_id("work-item-title-input").fill("Custom template")
        form.get_by_test_id("template-dropdown").click()
        page.once("dialog", lambda dialog:dialog.accept())
        form.get_by_test_id("template-item").filter(has_text="Fix").click()
        form.get_by_test_id("create-button").click()
        page.wait_for_url(scope + "/1")
        expect(page.locator("#issue-description h1")).to_have_text("Reproduction")
        expect(page.locator("#issue-description")).to_contain_text("Describe the problem.")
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
                    browser_check(base,project,token,env)
    print("PASS: real repository templates, list pagination, separate issue and merge request sets, metadata, missing names and private ACL")


if __name__ == "__main__":
    main()
