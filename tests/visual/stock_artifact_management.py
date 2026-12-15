"""Verify the original project artifact inventory and scoped selected deletion."""

import argparse
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from stock_job import call, ce_browser, run_job, target
from ci_manual_job_variables import graphql


MARKER = b"stock-project-artifact-inventory"
BULK = """
mutation Bulk($project: ProjectID!, $ids: [CiJobArtifactID!]!) {
  bulkDestroyJobArtifacts(input:{projectId:$project,ids:$ids}) {
    destroyedCount
    destroyedIds
    errors
  }
}
"""


def create_project(base, owner, tag, jobs, root, env, runner):
    project = call(base, owner, "/projects", "POST", {
        "name": tag, "visibility": "private", "default_branch": "main", "initialize_with_readme": True,
    }, 201)
    scope = f"/projects/{project['id']}"
    config = {"workflow": {"rules": [{"if": '$CI_PIPELINE_SOURCE == "api"'}]}}
    config.update({
        name: {"tags": [tag], "script": ["echo artifact > proof.txt", "echo " + MARKER.decode()],
               "artifacts": {"paths": ["proof.txt"], "expire_in": "1 week"}}
        for name in jobs
    })
    call(base, owner, scope + "/repository/commits", "POST", {
        "branch": "main", "commit_message": "Original artifact inventory fixture",
        "actions": [{"action": "create", "file_path": ".gitlab-ci.yml", "content": json.dumps(config)}],
    }, 201)
    pipeline = call(base, owner, scope + "/pipeline", "POST", {"ref": "main"}, 201)
    assert run_job(root, env, base, owner["token"], project["id"], "main", tag, runner,
                   set(jobs), MARKER, "api", settle_timeout=18)
    rows = call(base, owner, scope + f"/pipelines/{pipeline['id']}/jobs")
    return project, {job["name"]: job["id"] for job in rows}


def has_operation(response, name):
    request = response.request
    if request.method != "POST" or urlsplit(response.url).path != "/api/graphql":
        return False
    payload = request.post_data_json
    operations = payload if isinstance(payload, list) else [payload]
    return any(operation and operation.get("operationName") == name for operation in operations)


