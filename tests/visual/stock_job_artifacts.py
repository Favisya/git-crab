"""Verify the original job archive controls and file routes with official Runner ZIPs."""

import argparse
import io
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4
from zipfile import ZipFile

from playwright.sync_api import expect, sync_playwright

from stock_job import call, ce_browser, open_job, run_job, target, wait_for


MARKER = b"stock-job-artifact-fixture"
FILE = "result/subdir/quarter 1.txt"
CONTENT = "Archive fixture / ö\n".encode()


def exercise(root, env, base, owner, reporter, browser, runner, ce):
    tag = "stock-archive-" + uuid4().hex[:8]
    project = call(base, owner, "/projects", "POST", {
        "name": tag, "visibility": "private", "default_branch": "main", "initialize_with_readme": True,
    }, 201)
    scope = f"/projects/{project['id']}"
    reader = call(base, reporter, "/user")["id"]
    try:
        call(base, owner, scope + "/members", "POST", {"user_id": reader, "access_level": 20}, 201)
        variants = {"shared": "all", "maintainer_only": "maintainer", "closed": "none"}
        config = {"workflow": {"rules": [{"if": '$CI_PIPELINE_SOURCE == "api"'}]}}
        config.update({
            name: {"tags": [tag], "script": [
                "mkdir -p result/subdir",
                'printf "Archive fixture / ö\\n" > "result/subdir/quarter 1.txt"',
                "echo " + MARKER.decode(),
            ], "artifacts": {"paths": ["result/"], "access": policy,
                             "expire_in": "15 seconds" if name == "shared" else "1 week"}}
            for name, policy in variants.items()
        })
        call(base, owner, scope + "/repository/commits", "POST", {
            "branch": "main", "commit_message": "Original archive browser fixture",
            "actions": [{"action": "create", "file_path": ".gitlab-ci.yml", "content": json.dumps(config)}],
        }, 201)
        pipeline = call(base, owner, scope + "/pipeline", "POST", {"ref": "main"}, 201)
        assert run_job(root, env, base, owner["token"], project["id"], "main", tag, runner,
                       set(variants), MARKER, "api", settle_timeout=18)
        jobs = {job["name"]: job["id"] for job in
                call(base, owner, scope + f"/pipelines/{pipeline['id']}/jobs")}
        path = f"/{project['path_with_namespace']}/-/jobs/"
        with ce_browser.browser_context(browser, base, "desktop") as owning, \
             ce_browser.browser_context(browser, base, "desktop") as reporting:
            page, reader_page = owning.new_page(), reporting.new_page()
            ce_browser.sign_in(page, owner, base, proxied=False)
            ce_browser.sign_in(reader_page, reporter, base, proxied=False)
            url = base + path + str(jobs["shared"])
            archive = url + "/artifacts/"
            open_job(page, url, "shared")
            with page.expect_download() as downloaded:
                page.get_by_test_id("download-artifacts").click()
            assert downloaded.value.url == archive + "download"
            payload = downloaded.value.path().read_bytes()
            with ZipFile(io.BytesIO(payload)) as zip_file:
                assert zip_file.read(FILE) == CONTENT
            repeated = page.request.get(archive + "download")
            assert repeated.ok and repeated.body() == payload

            expired = wait_for(lambda: page.request.get(url + ".json").json()["artifact"].get("expired"),
                               "the retained fixture did not expire")
            assert expired and page.request.get(url + ".json").json()["artifact"]["locked"]
            with page.expect_response(lambda response: response.request.method == "POST"
                                      and urlsplit(response.url).path.endswith("/artifacts/keep")) as kept:
                page.get_by_test_id("keep-artifacts").click()
            assert kept.value.status == 302
            assert not page.request.get(url + ".json").json()["artifact"].get("expire_at")
            open_job(page, url, "shared")
            page.get_by_test_id("browse-artifacts-button").click()
            expect(page.locator("body")).to_have_attribute("data-page", "projects:artifacts:browse")
            page.get_by_role("link", name="result", exact=True).click()
            page.get_by_role("link", name="subdir", exact=True).click()
            page.get_by_role("link", name="quarter 1.txt", exact=True).click()
            expect(page.locator("body")).to_have_attribute("data-page", "projects:artifacts:file")
            expect(page.get_by_text("The source could not be displayed", exact=False)).to_be_visible()
            with page.expect_download() as member:
                page.get_by_role("link", name="Download", exact=True).click()
            assert member.value.path().read_bytes() == CONTENT

            open_job(reader_page, url, "shared")
            expect(reader_page.get_by_test_id("download-artifacts")).to_be_visible()
            expect(reader_page.get_by_test_id("keep-artifacts")).to_have_count(0)
            for actor_page, job in [(reader_page, "maintainer_only"), (page, "closed")]:
                locked = base + path + str(jobs[job])
                open_job(actor_page, locked, job)
                expect(actor_page.get_by_test_id("download-artifacts")).to_have_count(0)
                expect(actor_page.get_by_test_id("browse-artifacts-button")).to_have_count(0)
                for suffix in ("download", "browse", "raw/result/subdir/quarter%201.txt"):
                    assert actor_page.request.get(locked + "/artifacts/" + suffix).status == 404
                if not ce:
                    file = actor_page.request.get(locked + "/artifacts/file/result/subdir/quarter%201.txt")
                    assert file.status == 404 and CONTENT not in file.body()
    finally:
        call(base, owner, scope, "DELETE", expected=202)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ce", type=Path, help="Private JSON with owner and reporter credentials for pinned CE")
    parser.add_argument("--runner", type=Path, required=True)
    args = parser.parse_args()
    if not args.ce and not os.getenv("FORGE_STOCK_ASSETS_DIR"):
        parser.error("set FORGE_STOCK_ASSETS_DIR to the verified original job page asset package")
    with tempfile.TemporaryDirectory(prefix="stock-archive-browser-") as tmp, sync_playwright() as driver:
        root, env = Path(tmp), dict(os.environ)
        with target(root, env, args.ce) as (base, owner, reporter), \
             driver.chromium.launch(executable_path=os.environ.get("CHROMIUM")) as browser:
            exercise(root, env, base, owner, reporter, browser, args.runner, args.ce is not None)
    print("Original artifact download, Keep, browse, file links and scoped reads passed")
