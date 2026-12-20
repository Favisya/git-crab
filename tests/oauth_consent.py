"""Verify the CE OAuth prompt, the two decisions and registered redirect validation."""
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


def exercise(root):
    env = os.environ.copy()
    callback = "http://127.0.0.1:39101/oauth/callback"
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
            prompt = base + "/oauth/authorize?"
            with driver.chromium.launch(executable_path=env.get("CHROMIUM")) as browser:
                page = browser.new_page()
                page.route(callback + "**", lambda r: r.fulfill(status=200, body="Callback"))
                sign_in(page, base, "owner", secret)
                assert page.request.get(prompt + urlencode(request | {"redirect_uri": callback + "/wrong"})).status == 400
                for accept in (False, True):
                    response = page.goto(prompt + urlencode(request))
                    assert response.status == 200
                    policy = response.headers["content-security-policy"]
                    assert "form-action 'self' http://127.0.0.1:39101;" in policy
                    expect(page.get_by_role("main")).to_contain_text("You are an administrator")
                    expect(page.get_by_role("main")).to_contain_text("Read your personal information")
                    page.mouse.move(400, 250)
                    button = page.get_by_test_id("authorization-button")
                    expect(button).to_have_text("Authorize Demo & Co")
                    (button if accept else page.get_by_role("button", name="Cancel", exact=True)).click()
                    page.wait_for_url(callback + "**")
                    result = parse_qs(urlsplit(page.url).query)
                    assert result["state"] == ["consent"]
                    if accept:
                        assert result["code"] and "error" not in result
                    else:
                        assert result["error"] == ["access_denied"] and "code" not in result


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="oauth-consent-") as directory:
        exercise(Path(directory))
    print("PASS: CE OAuth prompt, cancellation, approval and redirect validation")
