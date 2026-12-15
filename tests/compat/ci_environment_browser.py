"""Exercise the native deployment browser journey using disposable accounts and Runner 19.6.0."""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.parse import urlsplit
from zipfile import ZipFile

from playwright.sync_api import expect, sync_playwright

from ci_deployments import wait_for
from run import PIN, api, smoke


RUNNER_SHA = "295f0d264b540286e1d1ede2bd572f890269e2a4977c7a656a3f71280845bc2f"
ENVIRONMENT = "review-browser"
LABEL = "environment-browser-qa"
ARTIFACT_CONTENT = b"CE deployment browser fixture\n"
DEPLOY_LOG = "environment_browser_verified_deployment"
STOP_LOG = "environment_browser_verified_cleanup"


def rest(base, token, method, path, payload=None, expected=200):
    status, data = api(base, token, path, method, payload)
    if isinstance(expected, int):
        expected = (expected,)
    assert status in expected, (method, path, status, expected)
    return data


@contextmanager
def ce_backend(base, suffix, admin):
    version = rest(base, admin, "GET", "/version")
    assert version["version"] == "19.6.2" and version["revision"] == PIN[:11] and not version["enterprise"]
    accounts, user_ids = {}, []
    try:
        for role in ("owner", "reporter"):
            username = f"env-browser-{suffix}-{role}"
            password = secrets.token_urlsafe(24)
            user = rest(base, admin, "POST", "/users", {
                "username": username, "name": f"Environment browser QA {role}",
                "email": username + "@example.invalid", "password": password, "skip_confirmation": True,
            }, 201)
            user_ids.append(user["id"])
            token = rest(base, admin, "POST", f"/users/{user['id']}/personal_access_tokens",
                         {"name": "Environment browser QA", "scopes": ["api"]}, 201)["token"]
            accounts[role] = {"username": username, "password": password, "token": token}
        yield base, accounts, {"ce": version["version"], "revision": version["revision"]}
    finally:
        for user_id in reversed(user_ids):
            rest(base, admin, "DELETE", f"/users/{user_id}?hard_delete=true", expected=204)


@contextmanager
def forge_backend(root, binary, assets):
    with binary.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    env = os.environ | {"FORGE_STOCK_ASSETS_DIR": str(assets), "FORGE_GRAVATAR_ENABLED": "false"}
    with smoke.cluster(root, env) as database:
        env["DATABASE_URL"] = database
        accounts = {}
        for role in ("owner", "reporter"):
            token = smoke.run(binary, "create-user", role, env=env).stdout.decode().strip()
            password = secrets.token_urlsafe(24)
            subprocess.run([binary, "set-password", role], input=(password + "\n").encode(),
                           env=env, capture_output=True, check=True, timeout=30)
            accounts[role] = {"username": role, "password": password, "token": token}
        with patch.object(smoke, "wait_for", wait_for_service):
            with smoke.application(root, env, binary=binary) as base:
                yield base, accounts, {"forge_binary_sha256": digest}


def wait_for_service(probe, process, log):
    def ready():
        if process.poll() is not None:
            raise RuntimeError(log.read_text())
        return probe()

    return wait_for(ready, f"startup timed out: {log}", timeout=90)


@contextmanager
def runner(root, base, call, project_id, binary):
    info = call("POST", "/user/runners", {
        "runner_type": "project_type", "project_id": project_id,
        "tag_list": [LABEL], "run_untagged": False,
    }, 201)
    env = {
        "PATH": os.environ["PATH"], "HOME": str(root), "LANG": "C.UTF-8",
        "CONFIG_FILE": str(root / "config.toml"), "CI_SERVER_URL": base,
        "RUNNER_BUILDS_DIR": str(root / "builds"),
        "RUNNER_CACHE_DIR": str(root / "cache"),
    }

    def invoke(*args, registration=False):
        variables = env | ({"CI_SERVER_TOKEN": info["token"]} if registration else {})
        result = subprocess.run([binary, *args], env=variables, cwd=root,
                                capture_output=True, timeout=150)
        assert result.returncode == 0, (args[0], result.returncode)

    try:
        invoke("register", "--non-interactive", "--executor", "shell", "--name", LABEL,
               registration=True)
        yield lambda: invoke("run-single", "-r", LABEL, "--max-builds", "1",
                             "--wait-timeout", "55")
    finally:
        call("DELETE", f"/runners/{info['id']}", expected=204)


