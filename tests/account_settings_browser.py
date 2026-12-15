"""Check account settings with local Chromium, PostgreSQL and a synthetic mailbox."""

import base64
import os
from pathlib import Path
import tempfile
import time
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

import profile_settings_browser as profile
import smoke
from work_item_session import password, sign_in

EMAILS = "/-/profile/emails"
TOKENS = "/-/user_settings/personal_access_tokens"
SESSIONS = "/-/user_settings/active_sessions"
ADDRESS = "secondary@example.invalid"
IMAGE = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aU04AAAAASUVORK5CYII="
)
ROTATE = """mutation rotatePersonalAccessToken($id: PersonalAccessTokenID!, $expiresAt: ISO8601Date) {
    personalAccessTokenRotate(input: {id: $id, expiresAt: $expiresAt}) {token errors}
}"""


def received_address(outbox, path="/profile/emails/confirmation"):
    for _ in range(100):
        if outbox.exists():
            links = [line for line in outbox.read_text().splitlines() if line.startswith("http://") and urlsplit(line).path == path]
            if links:
                return links[0]
        time.sleep(0.05)
    raise AssertionError("Confirmation mail did not arrive")


def check_address_preferences(page, context, browser, base, outbox, alice_password):
    origin = {"Origin": base}
    address = "new-primary@example.invalid"
    settings = base + profile.SETTINGS
    api_user = base + "/api/v4/user"
    old = context.request.get(api_user).json()["email"]

    form = profile.open_form(page, base)
    form.locator("#user_email").fill(address)
    password_input = form.locator("#user_validation_password")
    expect(password_input).to_be_visible()
    password_input.fill("intentionally-wrong")
    assert profile.save(page, form, base)["message"] == "Invalid password"
    assert context.request.get(api_user).json()["email"] == old

    password_input.fill(alice_password)
    assert profile.save(page, form, base)["message"] == "Profile was successfully updated"
    assert context.request.get(api_user).json()["email"] == old
    profile.open_form(page, base)
    expect(page.get_by_text(f"Confirmation pending for {address}.")).to_be_visible()

    link = received_address(outbox, "/users/confirmation")
    page.goto(link)
    expect(page).to_have_url(settings)
    assert context.request.get(api_user).json()["email"] == address
    assert context.request.get(link, max_redirects=0).status == 404
    with browser.new_context() as fresh:
        sign_in(fresh.new_page(), base, address, alice_password)
        assert fresh.request.get(api_user).json()["username"] == "alice"

    form = profile.open_form(page, base)
    form.get_by_label("Commit email").select_option(old)
    assert profile.save(page, form, base)["message"] == "Profile was successfully updated"
    assert context.request.get(api_user).json()["commit_email"] == old
    page.goto(base + "/-/profile/notifications")
    page.get_by_label("Global notification email").select_option(old)
    page.get_by_role("button", name="Save changes").click()
    expect(page.get_by_label("Global notification email")).to_have_value(old)
    assert context.request.get(base + "/api/v4/notification_settings").json()["notification_email"] == old
    form = profile.open_form(page, base)
    form.locator("#user_email").fill(old)
    form.locator("#user_validation_password").fill(alice_password)
    assert profile.save(page, form, base)["message"] == "Profile was successfully updated"
    assert context.request.get(api_user).json()["email"] == old

    addresses = context.request.get(base + "/api/v4/user/emails").json()
    promoted = next(row for row in addresses if row["email"] == address)
    assert promoted["confirmed_at"] is not None
    assert context.request.delete(base + f"/api/v4/user/emails/{promoted['id']}", headers=origin).status == 204