def exercise(root, env, base, owner, reporter, browser, runner):
    label = "stock-artifact-inventory-" + uuid4().hex[:8]
    project, jobs = create_project(base, owner, label, ("picked", "retained"), root, env, runner)
    foreign = None
    try:
        foreign, other = create_project(base, owner, label + "-other", ("foreign",), root, env, runner)
        scope = f"/projects/{project['id']}"
        reader = call(base, reporter, "/user")["id"]
        call(base, owner, scope + "/members", "POST", {"user_id": reader, "access_level": 20}, 201)
        inventory = base + "/" + project["path_with_namespace"] + "/-/artifacts"
        with ce_browser.browser_context(browser, base, "desktop") as owning, \
             ce_browser.browser_context(browser, base, "desktop") as reporting:
            page, reader_page = owning.new_page(), reporting.new_page()
            ce_browser.sign_in(page, owner, base, proxied=False)
            ce_browser.sign_in(reader_page, reporter, base, proxied=False)
            with page.expect_response(lambda response: has_operation(response, "getJobArtifacts")) as queried:
                assert page.goto(inventory, wait_until="domcontentloaded").ok
            assert queried.value.status == 200
            expect(page.locator('script[src*="/assets/webpack/pages.projects.artifacts."]')).to_have_count(1)
            picked = page.get_by_role("checkbox", name="Select artifacts for picked", exact=True)
            expect(picked).to_be_visible(timeout=20000)
            expect(page.get_by_role("link", name="retained", exact=True)).to_be_visible()

            payload = queried.value.request.post_data_json
            if isinstance(payload, list):
                payload = next(operation for operation in payload if operation["operationName"] == "getJobArtifacts")
            query, query_variables = payload["query"], payload["variables"]

            def artifact_ids(project_path, name):
                result = graphql(base, owner["token"], query, query_variables | {"projectPath": project_path})
                assert not result.get("errors"), result
                job = next(row for row in result["data"]["project"]["jobs"]["nodes"] if row["name"] == name)
                return [item["id"] for item in job["artifacts"]["nodes"]]

            selected = artifact_ids(project["path_with_namespace"], "picked")
            retained = artifact_ids(project["path_with_namespace"], "retained")
            unrelated = artifact_ids(foreign["path_with_namespace"], "foreign")
            variables = {"project": f"gid://gitlab/Project/{project['id']}", "ids": selected}
            denied = graphql(base, reporter["token"], BULK, variables)
            assert denied.get("errors") or denied["data"]["bulkDestroyJobArtifacts"]["errors"]
            rejected = graphql(base, owner["token"], BULK, variables | {"ids": selected + unrelated})
            body = rejected["data"]["bulkDestroyJobArtifacts"]
            assert body["errors"] and not body.get("destroyedCount")
            assert artifact_ids(project["path_with_namespace"], "picked") == selected
            assert artifact_ids(foreign["path_with_namespace"], "foreign") == unrelated

            assert reader_page.goto(inventory, wait_until="domcontentloaded").ok
            expect(reader_page.get_by_role("link", name="picked", exact=True)).to_be_visible()
            expect(reader_page.get_by_role("checkbox", name="Select artifacts for picked")).to_have_count(0)
            expect(reader_page.get_by_role("button", name="Delete", exact=True)).to_have_count(0)

            picked.press("Space")
            expect(picked).to_be_checked()
            page.get_by_role("button", name="Delete selected", exact=True).click()
            dialog = page.get_by_role("dialog")
            expect(dialog).to_be_visible()
            with page.expect_response(lambda response: has_operation(response, "bulkDestroyJobArtifacts")) as deleted:
                dialog.get_by_role("button", name=re.compile(r"^Delete \d+ artifacts?$")).click()
            assert deleted.value.status == 200
            result = deleted.value.json()
            if isinstance(result, list):
                result = result[0]
            removed = result["data"]["bulkDestroyJobArtifacts"]
            assert not removed["errors"] and set(removed["destroyedIds"]) == set(selected)
            expect(page.get_by_role("link", name="picked", exact=True)).to_have_count(0)
            expect(page.get_by_role("link", name="retained", exact=True)).to_be_visible()
            stale = graphql(base, owner["token"], BULK, variables | {"ids": retained + selected})
            assert stale["data"]["bulkDestroyJobArtifacts"]["errors"]
            assert artifact_ids(project["path_with_namespace"], "retained") == retained
            assert artifact_ids(foreign["path_with_namespace"], "foreign") == unrelated
            call(base, owner, scope + f"/jobs/{jobs['picked']}/artifacts", expected=404)
            foreign_path = "/" + foreign["path_with_namespace"] + f"/-/jobs/{other['foreign']}/artifacts/download"
            assert page.request.get(base + foreign_path).ok
    finally:
        if foreign is not None:
            call(base, owner, f"/projects/{foreign['id']}", "DELETE", expected=202)
        call(base, owner, f"/projects/{project['id']}", "DELETE", expected=202)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ce", type=Path, help="Private JSON with owner and reporter credentials for pinned CE")
    parser.add_argument("--runner", type=Path, required=True)
    args = parser.parse_args()
    if not args.ce and not os.getenv("FORGE_STOCK_ASSETS_DIR"):
        parser.error("set FORGE_STOCK_ASSETS_DIR to the verified original management page asset package")
    with tempfile.TemporaryDirectory(prefix="artifact-management-browser-") as tmp, sync_playwright() as driver:
        root, env = Path(tmp), dict(os.environ)
        with target(root, env, args.ce) as (base, owner, reporter), \
             driver.chromium.launch(executable_path=os.environ.get("CHROMIUM")) as browser:
            exercise(root, env, base, owner, reporter, browser, args.runner)
    print("Original project artifact inventory and authorized atomic selected deletion passed")
