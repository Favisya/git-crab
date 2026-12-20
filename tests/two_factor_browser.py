"""Exercise the CE OTP form, recovery codes and session-bound confirmation dialogs."""

import base64
import hmac
import os
from pathlib import Path
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import password, sign_in


def current_code(key):
    counter = int(time.time() // 30).to_bytes(8, "big")
    digest = hmac.digest(base64.b32decode(key.replace(" ", "")), counter, "sha1")
    offset = digest[-1] & 15
    value = int.from_bytes(digest[offset:offset+4], "big") & 0x7fffffff
    return f"{value % 1000000:06d}"


def save_codes(page):
    codes = page.get_by_test_id("code-content")
    expect(codes).to_have_count(10)
    values = set(codes.all_text_contents())
    assert len(values) == 10
    with page.expect_download() as download:
        page.get_by_role("link", name="Download codes").click()
    assert values == set(download.value.path().read_text().split())
    page.get_by_test_id("proceed-button").click()
    expect(page.get_by_role("heading", name="Manage authentication")).to_be_visible()
    return values


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        smoke.run(smoke.BINARY, "create-user", "alice", env=env)
        smoke.run(smoke.BINARY, "set-primary-email", "alice", "alice@example.test", env=env)
        secret = password(env, "alice")
        with smoke.application(root, env) as base, sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            page = browser.new_page()
            sign_in(page, base, "alice", secret)
            page.goto(base + "/-/profile/two_factor_auth")
            expect(page.locator("body")).to_have_attribute("data-page", "profiles:two_factor_auths:show")
            page.get_by_test_id("register-otp-authenticator-button").click()
            key = page.locator("code.two-factor-secret")
            expect(key).to_be_visible()
            page.get_by_test_id("current-password-field").fill(secret)
            page.get_by_test_id("pin-code-field").fill(current_code(key.inner_text()))
            page.get_by_test_id("register-2fa-app-button").click()
            old_codes = save_codes(page)

            def confirm(label):
                page.get_by_role("button", name=label, exact=True).click()
                dialog = page.get_by_role("dialog")
                dialog.get_by_label("Current password", exact=True).fill(secret)
                dialog.get_by_test_id("2fa-action-primary").click()

            confirm("Regenerate recovery codes")
            assert old_codes.isdisjoint(save_codes(page))
            confirm("Disable 2FA")
            expect(page.get_by_test_id("register-otp-authenticator-button")).to_be_visible()
            expect(page.get_by_role("button", name="Disable 2FA")).to_have_count(0)
            browser.close()
    print("PASS: CE authenticator enrollment, recovery code download, regeneration and disable")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-otp-") as directory:
        exercise(Path(directory), os.environ.copy())
