"""Publish a site from the CE Pages wizard, then manage it from the deployments app."""

import io
import json
import os
from pathlib import Path
import tempfile
import time
import zipfile

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


def publish(driver, base, call, project_id):
    """Claim the Pages job and upload a static site over the runner protocol."""
    runner = call("/api/v4/user/runners", {
        "runner_type": "project_type", "project_id": project_id, "run_untagged": True,
    })
    for _ in range(60):
        status, raw = smoke.api(base, "/api/v4/jobs/request", None, "POST", {
            "token": runner["token"], "system_id": "s_pages_fixture",
            "info": {"name": "gitlab-runner", "version": "19.6.0", "platform": "linux", "architecture": "amd64"},
        })
        if status == 201:
            break
        assert status == 204, status
        time.sleep(0.25)
    else:
        raise AssertionError("The pipeline did not offer the Pages job")
    job = json.loads(raw)
    assert job["artifacts"][0]["paths"] == ["public"]
    assert job["steps"][0]["script"] == ["mkdir -p public", "echo Pages > public/index.html"]
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w") as site:
        site.writestr("public/index.html", "Pages fixture")
    client = driver.request.new_context(base_url=base)
    path = f"/api/v4/jobs/{job['id']}"
    response = client.post(path + "/artifacts?artifact_type=archive&artifact_format=zip",
                           headers={"JOB-TOKEN": job["token"]},
                           multipart={"file": {"name": "site.zip", "mimeType": "application/zip", "buffer": archive.getvalue()}})
    assert response.status == 201, response.status
    assert client.put(path, data={"token": job["token"], "state": "success"}).ok
    client.dispose()
    for _ in range(60):
        if call(f"/api/v4/projects/{project_id}/pages")["deployments"]:
            return
        time.sleep(0.25)
    raise AssertionError("Site did not become active")


def exercise(root, env):
    with smoke.cluster(root, env) as db:
        env = env | {
            "DATABASE_URL": db, "FORGE_PAGES_LISTEN": "127.0.0.1:0",
            "FORGE_PAGES_URL": "http://pages.example.test", "FORGE_PAGES_EXTERNAL_HTTPS": "true",
        }
        token = smoke.run(smoke.BINARY, "create-user", "publisher", env=env).stdout.decode().strip()
        smoke.run(smoke.BINARY, "create-user", "outsider", env=env)
        with smoke.application(root, env) as base, sync_playwright() as driver:
            def call(path, body=None):
                method = "POST" if body else "GET"
                code, raw = smoke.api(base, path, "Bearer " + token, method, body)
                assert code == (201 if body else 200), (path, code)
                return json.loads(raw)

            project = call("/api/v4/projects", {"name": "demo", "initialize_with_readme": True})
            api = f"/api/v4/projects/{project['id']}/pages"
            path = "/publisher/demo/-/pages"
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            expect.set_options(timeout=30000)
            page = browser.new_page(base_url=base, locale="en-US")
            sign_in(page, base, "publisher", password(env, "publisher"))
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto("/publisher/demo/pages")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:pages:new")
            expect(page.locator('h1[data-testid="title"]')).to_have_text("Get started with GitCrab Pages")
            expect(page.locator('h1[data-testid="title"] + p[data-testid="description"]')).to_contain_text("Use GitCrab Pages")
            page.locator('input[placeholder="node:lts"]').fill("alpine")
            page.locator('[data-testid="next-button"]:visible').click()
            page.locator('input[placeholder="npm ci"]').fill("mkdir -p public")
            page.locator('[data-testid="next-button"]:visible').click()
            page.locator('[data-testid="step"]:visible input').fill("echo Pages > public/index.html")
            page.locator('[data-testid="next-button"]:visible').click()
            draft = page.locator("#source-editor-yaml-editor .view-lines").first
            expect(draft).to_contain_text("before_script:")
            expect(draft).to_contain_text("index.html")
            # CE's Monaco extension debounces the generated pipeline value while typing.
            page.get_by_test_id("commit_message").press_sequentially("Deploy the static site", delay=20)
            page.get_by_role("button", name="Commit", exact=True).click()
            page.wait_for_url(base + "/publisher/demo/-/pipelines")
            publish(driver, base, call, project["id"])

            page.goto(path)
            expect(page.locator("body")).to_have_attribute("data-page", "projects:pages:show")
            expect(page.get_by_test_id("primary-deployment")).to_be_visible()
            expect(page.get_by_test_id("deployment-root-directory")).to_contain_text("/public")
            page.get_by_test_id("deployment-delete").click()
            expect(page.get_by_test_id("deployment-restore")).to_be_visible()
            assert not call(api)["deployments"]
            page.get_by_test_id("deployment-restore").click()
            expect(page.get_by_test_id("deployment-delete")).to_be_visible()
            assert len(call(api)["deployments"]) == 1

            page.get_by_role("tab", name="Domains & settings").click()
            original_url = call(api)["url"]
            page.get_by_role("button", name="Regenerate unique domain").click()
            with page.expect_navigation():
                page.get_by_role("dialog").get_by_role("button", name="Regenerate unique domain").click()
            assert call(api)["url"] != original_url
            page.locator('label[for="project_project_setting_attributes_pages_unique_domain_enabled"]').click()
            page.locator('label[for="project_pages_https_only"]').click()
            with page.expect_navigation():
                page.get_by_role("button", name="Save changes").click()
            expect(page).to_have_url(base + path + "#domains-settings")
            settings = call(api)
            assert settings["force_https"] and not settings["is_unique_domain_enabled"]
            expect(page.locator("#project_pages_https_only")).to_be_checked()
            outsider = browser.new_page(base_url=base)
            sign_in(outsider, base, "outsider", password(env, "outsider"))
            for route in (path, "/publisher/demo/pages"):
                for suffix in ("", "/new"):
                    assert outsider.goto(route + suffix).status == 404
            page.get_by_role("button", name="Delete Pages").click()
            with page.expect_navigation():
                page.get_by_role("dialog").get_by_role("button", name="Delete Pages").click()
            assert not call(api)["deployments"]
            # A nested repository named pages wins over the CE settings alias.
            group = call("/api/v4/groups", {"name": "Research", "path": "research"})
            tools = call("/api/v4/groups", {"name": "Tools", "path": "tools", "parent_id": group["id"]})
            call("/api/v4/projects", {"namespace_id": tools["id"], "name": "pages", "initialize_with_readme": True})
            page.goto("/research/tools/pages")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:show")
            page.goto("/research/tools/pages/pages/new")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:pages:new")
            assert not errors, errors
            browser.close()
    print("PASS: CE Pages wizard, publishing, deployment deletion and restoration, settings and access")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-pages-") as directory:
        exercise(Path(directory), os.environ.copy())
