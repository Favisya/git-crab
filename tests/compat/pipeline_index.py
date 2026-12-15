"""Exercise GitLab's PipelinesApp through its Rust-backed project route."""
import json
import os
from pathlib import Path
import tempfile
import time
from urllib.parse import urlencode

from playwright.sync_api import expect, sync_playwright

from run import server, smoke


def exercise(root, env, base, username, token):
    def request(path, method="GET", payload=None, expected=200, authorization=token):
        status, raw = smoke.api(base, path, "Bearer " + authorization, method, payload)
        assert status == expected, (method, path, status, expected, raw[:250])
        return json.loads(raw) if raw and status < 400 else None

    def api(path, *args, **kwargs):
        return request("/api/v4" + path, *args, **kwargs)

    group = api("/groups", "POST", {"name": "CI team", "path": "ci-team", "visibility": "private"}, 201)
    child = api("/groups", "POST", {
        "name": "Release", "path": "release", "parent_id": group["id"], "visibility": "private",
    }, 201)
    project = api("/projects", "POST", {
        "name": "Pipeline index", "path": "pipeline-index", "namespace_id": child["id"],
        "visibility": "private", "initialize_with_readme": True,
    }, 201)
    project_id = project["id"]
    project_path = "/" + project["path_with_namespace"]
    scope = f"/projects/{project_id}"
    index_path = f"/api/ui{scope}/pipeline-list"
    pipeline_page = base + project_path + "/-/pipelines"
    assert request(index_path + "/configuration") == {"has_ci": False, "can_clear_cache": True}
    assert request(index_path)["pipelines"] == []

    config = "stages: [build, verify]\ncompile:\n  stage: build\n  script: echo compiled\n" \
             "approval:\n  stage: verify\n  when: manual\n  script: echo approved\n"
    branch = project["default_branch"]
    checkout = root / "checkout"
    credentials = smoke.auth(username, token)
    smoke.git(env, "clone", base + project_path + ".git", str(checkout), credentials=credentials)
    (checkout / ".gitlab-ci.yml").write_text(config)
    smoke.git(env, "add", ".gitlab-ci.yml", cwd=checkout)
    smoke.git(env, "-c", "user.name=CI Tester", "-c", "user.email=ci@example.test",
              "commit", "-m", "Define staged pipeline", cwd=checkout)
    sha = smoke.git(env, "rev-parse", "HEAD", cwd=checkout).stdout.decode().strip()
    smoke.git(env, "push", "origin", "HEAD", cwd=checkout, credentials=credentials)
    assert request(index_path + "/configuration") == {"has_ci": True, "can_clear_cache": True}
    end = time.monotonic() + 15
    while request(index_path + "?count_only=true")["count"] != 1:
        assert time.monotonic() < end
        time.sleep(.15)

    for _ in range(16):
        api(scope + "/pipeline", "POST", {"ref": "refs/heads/" + branch}, 201)
    tag = "v1+build/candidate"
    api(scope + "/repository/tags", "POST", {"tag_name": tag, "ref": sha, "message": "Annotated"}, 201)
    api(scope + "/repository/branches", "POST", {"branch": tag, "ref": sha}, 201)
    end = time.monotonic() + 15
    while request(index_path + "?count_only=true")["count"] != 19:
        assert time.monotonic() < end
        time.sleep(.15)
    tagged = api(scope + "/pipeline", "POST", {"ref": "refs/tags/" + tag}, 201)
    branched = api(scope + "/pipeline", "POST", {"ref": "refs/heads/" + tag}, 201)

    def page(**filters):
        return request(index_path + "?" + urlencode(filters))

    first = page(first=15)
    second = page(first=15, after=first["page_info"]["end_cursor"])
    assert [len(data["pipelines"]) for data in (first, second)] == [15, 6], [
        [(row["id"], row["source"], row["branch"], row["tag"]) for row in data["pipelines"]]
        for data in (first, second)
    ]
    assert first["page_info"]["has_next_page"] and not first["page_info"]["has_previous_page"]
    assert second["page_info"]["has_previous_page"] and not second["page_info"]["has_next_page"]
    back = page(last=15, before=second["page_info"]["start_cursor"])
    assert [row["id"] for row in back["pipelines"]] == [row["id"] for row in first["pipelines"]]
    tag_row, push_tag = page(scope="tags", ref=tag)["pipelines"]
    assert tag_row["id"] == tagged["id"] and tag_row["sha"] == sha and tag_row["latest"]
    assert push_tag["source"] == "push" and push_tag["sha"] == sha and push_tag["latest"]
    branch_rows = page(scope="branches", ref=tag)["pipelines"]
    branch_row = next(row for row in branch_rows if row["id"] == branched["id"])
    assert branch_row["id"] == branched["id"] and not branch_row["tag"] and branch_row["latest"]
    assert page(scope="finished")["pipelines"] == []
    assert page(username=username, status="PENDING", source="api", count_only="true")["count"] == 18
    request(index_path + "?first=21", expected=400)
    request(index_path + "?first=15&before=1", expected=400)

    reporter = smoke.run(smoke.BINARY, "create-user", "pipeline-reader", env=env).stdout.decode().strip()
    user_id = api("/user", authorization=reporter)["id"]
    request(index_path, expected=404, authorization=reporter)
    api(scope + "/members", "POST", {"user_id": user_id, "access_level": 20}, 201)
    assert all(not row["can_manage"] for row in request(index_path, authorization=reporter)["pipelines"])

    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
        context = browser.new_context(http_credentials={"username": username, "password": token},
                                      locale="en-US", viewport={"width": 1440, "height": 900})
        view = context.new_page()
        errors = []
        view.on("pageerror", lambda error: errors.append(str(error)))
        view.goto(pipeline_page)
        rows = view.get_by_test_id("pipeline-table-row")
        try:
            expect(rows).to_have_count(15, timeout=12000)
        except AssertionError as error:
            raise AssertionError((view.locator("main").inner_text(timeout=3000), errors)) from error
        expect(rows.first.get_by_test_id("pipeline-url-link")).to_have_attribute(
            "href", project_path + f"/-/pipelines/{branched['id']}",
        )
        expect(rows.first).to_contain_text("Define staged pipeline")
        expect(view.get_by_test_id("run-pipeline-button")).to_be_visible()
        expect(view.locator("#project > .tabs")).to_be_hidden()

        next_page = view.get_by_role("button", name="Next", exact=False)
        next_page.click()
        expect(rows).to_have_count(6)
        expect(view.get_by_role("button", name="Previous", exact=False)).to_be_visible()
        view.go_back()
        expect(rows).to_have_count(15)
        view.get_by_test_id("pipelines-tab-tags").click()
        expect(rows).to_have_count(2)
        expect(rows.first.get_by_test_id("pipeline-url-link")).to_have_attribute(
            "href", project_path + f"/-/pipelines/{tagged['id']}",
        )
        expect(rows.first.get_by_test_id("commit-ref-name")).to_have_attribute(
            "href", project_path + "/-/commits/v1%2Bbuild/candidate?ref_type=tags",
        )

        view.goto(pipeline_page + "?" + urlencode({"scope": "tags", "ref": tag}))
        expect(rows).to_have_count(2)
        stage = rows.first.get_by_test_id("pipeline-mini-graph-dropdown-toggle").first
        stage.press("Enter")
        expect(rows.first.get_by_test_id("pipeline-stage-dropdown-menu-title").first).to_have_text("Stage: build")
        expect(rows.first.get_by_role("link", name="Status: Pending compile", exact=False)).to_be_visible()
        view.keyboard.press("Escape")

        rows.first.get_by_test_id("pipelines-cancel-button").click()
        dialog = view.get_by_role("dialog")
        expect(dialog).to_be_visible()
        with view.expect_response(lambda response: response.url.endswith(f"/pipelines/{tagged['id']}/cancel")
                                  and response.request.method == "POST") as cancelled:
            dialog.get_by_role("button", name="Stop pipeline", exact=True).click()
        assert cancelled.value.ok
        expect(rows.first.get_by_test_id("ci-icon-text")).to_have_text("Canceled")

        reader_context = browser.new_context(http_credentials={"username": "pipeline-reader", "password": reporter}, locale="en-US")
        reader = reader_context.new_page()
        reader.goto(pipeline_page + "?scope=tags")
        expect(reader.get_by_test_id("pipeline-table-row")).to_have_count(2)
        expect(reader.get_by_test_id("run-pipeline-button")).to_have_count(0)
        expect(reader.get_by_test_id("pipelines-cancel-button")).to_have_count(0)
        assert not errors, errors
        reader_context.close()
        context.close()
        browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="pipeline-index-") as directory:
        root, env = Path(directory), os.environ.copy()
        with server(root, env, None) as (base, user, token):
            exercise(root, env, base, user, token)
    print("PASS: original pipeline list, nested groups, keyset navigation, exact Git refs, stage menu, cancel and roles")
