"""Exercise the CE chat identity screens with a real, project-scoped Mattermost grant."""
import json
import os
from pathlib import Path
import secrets
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


ACCOUNTS = "/-/user_settings/integration_accounts"


def exercise(base, env, driver, auth):
    status, raw = smoke.api(base, "/api/v4/projects", auth, "POST", {
        "name": "private-chat", "visibility": "private", "initialize_with_readme": True,
    })
    assert status == 201
    route = f"{base}/api/v4/projects/{json.loads(raw)['id']}/integrations/"
    token = secrets.token_hex(16)
    chat = driver.request.new_context()
    assert chat.put(route + "mattermost-slash-commands", headers={"Authorization": auth},
                    form={"token": token}).status == 200

    def challenge():
        reply = chat.post(route + "mattermost_slash_commands/trigger", form={
            "token": token, "team_id": "test-team", "channel_id": "test-channel",
            "response_url": "http://127.0.0.1:9/synthetic-return", "team_domain": "synthetic",
            "user_id": "test-user", "user_name": "reviewer", "command": "/forge", "text": "help",
        })
        assert reply.status == 200
        link = reply.json()["text"].split("](", 1)[1].split(")", 1)[0]
        assert link.startswith(base + ACCOUNTS + "/new?token=")
        return link

    browser = driver.chromium.launch(executable_path=env.get("CHROMIUM", "/usr/bin/chromium"))
    try:
        page = browser.new_page(locale="en-US")
        sign_in(page, base, "owner", password(env, "owner"))
        page.goto(base + "/-/user_settings/profile")
        page.get_by_test_id("super-sidebar").get_by_role("link", name="Integration accounts").click()
        expect(page).to_have_url(base + ACCOUNTS)
        empty = page.get_by_text("You do not have any connected integration accounts.")
        expect(empty).to_be_visible()

        leaks = []
        page.on("request", lambda request: leaks.append("?token=" in request.headers.get("referer", "")))
        declined = challenge()
        page.goto(declined)
        for text in ("reviewer", "synthetic", "owner/private-chat", "manual deployments", "CI jobs"):
            expect(page.locator(".gl-card-body")).to_contain_text(text)
        page.get_by_role("button", name="Deny", exact=True).click()
        expect(empty).to_be_visible()
        assert page.request.get(declined).status == 404

        approved = challenge()
        page.goto(approved)
        form = {"token": approved.split("?token=")[1], "authenticity_token": "invalid"}
        assert page.request.post(base + ACCOUNTS, headers={"Origin": base}, form=form).status == 403
        page.get_by_test_id("authorize-button").click()
        row = page.get_by_role("row").filter(has_text="reviewer")
        expect(row).to_contain_text("owner/private-chat")
        expect(row).to_contain_text("synthetic")
        assert page.request.get(approved).status == 404
        assert leaks and not any(leaks)

        row.get_by_role("button", name="Remove").click()
        dialog = page.get_by_role("dialog")
        expect(dialog).to_contain_text("Are you sure you want to remove this nickname?")
        dialog.get_by_role("button", name="Remove", exact=True).click()
        expect(empty).to_be_visible()
        page.reload()
        expect(empty).to_be_visible()
    finally:
        browser.close()
        chat.dispose()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-chat-") as tmp:
        root, env = Path(tmp), os.environ.copy()
        env.pop("FORGE_PUBLIC_URL", None)
        with smoke.cluster(root, env) as db:
            env["DATABASE_URL"] = db
            pat = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
            with smoke.application(root, env) as base, sync_playwright() as driver:
                exercise(base, env, driver, smoke.auth("owner", pat))
    print("PASS integration account consent, denial, single-use challenges and revocation")
