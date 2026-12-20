"""Verify the CE OAuth prompt, the two decisions and registered redirect validation."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import tempfile
from threading import Thread
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


class Callback(BaseHTTPRequestHandler):
    def log_message(self, *args):
        # The query string contains the authorization code.
        pass

    def do_GET(self):
        if urlsplit(self.path).path != "/oauth/callback":
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(b"Callback")


def exercise(root, callback_origin):
    env = os.environ.copy()
    callback = callback_origin + "/oauth/callback"
    with smoke.cluster(root, env) as db:
        env["DATABASE_URL"] = db
        token = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
        smoke.run(smoke.BINARY, "grant-instance-admin", "owner", env=env)
        secret = password(env, "owner")
        with smoke.application(root, env) as base, sync_playwright() as driver:
            status, data = smoke.api(base, "/api/v4/applications", smoke.auth("owner", token), "POST", {
                "name": "Demo & Co", "redirect_uri": callback, "scopes": "read_user", "confidential": True,
            })
            assert status == 201
            request = {"client_id": json.loads(data)["application_id"], "redirect_uri": callback,
                       "response_type": "code", "scope": "read_user", "state": "consent"}
            prompt = base + "/oauth/authorize"
            with driver.chromium.launch(executable_path=env.get("CHROMIUM")) as browser:
                page = browser.new_page()
                sign_in(page, base, "owner", secret)
                invalid = request | {"redirect_uri": callback + "/wrong"}
                assert page.request.get(prompt, params=invalid).status == 400
                assert page.request.post(
                    prompt, headers={"Origin": base}, form=invalid | {"decision": "authorize"}
                ).status == 400
                assert page.request.post(
                    prompt, headers={"Origin": callback_origin}, form=request | {"decision": "authorize"}
                ).status == 403
                for accept in (False, True):
                    response = page.goto(prompt + "?" + urlencode(request))
                    assert response.status == 200
                    policy = response.headers["content-security-policy"]
                    assert f"form-action 'self' {callback_origin};" in policy
                    expect(page.get_by_role("main")).to_contain_text("You are an administrator")
                    expect(page.get_by_role("main")).to_contain_text("Read your personal information")
                    page.mouse.move(400, 250)
                    button = page.get_by_test_id("authorization-button")
                    expect(button).to_have_text("Authorize Demo & Co")
                    with page.expect_response(lambda r: r.request.method == "POST" and r.url == prompt) as decision:
                        (button if accept else page.get_by_role("button", name="Cancel", exact=True)).click()
                    assert decision.value.status == 302
                    page.wait_for_url(callback + "?**")
                    expect(page.get_by_text("Callback", exact=True)).to_be_visible()
                    result = parse_qs(urlsplit(page.url).query)
                    assert result["state"] == ["consent"]
                    if accept:
                        assert result["code"] and "error" not in result
                    else:
                        assert result["error"] == ["access_denied"] and "code" not in result


if __name__ == "__main__":
    # Playwright route handlers intercept the first request of a redirect chain only.
    with (
        tempfile.TemporaryDirectory(prefix="oauth-consent-") as directory,
        ThreadingHTTPServer(("127.0.0.1", 0), Callback) as callback,
    ):
        thread = Thread(target=callback.serve_forever, daemon=True)
        thread.start()
        try:
            exercise(Path(directory), f"http://localhost:{callback.server_port}")
        finally:
            callback.shutdown()
            thread.join()
    print("PASS: CE OAuth prompt, cancellation, approval and redirect validation")