def check_remember(page, browser, base, alice_password):
    with browser.new_context(user_agent="Mozilla/5.0 (Linux) Firefox/145.0") as revoked,         browser.new_context(user_agent="Mozilla/5.0 (Linux) Chrome/145.0") as remembered:
        for device in (revoked, remembered):
            tab = device.new_page()
            tab.goto(base + "/users/sign_in")
            tab.get_by_test_id("username-field").fill("alice")
            tab.get_by_test_id("password-field").fill(alice_password)
            tab.get_by_role("checkbox", name="Remember me").press("Space")
            tab.get_by_test_id("sign-in-button").click()
            expect(tab).to_have_url(base + "/")
            assert any(cookie["name"] == "forge_remember" for cookie in device.cookies())
        remembered.clear_cookies(name="forge_session")
        assert remembered.request.get(base + "/api/v4/user").status == 200
        assert any(cookie["name"] == "forge_session" for cookie in remembered.cookies())

        page.goto(base + SESSIONS)
        device = page.get_by_role("listitem").filter(has_text="Firefox on Linux")
        device.get_by_role("button", name="Revoke").click()
        page.get_by_test_id("revoke-session-modal").get_by_role("button", name="Revoke").click()
        expect(device).to_have_count(0)
        assert revoked.request.get(base + "/api/v4/user").status == 401
        assert remembered.request.get(base + "/api/v4/user").status == 200
        remembered.clear_cookies(name="forge_session")
        assert remembered.request.get(base + "/api/v4/user").status == 401
        assert page.request.get(base + "/api/v4/user").status == 200