def login(browser, base, actor, viewport):
    """Prevent any browser dependency on another host, including an old CE."""
    page = browser.new_page(locale="en-US", service_workers="block", viewport=viewport)
    origin = urlsplit(base)
    page.route("**/*", lambda route: route.continue_()
               if urlsplit(route.request.url).netloc == origin.netloc else route.abort())
    page.goto(base + "/users/sign_in")
    page.locator('[name="user[login]"]').fill(actor["username"])
    page.locator('[name="user[password]"]').fill(actor["password"])
    page.locator('[name="user[password]"]').press("Enter")
    page.wait_for_url(lambda url: urlsplit(url).path != "/users/sign_in")
    return page


def fixture(root, base, owner, project):
    env = os.environ | {
        "GIT_AUTHOR_DATE": "2026-01-15T12:00:00Z",
        "GIT_COMMITTER_DATE": "2026-01-15T12:00:00Z",
    }
    work = root / "source"
    smoke.git(env, "init", "-b", "main", work)
    config = {
        "workflow": {"rules": [{"if": '$CI_PIPELINE_SOURCE == "web"'}, {"when": "never"}]},
        "default": {"tags": [LABEL]},
        "stages": ["deploy", "cleanup"],
        "deploy": {
            "stage": "deploy",
            "environment": {
                "name": ENVIRONMENT, "on_stop": "cleanup",
                "url": "https://review.example.invalid", "auto_stop_in": "2 hours",
            },
            "script": [
                'test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"',
                'test "$CI_PIPELINE_SOURCE" = web',
                f'test "$CI_ENVIRONMENT_NAME" = {ENVIRONMENT}',
                'test "$CI_ENVIRONMENT_ACTION" = start',
                f'echo {DEPLOY_LOG}',
                "mkdir -p result",
                "printf 'CE deployment browser fixture\\n' > result/receipt.txt",
            ],
            "artifacts": {"paths": ["result/receipt.txt"]},
        },
        "cleanup": {
            "stage": "cleanup", "when": "manual",
            "environment": {"name": ENVIRONMENT, "action": "stop"},
            "script": [
                'test "$CI_ENVIRONMENT_ACTION" = stop',
                f'test "$CI_ENVIRONMENT_NAME" = {ENVIRONMENT}',
                f'echo {STOP_LOG}',
            ],
        },
    }
    (work / ".gitlab-ci.yml").write_text(json.dumps(config))
    smoke.git(env, "add", ".gitlab-ci.yml", cwd=work)
    smoke.git(env, "-c", "user.name=Deployment UX QA", "-c",
              "user.email=qa@example.invalid", "commit", "-m", "Deployment environment browser fixture",
              cwd=work)
    sha = smoke.git(env, "rev-parse", "HEAD", cwd=work).stdout.decode().strip()
    remote = f"{base}/{project['path_with_namespace']}.git"
    auth = smoke.auth(owner["username"], owner["token"])
    smoke.git(env, "push", remote, "HEAD:refs/heads/main", cwd=work, credentials=auth)
    return sha


def mounts(page):
    return page.evaluate(
        """() => [...new Set([
            ...Array.from(document.querySelectorAll('script[src]'), node => node.src),
            ...performance.getEntriesByType('resource').map(entry => entry.name),
        ].map(url => new URL(url).pathname).filter(path =>
            path.includes('.pipelines.') || path.includes('.jobs.') ||
            path.includes('.environments.') || path.includes('.deployments.') ||
            path.includes('pipeline-new.js'))) ].sort()"""
    )


