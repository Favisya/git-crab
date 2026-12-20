"""CE project webhook and integration settings on a disposable GitCrab instance."""

from http.server import HTTPServer
import json
import os
from pathlib import Path
from queue import Queue
import secrets
import subprocess
import tempfile
from threading import Thread
import time

from playwright.sync_api import expect, sync_playwright

from administrator_browser import Receiver, sign_in
import smoke


def deliveries(page, outsider, sink, base, api, auth, row, secret):
    sink.requests = Queue()
    receiver = Thread(target=sink.serve_forever, daemon=True)
    receiver.start()
    try:
        status, _ = smoke.api(base, api + "/repository/files/test", auth, "POST",
                              {"branch": "main", "content": "test", "commit_message": "Test"})
        assert status == 201
        event, event_id, token, signed = sink.requests.get(timeout=15)
        assert event == "push" and event_id and token == secret and signed
        journal = api + f"/hooks/{row['id']}/events"
        deadline = time.monotonic() + 10
        while not json.loads(smoke.api(base, journal, auth)[1]) and time.monotonic() < deadline:
            time.sleep(.05)
        page.reload()
        page.get_by_role("link", name="View details").click()
        assert outsider.request.get(page.url).status == 404
        main = page.locator("main")
        expect(main.get_by_role("heading", name="Request details")).to_be_visible()
        expect(main).to_contain_text("<script>test</script>")
        expect(main).to_contain_text("[REDACTED]")
        assert secret not in page.content()
        page.get_by_role("button", name="Resend Request").click()
        assert sink.requests.get(timeout=15) == (event, event_id, secret, True)
        expect(page.get_by_role("link", name="View details")).to_have_count(2)
        edit = page.url.split("?", 1)[0]
        page.get_by_role("link", name="View details").first.click()
        status, _ = smoke.api(base, api + f"/hooks/{row['id']}", auth, "PUT",
                              {"url": row["url"] + "-moved"})
        assert status == 200
        with page.expect_response(lambda r: r.url.endswith("/retry")) as response:
            page.get_by_role("button", name="Resend Request").click()
        assert response.value.status == 422 and sink.requests.empty()
        expect(main.get_by_role("alert")).to_contain_text("The hook URL has changed.")
        expect(main.get_by_role("heading", name="Request details")).to_be_visible()
        page.goto(edit)
    finally:
        sink.shutdown()
        receiver.join()


def exercise(root, env):
    with smoke.cluster(root, env) as dsn, HTTPServer(("127.0.0.1", 0), Receiver) as sink:
        origin = f"http://127.0.0.1:{sink.server_port}"
        env = env | {"DATABASE_URL": dsn, "FORGE_WEBHOOK_LOCAL_ORIGINS": origin}
        password = secrets.token_urlsafe(27)
        for user in ("owner", "outsider"):
            token = smoke.run(smoke.BINARY, "create-user", user, env=env).stdout.decode().strip()
            if user == "owner":
                auth = smoke.auth(user, token)
            subprocess.run([smoke.BINARY, "set-password", user], input=password + "\n",
                           env=env, text=True, check=True, stdout=subprocess.DEVNULL)
        with smoke.application(root, env) as base, sync_playwright() as driver:
            status, data = smoke.api(base, "/api/v4/projects", auth, "POST",
                                     {"name": "sample", "initialize_with_readme": True})
            assert status == 201
            project = json.loads(data)
            api = f"/api/v4/projects/{project['id']}"
            hooks = project["web_url"] + "/-/hooks"
            integrations = project["web_url"] + "/-/settings/integrations"
            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            outsider = sign_in(browser, base, "outsider", password)
            for url in (hooks, integrations, integrations + "/mattermost/edit"):
                assert outsider.goto(url).status == 404

            errors = []
            page = sign_in(browser, base, "owner", password)
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(hooks)
            page.get_by_test_id("crud-action-toggle").click()
            page.get_by_test_id("webhook-name").fill("Project <hook>")
            page.get_by_test_id("webhook-url").fill(origin + "/test")
            push = page.get_by_role("checkbox", name="Push events A commit or branch is pushed.", exact=True)
            push.press("Space")
            expect(push).to_be_checked()
            page.get_by_test_id("generate-signing-token-button").click()
            secret = secrets.token_urlsafe(24)
            page.get_by_test_id("webhook-secret-token").fill(secret)
            page.get_by_role("button", name="Add webhook", exact=True).click()
            expect(page.locator("#webhooks > .crud-body")).to_contain_text("Project <hook>")
            page.locator("#webhooks > .crud-body").get_by_role("link", name="Edit").click()
            expect(page.get_by_test_id("webhook-name")).to_have_value("Project <hook>")
            expect(page.get_by_test_id("signing-token-hidden")).to_be_visible()
            assert secret not in page.content()
            page.get_by_test_id("webhook-name").fill("Revised")
            page.get_by_role("button", name="Save changes").click()
            expect(page.get_by_role("status").filter(has_text="Webhook updated")).to_be_visible()
            row, = json.loads(smoke.api(base, api + "/hooks", auth)[1])
            assert row["name"] == "Revised" and row["push_events"]
            assert row["token_present"] and row["signing_token_present"]
            deliveries(page, outsider, sink, base, api, auth, row, secret)
            page.get_by_role("button", name="Delete webhook").click()
            page.get_by_role("dialog").get_by_role("button", name="Delete webhook").click()
            expect(page.locator("#webhooks > .crud-body")).to_contain_text("No webhooks enabled")
            assert json.loads(smoke.api(base, api + "/hooks", auth)[1]) == []

            page.goto(integrations)
            page.get_by_test_id("inactive-integrations-table").get_by_test_id("mattermost-link").click()
            form = page.get_by_test_id("integration-settings-form")
            webhook = origin + "/private-" + secrets.token_hex(12)
            form.locator("#service-webhook").fill(webhook)
            form.locator("#service-username").fill("Test <hook>")
            form.get_by_test_id("save-changes-button").click()
            expect(page.get_by_role("status").filter(has_text="Integration settings saved")).to_be_visible()
            expect(form.locator("#service-username")).to_have_value("Test <hook>")
            assert webhook not in page.content()
            page.goto(integrations)
            page.get_by_test_id("active-integrations-table").get_by_test_id("mattermost-link").click()
            active = form.get_by_role("checkbox", name="Active", exact=True)
            expect(active).to_be_checked()
            form.get_by_text("Active", exact=True).click()
            expect(active).not_to_be_checked()
            form.get_by_test_id("save-changes-button").click()
            expect(page.get_by_role("status").filter(has_text="Integration disabled")).to_be_visible()
            assert not json.loads(smoke.api(base, api + "/integrations/mattermost", auth)[1])["active"]
            assert not errors, errors
            browser.close()
    print("PASS: CE project webhooks, integration configuration and secret redaction")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-project-hooks-") as directory:
        exercise(Path(directory), os.environ.copy())