def exercise(root, env):
    outbox = root / "mail"
    transport = root / "sendmail"
    transport.write_text('#!/bin/sh\ncat >> "$FORGE_TEST_MAILBOX"\n')
    transport.chmod(0o700)
    env |= {"FORGE_SENDMAIL": str(transport), "FORGE_TEST_MAILBOX": str(outbox)}
    with smoke.cluster(root, env) as dsn:
        env["DATABASE_URL"] = dsn
        for user in ("alice", "peer"):
            smoke.run(smoke.BINARY, "create-user", user, env=env)
        smoke.run(smoke.BINARY, "set-primary-email", "alice", "alice@example.invalid", env=env)
        alice_password = password(env, "alice")
        peer_password = password(env, "peer")
        with smoke.application(root, env) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            external = set()
            viewport = {"width": 1200, "height": 900}
            with profile.session(browser, base, viewport, external) as alice, \
                profile.session(browser, base, viewport, external) as peer, \
                profile.session(browser, base, viewport, external) as second:
                page, peer_page, second_page = alice.new_page(), peer.new_page(), second.new_page()
                sign_in(page, base, "alice", alice_password)
                sign_in(peer_page, base, "peer", peer_password)
                sign_in(second_page, base, "alice", alice_password)
                origin = {"Origin": base}
                owner = alice.request.get(base + "/api/v4/user").json()
                owner_path = base + f"/api/v4/users/{owner['id']}"
                avatar = owner["avatar_url"]

                form = profile.open_form(page, base)
                form.locator("#user_avatar").set_input_files(
                    {"name": "avatar.png", "mimeType": "image/png", "buffer": IMAGE}
                )
                assert profile.save(page, form, base)["avatar_changed"]
                served = peer.request.get(avatar)
                assert served.headers["content-type"] == "image/png" and served.body() == IMAGE
                profile.open_form(second_page, base)
                expect(second_page.get_by_role("button", name="Remove avatar")).to_be_visible()
                form.locator("#user_avatar").set_input_files(
                    {"name": "unsafe.svg", "mimeType": "image/svg+xml", "buffer": b"<svg/>"}
                )
                assert profile.save(page, form, base)["status"] == "error"
                assert peer.request.get(avatar).body() == IMAGE
                page.once("dialog", lambda dialog: dialog.accept())
                page.get_by_role("button", name="Remove avatar").click()
                expect(page).to_have_url(base + profile.SETTINGS)
                expect(page.get_by_role("button", name="Remove avatar")).to_be_hidden()
                assert peer.request.get(avatar).headers["content-type"] == "image/svg+xml"

                page.goto(base + EMAILS)
                page.get_by_test_id("toggle-email-address-field").click()
                page.get_by_test_id("email-address-field").fill(ADDRESS)
                page.get_by_test_id("add-email-address-button").click()
                email_row = page.get_by_test_id("email-row-content")
                expect(email_row).to_contain_text("Unverified")
                addresses = alice.request.get(base + "/api/v4/user/emails").json()
                linked = next(row for row in addresses if row["email"] == ADDRESS)
                assert linked["confirmed_at"] is None
                email_api = base + f"/api/v4/user/emails/{linked['id']}"
                assert peer.request.delete(email_api, headers=origin).status == 404
                denied = alice.request.post(base + profile.SETTINGS, headers=origin | {"Accept": "application/json"},
                                            form={"_method": "put", "user[public_email]": ADDRESS})
                assert denied.json()["status"] == "error"

                link = received_address(outbox)
                assert urlsplit(link).netloc == urlsplit(base).netloc
                assert page.goto(link).status == 200 and urlsplit(page.url).path == EMAILS
                expect(email_row).to_contain_text("Verified")
                assert alice.request.get(link, max_redirects=0).status == 404
                form = profile.open_form(page, base)
                form.locator("#user_public_email").select_option(ADDRESS)
                assert profile.save(page, form, base)["message"] == "Profile was successfully updated"
                assert peer.request.get(owner_path).json()["public_email"] == ADDRESS
                page.goto(base + EMAILS)
                email_row.get_by_test_id("delete-email-link").click()
                expect(email_row).to_have_count(0)
                assert peer.request.get(owner_path).json()["public_email"] in (None, "")

                page.goto(base + TOKENS)
                page.get_by_role("link", name="Generate legacy token").click()
                page.get_by_label("Token name").fill("Browser release client")
                page.get_by_label("read_api", exact=True).check()
                page.get_by_role("button", name="Generate token").click()
                token_input = page.get_by_label("Copy this token before leaving this page.")
                expect(token_input).to_be_visible()
                original = token_input.input_value()

                def use_token(secret, expected):
                    result = peer.request.get(base + "/api/v4/user", headers={"PRIVATE-TOKEN": secret})
                    assert result.status == expected

                use_token(original, 200)
                page.get_by_role("link", name="Back to personal access tokens").click()
                token_row = page.get_by_role("row").filter(has_text="Browser release client")
                expect(token_row).to_be_visible()
                assert token_row.get_by_role("cell").nth(4).get_attribute("title") == "127.0.0.1"
                token_list = alice.request.get(base + "/api/v4/personal_access_tokens").json()
                token_id = next(item["id"] for item in token_list if item["name"] == "Browser release client")
                forbidden = peer.request.post(base + "/api/graphql", headers=origin, data={
                    "query": ROTATE,
                    "variables": {"id": f"gid://gitlab/PersonalAccessToken/{token_id}"},
                }).json()
                assert forbidden.get("errors")
                page.once("dialog", lambda dialog: dialog.accept())
                token_row.get_by_role("button", name="Rotate").click()
                expect(token_input).to_be_visible()
                rotated = token_input.input_value()
                assert rotated != original
                use_token(original, 401)
                use_token(rotated, 200)
                page.once("dialog", lambda dialog: dialog.accept())
                token_row.get_by_role("button", name="Revoke").click()
                expect(token_row).to_have_count(0)
                use_token(rotated, 401)

                page.goto(base + SESSIONS)
                expect(page.get_by_text("Chrome on Linux", exact=True)).to_have_count(2)
                expect(page.get_by_text("Last accessed on")).to_be_visible()
                page.get_by_role("button", name="Revoke").click()
                page.get_by_test_id("revoke-session-modal").get_by_role("button", name="Revoke").click()
                expect(page.get_by_role("button", name="Revoke")).to_have_count(0)
                assert second.request.get(base + "/api/v4/user").status == 401
                assert peer.request.get(base + "/api/v4/user").status == 200

                check_address_preferences(page, alice, browser, base, outbox, alice_password)
                check_remember(page, browser, base, alice_password)
            assert not external, external
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-account-settings-") as directory:
        exercise(Path(directory), os.environ.copy())
    print("PASS: avatar, primary and secondary email, notification and commit addresses, PAT rotation and remember-me revocation")