def read_job(page, project_url, job_id, marker, archive=False):
    address = f"{project_url}/-/jobs/{job_id}"
    assert page.goto(address, wait_until="domcontentloaded").ok
    expect(page.get_by_test_id("job-log-content")).to_contain_text(marker, timeout=25000)
    if archive:
        if not page.get_by_test_id("job-sidebar").is_visible():
            page.get_by_role("button", name="Toggle sidebar").click()
        with page.expect_download() as downloaded:
            page.get_by_test_id("download-artifacts").click()
        assert downloaded.value.url == address + "/artifacts/download"
        with ZipFile(io.BytesIO(downloaded.value.path().read_bytes())) as zip_file:
            assert zip_file.read("result/receipt.txt") == ARTIFACT_CONTENT
    return address


def open_environments(page, address):
    sidebar = page.get_by_test_id("super-sidebar")
    sidebar_toggle = page.get_by_test_id("super-sidebar-toggle-button")
    if sidebar_toggle.is_visible():
        sidebar_toggle.click()
    link = sidebar.get_by_role("link", name="Environments", exact=True)
    if not link.is_visible():
        sidebar.get_by_role("button", name="Operate", exact=True).click()
    path = urlsplit(address).path
    expect(link).to_have_attribute("href", re.compile(re.escape(path) + r"$"))
    with page.expect_response(lambda response: urlsplit(response.url).path == path + ".json"
                              and response.request.method == "GET") as environment_list:
        link.click()
    assert environment_list.value.ok, ("native environments list", environment_list.value.status)
    assert urlsplit(page.url).path.rstrip("/") == path, page.url


def check_native_forms(page, environments, list_environments, get_environment, create_environment):
    folder_name = "qa-browser-forms"
    environment_name = folder_name + "/manual"
    original_description = "Browser-created QA environment"
    edited_description = "Browser-edited QA environment"
    original_url = "https://manual-first.example.invalid"
    edited_url = "https://manual-edited.example.invalid"
    detail_path = re.compile(re.escape(urlsplit(environments).path) + r"/\d+$")

    def is_detail(address):
        return detail_path.fullmatch(urlsplit(address).path.rstrip("/")) is not None

    def save(operation, expected_description, expected_url):
        with page.expect_request(lambda request: urlsplit(request.url).path == "/api/graphql"
                                 and request.method == "POST"
                                 and operation in (request.post_data or "")) as mutation:
            page.get_by_test_id("save-environment").click()
        payload = mutation.value.post_data_json
        requests = payload if isinstance(payload, list) else [payload]
        request, = [item for item in requests if item.get("operationName") == operation]
        change = request["variables"]["input"]
        transmitted = (change["description"], change["externalUrl"])
        expected = (expected_description, expected_url)
        assert transmitted == expected, (operation, transmitted, expected)

    page.get_by_role("link", name="New environment", exact=True).click()
    page.wait_for_url(environments + "/new")
    name = page.locator("#environment_name")
    description = page.locator('#new_environment .common-note-form').locator(
        'textarea:visible, [contenteditable="true"]:visible'
    )
    description_value = page.locator("#environment_description")

    def type_description(text):
        description.click()
        description.press("Control+a")
        description.press_sequentially(text)
        expect(description_value).to_have_value(text, timeout=10000)

    url = page.locator("#environment_external_url")
    name.fill(environment_name)
    type_description(original_description)
    url.fill(original_url)
    new_chunks = mounts(page)
    assert "/assets/webpack/pages.projects.environments.new.414ee1e6.chunk.js" in new_chunks, new_chunks
    save("createEnvironment", original_description, original_url)
    page.wait_for_url(is_detail, wait_until="domcontentloaded")
    created, = [item for item in list_environments() if item["name"] == environment_name]
    saved = get_environment(created["id"])
    expected = (original_description, original_url)
    persisted = (saved["description"], saved["external_url"])
    assert persisted == expected, (persisted, expected)
    assert urlsplit(page.url).path.rstrip("/").endswith(f"/-/environments/{created['id']}")

    page.get_by_test_id("edit-button").click()
    page.wait_for_url(environments + f"/{created['id']}/edit")
    expect(name).to_be_disabled()
    expect(name).to_have_value(environment_name)
    expect(url).to_have_value(original_url)
    wait_for(lambda: description.evaluate("(node) => (node.value ?? node.textContent).trim()")
             == original_description, "original description did not load into the editor")
    type_description(edited_description)
    url.fill(edited_url)
    edit_chunks = mounts(page)
    assert "/assets/webpack/pages.projects.environments.edit.6e72d5d4.chunk.js" in edit_chunks, edit_chunks
    save("updateEnvironment", edited_description, edited_url)
    page.wait_for_url(is_detail, wait_until="domcontentloaded")
    saved = get_environment(created["id"])
    expected = (edited_description, edited_url)
    persisted = (saved["description"], saved["external_url"])
    assert persisted == expected, (persisted, expected)
    expect(page.get_by_text(edited_description, exact=True)).to_be_visible(timeout=25000)

    create_environment(folder_name + "/sibling")
    assert page.goto(environments, wait_until="domcontentloaded").ok
    page.get_by_role("link", name=re.compile(rf"^{folder_name}(?:\s|$)")).click()
    page.wait_for_url(environments + "/folders/" + folder_name)
    expect(page.get_by_test_id("folder-name")).to_contain_text(folder_name)
    folder_chunks = mounts(page)
    assert "/assets/webpack/pages.projects.environments.folder.a1c3d0b2.chunk.js" in folder_chunks, folder_chunks
    row = page.get_by_role("link", name="manual", exact=True)
    expect(row).to_have_attribute("href", re.compile(rf"/-/environments/{created['id']}$"))
    row.click()
    page.wait_for_url(is_detail, wait_until="domcontentloaded")
    expect(page.get_by_text(edited_description, exact=True)).to_be_visible(timeout=25000)
    return {"environment_new": new_chunks, "environment_edit": edit_chunks, "environment_folder": folder_chunks}


