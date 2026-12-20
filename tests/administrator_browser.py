"""CE admin pages backed by an isolated GitCrab instance."""

from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
from queue import Queue
import secrets
import subprocess
import tempfile
from threading import Thread

from playwright.sync_api import expect, sync_playwright
import smoke


def sign_in(browser, base, user, password):
    page = browser.new_page(locale="en-US")
    page.goto(base + "/users/sign_in")
    page.get_by_test_id("username-field").fill(user)
    page.get_by_test_id("password-field").fill(password)
    page.get_by_test_id("sign-in-button").click()
    expect(page).to_have_url(base + "/")
    return page


def users(page, base):
    page.get_by_test_id("topbar-admin-link").click()
    expect(page.locator("body")).to_have_attribute("data-page", "admin:dashboard:index")
    expect(page.locator("main")).to_contain_text("operator")
    with page.expect_response(lambda response: response.url.endswith("/api/graphql") and
                              "getUsersMembershipCountsQuery" in (response.request.post_data or "")) as response:
        page.goto(base + "/admin/users")
    data = response.value.json()
    assert not data.get("errors"), data.get("errors")
    assert len(data["data"]["users"]["nodes"]) == 2
    expect(page.locator("main table")).to_contain_text("reader")
    page.get_by_role("link", name="New user", exact=True).click()
    page.locator("#user_name").fill("A <B>")
    page.locator("#user_email").fill("new@example.invalid")
    page.locator("#user_username").fill("newaccount")
    page.locator("#user_projects_limit").fill("8")
    page.get_by_role("button", name="Create user").click()
    target = base + "/admin/users/newaccount"
    expect(page).to_have_url(target)
    expect(page.get_by_test_id("page-heading")).to_contain_text("A <B>")
    page.get_by_test_id("edit").click()
    expect(page).to_have_url(target + "/edit")
    expect(page.locator("#user_projects_limit")).to_have_value("8")
    page.locator("#user_name").fill("Updated user")
    page.get_by_role("button", name="Save changes").click()
    expect(page.get_by_test_id("page-heading")).to_contain_text("Updated user")
    for action, state in (("Block", "Blocked"), ("Unblock", "Active")):
        page.get_by_test_id("user-actions-dropdown-toggle").click()
        page.get_by_text(action, exact=True).click()
        page.get_by_role("dialog").get_by_role("button", name=action, exact=True).click()
        expect(page.locator("main .content-list").first).to_contain_text(state)
    page.goto(base + "/admin/users")
    search = page.get_by_placeholder("Search by name, email, or username")
    search.fill("newaccount")
    page.get_by_test_id("filtered-search-block").get_by_test_id("search-button").click()
    page.wait_for_url("**/admin/users?*search_query=newaccount*")
    expect(page.locator("main table")).to_contain_text("Updated user")
    expect(page.locator("main table")).not_to_contain_text("reader")


def settings(page, base):
    page.goto(base + "/admin/application_settings/general")
    page.locator("#js-account-settings button.js-settings-toggle").click()
    limit = page.locator("#application_setting_default_projects_limit")
    limit.fill("9")
    page.locator("#account-settings").get_by_role("button", name="Save changes").click()
    page.goto(base + "/admin/users/new")
    expect(page.locator("#user_projects_limit")).to_have_value("9")


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.put((data["event_name"], self.headers.get("webhook-id"),
                                  self.headers.get("X-Gitlab-Token"), bool(self.headers.get("webhook-signature"))))
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"<script>test</script>")

    def log_message(self, *_):
        pass


def hooks(page, base, env, server):
    origin = env["FORGE_WEBHOOK_LOCAL_ORIGINS"]
    page.goto(base + "/admin/hooks")
    page.get_by_test_id("crud-action-toggle").click()
    page.get_by_test_id("webhook-name").fill("Audit <log>")
    page.get_by_test_id("webhook-url").fill(origin + "/test")
    page.get_by_test_id("generate-signing-token-button").click()
    secret = secrets.token_urlsafe(24)
    page.get_by_test_id("webhook-secret-token").fill(secret)
    page.get_by_role("button", name="Add webhook", exact=True).click()
    expect(page.locator("#system-hooks > .crud-body")).to_contain_text("Audit <log>")
    smoke.run(smoke.BINARY, "create-user", "hooktest", env=env)
    event, event_id, token, signed = server.requests.get(timeout=15)
    assert event == "user_create" and event_id and token == secret and signed
    page.locator("#system-hooks > .crud-body").get_by_role("link", name="Edit").click()
    expect(page.get_by_test_id("webhook-name")).to_have_value("Audit <log>")
    expect(page.get_by_test_id("signing-token-hidden")).to_be_visible()
    assert secret not in page.content()
    page.get_by_test_id("webhook-name").fill("Revised")
    page.get_by_role("button", name="Save changes").click()
    expect(page.get_by_role("status").filter(has_text="Webhook updated")).to_be_visible()
    page.get_by_role("link", name="View details").click()
    expect(page.locator("main")).to_contain_text("<script>test</script>")
    expect(page.locator("main")).to_contain_text("user_create")
    expect(page.locator("main")).to_contain_text("[REDACTED]")
    assert secret not in page.content()
    page.get_by_role("button", name="Resend Request").click()
    assert server.requests.get(timeout=15) == (event, event_id, secret, True)
    expect(page.get_by_role("link", name="View details")).to_have_count(2)
    page.get_by_role("button", name="Delete webhook").click()
    page.get_by_role("dialog").get_by_role("button", name="Delete webhook").click()
    expect(page.locator("#system-hooks > .crud-body")).to_contain_text("No webhooks enabled")


def exercise(root, env):
    with smoke.cluster(root, env) as dsn, HTTPServer(("127.0.0.1", 0), Receiver) as server:
        server.requests = Queue()
        origin = f"http://127.0.0.1:{server.server_port}"
        env = env | {"DATABASE_URL": dsn, "FORGE_WEBHOOK_LOCAL_ORIGINS": origin, "FORGE_SENDMAIL": "/bin/true"}
        password = secrets.token_urlsafe(27)
        for user in ("operator", "reader"):
            smoke.run(smoke.BINARY, "create-user", user, env=env)
            subprocess.run([smoke.BINARY, "set-password", user], input=password + "\n",
                           env=env, text=True, check=True, stdout=subprocess.DEVNULL)
        smoke.run(smoke.BINARY, "grant-instance-admin", "operator", env=env)
        with smoke.application(root, env) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            guest = browser.new_page()
            guest.goto(base + "/admin")
            assert guest.url.startswith(base + "/users/sign_in")
            reader = sign_in(browser, base, "reader", password)
            expect(reader.get_by_test_id("topbar-admin-link")).to_have_count(0)
            for path in ("/admin", "/admin/users", "/admin/hooks"):
                assert reader.request.get(base + path).status == 404
            query = 'query { users(usernames:["operator"]){ nodes { groupCount projectCount } } }'
            result = reader.request.post(base + "/api/graphql", data={"query": query})
            assert result.status in (401, 403, 404) or result.json().get("errors")
            page = sign_in(browser, base, "operator", password)
            errors = []
            page.on("pageerror", lambda error: errors.append(error.message))
            users(page, base)
            settings(page, base)
            receiver = Thread(target=server.serve_forever, daemon=True)
            receiver.start()
            try:
                hooks(page, base, env, server)
            finally:
                server.shutdown()
                receiver.join()
            assert not errors, errors
            browser.close()
    print("PASS: CE admin dashboard, users, actions, settings, hooks and access restrictions")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="gitcrab-admin-") as directory:
        exercise(Path(directory), os.environ.copy())