def exercise(base, people, suffix, meta, root, args):
    owner, peer = people["owner"], people["reporter"]

    def call(method, route, payload=None, expected=200, actor=owner):
        return rest(base, actor["token"], method, route, payload, expected)

    def announce(step):
        print(step, flush=True)

    project = call("POST", "/projects", {
        "name": "env-browser-" + suffix, "visibility": "private",
        "default_branch": "main", "auto_devops_enabled": False,
    }, 201)
    scope = f"/projects/{project['id']}"
    project_url = f"{base}/{project['path_with_namespace']}"
    try:
        reader = call("GET", "/user", actor=peer)
        call("POST", scope + "/members", {"user_id": reader["id"], "access_level": 20}, 201)
        sha = fixture(root, base, owner, project)
        statuses = {}
        with sync_playwright() as driver, ExitStack() as stack:
            browser = driver.chromium.launch(executable_path=args.browser)
            stack.callback(browser.close)
            viewport = {"width": args.width, "height": 900}
            page = login(browser, base, owner, viewport)
            reader_page = login(browser, base, peer, viewport)
            runner_root = root / "runner"
            runner_root.mkdir()
            once = stack.enter_context(runner(runner_root, base, call, project["id"], args.runner))
            network = {}

            def record(response):
                path = urlsplit(response.url).path
                if path == "/api/graphql" and response.request.method == "POST":
                    payload = response.request.post_data_json
                    for query in payload if isinstance(payload, list) else [payload]:
                        if isinstance(query, dict) and query.get("operationName"):
                            network[query["operationName"]] = response.status

            page.on("response", record)
            pipelines = project_url + "/-/pipelines"
            assert page.goto(pipelines + "/new?ref=main", wait_until="domcontentloaded").ok
            expect(page.get_by_test_id("run-pipeline-button")).to_be_visible(timeout=25000)
            create_chunks = mounts(page)
            assert create_chunks == ["/assets/webpack/pages.projects.pipelines.new.f2666dd4.chunk.js"], create_chunks
            with page.expect_response(lambda response: urlsplit(response.url).path == "/api/graphql"
                                      and response.request.method == "POST"
                                      and "internalPipelineCreate" in (response.request.post_data or "")) as created:
                page.get_by_test_id("run-pipeline-button").click()
            statuses["pipeline_create_http"] = created.value.status
            assert statuses["pipeline_create_http"] == 200
            pipeline_path = re.compile(re.escape(urlsplit(pipelines).path) + r"/\d+$")
            page.wait_for_url(lambda address: pipeline_path.fullmatch(urlsplit(address).path.rstrip("/")) is not None,
                              wait_until="domcontentloaded")
            pipeline_id = int(urlsplit(page.url).path.rstrip("/").rsplit("/", 1)[-1])
            pipeline_route = f"{scope}/pipelines/{pipeline_id}"
            pipeline = call("GET", pipeline_route)
            assert pipeline["source"] == "web" and pipeline["sha"] == sha
            announce("PASS original pipeline creation")

            def jobs():
                return {job["name"]: job for job in call("GET", pipeline_route + "/jobs")}

            first = wait_for(lambda: jobs().get("deploy"), "deployment job missing")
            assert first["status"] in {"created", "pending"}
            once()
            job_path = scope + f"/jobs/{first['id']}"
            wait_for(lambda: call("GET", job_path)["status"] == "success", "first Runner completion missing")
            job_url = read_job(page, project_url, first["id"], DEPLOY_LOG, True)
            job_chunks = mounts(page)
            assert "/assets/webpack/pages.projects.jobs.show.565ab5e5.chunk.js" in job_chunks, job_chunks
            assert reader_page.goto(job_url, wait_until="domcontentloaded").ok
            expect(reader_page.get_by_test_id("job-log-content")).to_contain_text(DEPLOY_LOG, timeout=20000)
            expect(reader_page.get_by_test_id("retry-job-link")).to_have_count(0)
            announce("PASS official Runner deployment, original browser trace and artifact, Reporter read-only")

            with page.expect_response(lambda response: response.request.method == "POST"
                                      and urlsplit(response.url).path.endswith("/retry")) as retried:
                page.get_by_test_id("retry-job-link").click()
            statuses["retry_http"] = retried.value.status
            assert statuses["retry_http"] == 302
            replacement = wait_for(lambda: (job if (job := jobs().get("deploy"))
                                            and job["id"] != first["id"] else None), "replacement missing")
            page.wait_for_url(f"{project_url}/-/jobs/{replacement['id']}")
            once()
            wait_for(lambda: call("GET", scope + f"/jobs/{replacement['id']}")["status"] == "success",
                     "second Runner completion missing")
            read_job(page, project_url, replacement["id"], DEPLOY_LOG, True)
            assert call("GET", job_path)["status"] == "success"
            announce("PASS original job retry opens new attempt and Runner completes it")

            rows = call("GET", scope + "/environments")
            row, = [item for item in rows if item["name"] == ENVIRONMENT]
            assert row["state"] == "available"
            environment_api = f"{scope}/environments/{row['id']}"
            details = call("GET", environment_api)
            assert details["last_deployment"]["deployable"]["id"] == replacement["id"]
            environments = project_url + "/-/environments"
            environment_url = environments + f"/{row['id']}"
            open_environments(page, environments)
            environment_link = page.get_by_role("link", name=ENVIRONMENT, exact=True)
            expect(environment_link).to_be_visible(timeout=25000)
            index_chunks = mounts(page)
            assert "/assets/webpack/pages.projects.environments.index.e786b125.chunk.js" in index_chunks, index_chunks
            expect(environment_link).to_have_attribute("href", re.compile(f"/-/environments/{row['id']}(?:\\?.*)?$"))
            with page.expect_response(lambda response: urlsplit(response.url).path == "/api/graphql"
                                      and response.request.method == "POST"
                                      and "getEnvironmentDetails" in (response.request.post_data or "")) as history:
                environment_link.click()
            assert urlsplit(page.url).path.rstrip("/") == urlsplit(environment_url).path, page.url
            expect(page.get_by_test_id("deployment-id").first).to_be_visible(timeout=25000)
            assert history.value.status == 200
            history_data = history.value.json()
            assert "errors" not in history_data, history_data.get("errors")
            native_environment = history_data["data"]["project"]["environment"]
            assert native_environment["name"] == ENVIRONMENT
            assert native_environment["lastDeployment"]["job"]["id"].endswith(f"/{replacement['id']}")
            deployment, = [item for item in native_environment["deployments"]["nodes"]
                           if item["job"]["id"].endswith(f"/{replacement['id']}")]
            assert deployment["status"].lower() == "success"
            details_chunks = mounts(page)
            assert "/assets/webpack/pages.projects.environments.show.d3db7bff.chunk.js" in details_chunks, details_chunks
            deployment_path = urlsplit(deployment["webPath"]).path
            page.locator(f'a[href$="{deployment_path}"]').first.click()
            page.wait_for_url(base + deployment_path)
            deployment_panel = page.locator("#content-body")
            expect(deployment_panel.get_by_role("heading", name=f"Deployment #{deployment['iid']}",
                                                exact=True)).to_be_visible()
            expect(deployment_panel.get_by_role("link", name=sha[:8], exact=True)).to_be_visible()
            expect(deployment_panel.get_by_role("link", name=ENVIRONMENT, exact=True)).to_be_visible()
            deployment_chunks = mounts(page)
            assert "/assets/webpack/pages.projects.deployments.show.f50e6077.chunk.js" in deployment_chunks, deployment_chunks
            announce("PASS original deployment history and deployment drill-down")
            assert page.goto(environment_url, wait_until="domcontentloaded").ok
            assert reader_page.goto(environment_url, wait_until="domcontentloaded").ok
            expect(reader_page.get_by_test_id("deployment-id").first).to_be_visible(timeout=25000)
            expect(reader_page.get_by_test_id("stop-button")).to_have_count(0)
            call("POST", environment_api + "/stop", expected=(403, 404), actor=peer)

            if args.stop_route == "index":
                assert page.goto(environments, wait_until="domcontentloaded").ok
                control = page.get_by_test_id("stop-environment-button")
            else:
                control = page.get_by_test_id("stop-button")
            expect(control).to_be_visible(timeout=25000)
            control.click()
            modal = page.get_by_role("dialog")
            expect(modal.get_by_test_id("stop-environment-message")).to_contain_text(ENVIRONMENT)
            stop_path = urlsplit(environment_url).path + "/stop"
            stop_address = re.compile(re.escape(environment_url) + r"/stop(?:\.json)?(?:\?.*)?$")
            stop_response = {}

            def capture_stop(route):
                result = route.fetch()
                stop_response.update(result.json())
                route.fulfill(response=result)

            page.route(stop_address, capture_stop)
            with page.expect_response(lambda response: response.request.method == "POST"
                                      and urlsplit(response.url).path in
                                      {stop_path, stop_path + ".json"}) as stopped:
                modal.get_by_role("button", name="Stop environment", exact=True).click()
            page.unroute(stop_address, capture_stop)
            statuses["stop_web_http"] = stopped.value.status
            assert statuses["stop_web_http"] == 200
            assert stopped.value.request.post_data_json == {"force": False}
            assert call("GET", environment_api)["state"] == "stopping"
            wait_for(lambda: jobs()["cleanup"]["status"] == "pending", "cleanup job not queued")
            cleanup_link = stop_response["redirect_url"]
            cleanup_id = jobs()["cleanup"]["id"]
            assert urlsplit(cleanup_link).path == urlsplit(project_url).path + f"/-/jobs/{cleanup_id}"
            once()
            current = wait_for(lambda: (item if (item := call("GET", environment_api))["state"] == "stopped"
                                        else None), "cleanup did not stop the environment", timeout=60)
            assert current["auto_stop_at"] is None
            cleanup = jobs()["cleanup"]
            assert cleanup["status"] == "success" and cleanup["user"]["username"] == owner["username"]
            read_job(page, project_url, cleanup["id"], STOP_LOG)
            assert page.goto(environment_url, wait_until="domcontentloaded").ok
            expect(page.get_by_test_id("deployment-id").first).to_be_visible(timeout=25000)
            expect(page.get_by_test_id("stop-button")).to_have_count(0)
            expect(page.get_by_test_id("force-stop-button")).to_have_count(0)
            expect(page.get_by_test_id("destroy-button")).to_be_visible(timeout=25000)

            assert page.goto(environments, wait_until="domcontentloaded").ok
            expect(page.get_by_role("tab", name=re.compile(r"^Active"))).to_be_visible(timeout=25000)
            expect(environment_link).to_have_count(0)
            page.get_by_role("tab", name=re.compile(r"^Stopped")).click()
            expect(environment_link).to_be_visible(timeout=25000)
            announce("PASS original Operate > Environments navigation and stop dialog, cleanup Runner, Stopped tab")
            form_chunks = check_native_forms(
                page, environments, lambda: call("GET", scope + "/environments"),
                lambda item_id: call("GET", f"{scope}/environments/{item_id}"),
                lambda name: call("POST", scope + "/environments", {"name": name}, 201),
            )
            announce("PASS original environment new, edit, and folder")

            return {"instance": meta, "fixture_sha": sha, "runner": "19.6.0 9e4c6b50",
                    "runner_sha256": RUNNER_SHA, "stop_route": args.stop_route, "width": args.width,
                    "result": {"pipeline_source": "web", "original_job_status": "success",
                               "original_job_and_retry_artifact_verified": True,
                               "retry_created_new_job": True, "environment_states": ["available", "stopping", "stopped"],
                               "cleanup_ran_as_pipeline_author": True, "reporter_read_only": True,
                               "original_project_navigation": True,
                               "original_deployment_history_reads_retry": True,
                               "original_deployment_detail": True,
                               "original_environment_new_edit_folder": True, **statuses},
                    "original_asset_paths": {"create": create_chunks, "job": job_chunks,
                                             "environment_index": index_chunks, "environment_detail": details_chunks,
                                             "deployment_detail": deployment_chunks, **form_chunks},
                    "graphql_operations": network}
    finally:
        call("DELETE", scope, expected=202)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    instance = parser.add_mutually_exclusive_group()
    instance.add_argument("--forge", type=Path, default=Path(smoke.BINARY),
                          help="Forge server executable, defaults to FORGE_BIN")
    instance.add_argument("--ce-base", help="Disposable GitLab CE 19.6.2 base URL")
    parser.add_argument("--stock-assets", type=Path, default=os.environ.get("FORGE_STOCK_ASSETS_DIR"),
                        help="Directory holding the verified CE package, defaults to FORGE_STOCK_ASSETS_DIR")
    parser.add_argument("--runner", type=Path, required=True, help="Official GitLab Runner 19.6.0 Linux amd64 executable")
    parser.add_argument("--browser", default=os.environ.get("CHROMIUM"),
                        help="Chromium executable, defaults to CHROMIUM or the Playwright browser")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--stop-route", choices=["index", "detail"], default="detail")
    parser.add_argument("--width", type=int, default=1440)
    args = parser.parse_args()
    args.runner = args.runner.resolve()
    with args.runner.open("rb") as stream:
        assert hashlib.file_digest(stream, "sha256").hexdigest() == RUNNER_SHA
    admin = os.environ.get("GITLAB_QA_ADMIN_ACCESS_TOKEN")
    if args.ce_base and not admin:
        parser.error("--ce-base requires GITLAB_QA_ADMIN_ACCESS_TOKEN for disposable accounts")
    if not args.ce_base and not args.stock_assets:
        parser.error("--stock-assets or FORGE_STOCK_ASSETS_DIR is required for Forge")
    suffix = secrets.token_hex(5)
    with TemporaryDirectory(prefix="environment-browser-") as directory:
        root = Path(directory)
        if args.ce_base:
            backend = ce_backend(args.ce_base.rstrip("/"), suffix, admin)
        else:
            backend = forge_backend(root, args.forge.resolve(), args.stock_assets.resolve())
        with backend as (base, people, instance_record):
            result = exercise(base, people, suffix, instance_record, root, args)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
