"""Exercise recovery through the browser and a temporary sendmail-compatible mailbox."""
import concurrent.futures
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

import smoke
from work_item_session import sign_in


def test(root, env):
    mailbox = root / "mail"
    mailer = root / "local-sendmail"
    mailer.write_text("#!/bin/sh\numask 077\ncat > \"$FORGE_TEST_MAIL.tmp\" && mv \"$FORGE_TEST_MAIL.tmp\" \"$FORGE_TEST_MAIL\"\n")
    mailer.chmod(0o700)
    env |= {"FORGE_SENDMAIL": str(mailer), "FORGE_TEST_MAIL": str(mailbox)}
    with smoke.cluster(root, env) as dsn:
        env["DATABASE_URL"] = dsn
        original = secrets.token_urlsafe(24)
        changed = secrets.token_urlsafe(24)
        smoke.run(smoke.BINARY, "create-user", "alice", env=env)
        smoke.run(smoke.BINARY, "set-primary-email", "alice", "alice@example.test", env=env)
        subprocess.run([smoke.BINARY, "set-password", "alice"], input=original + "\n",
                       text=True, env=env, check=True, capture_output=True)
        with smoke.application(root, env) as base, sync_playwright() as driver:
            b = driver.chromium.launch(executable_path=env["CHROMIUM"])
            old = b.new_context()
            second_device = b.new_context(is_mobile=True, has_touch=True, viewport={"width": 390, "height": 844})
            signed_in_devices = (old, second_device)
            for device in signed_in_devices:
                sign_in(device.new_page(), base, "alice", original)
                assert device.request.get(base + "/api/v4/user").json()["username"] == "alice"
            ctx = b.new_context()
            page = ctx.new_page()
            page.goto(base + "/users/sign_in")
            page.get_by_text("Forgot your password?").click()
            expect(page.locator("body")).to_have_attribute("data-page", "passwords:new")
            expect(page.get_by_label("Email")).to_be_focused()
            page.get_by_label("Email").fill("missing@example.test")
            page.get_by_role("button", name="Reset password").click()
            unknown_message = page.get_by_role("status").inner_text()
            assert not mailbox.exists()
            page.get_by_label("Email").fill("alice@example.test")
            page.get_by_role("button", name="Reset password").click()
            expect(page.get_by_role("status")).to_have_text(unknown_message)
            for _ in range(60):
                if mailbox.exists():
                    break
                time.sleep(.1)
            received = mailbox.read_text()
            link = re.search(re.escape(base) + r"/users/password/edit\?reset_password_token=[a-f0-9]{64}", received).group()
            assert "To: alice@example.test" in received
            token = link.split("=")[-1]
            assert ctx.request.post(base + "/users/password", form={"user[email]": "alice@example.test"}).status == 403
            page.goto(link)
            expect(page.locator("body")).to_have_attribute("data-page", "passwords:edit")
            expect(page.get_by_test_id("sign-in-tab")).to_have_text("Change your password")
            page.get_by_test_id("password-field").fill(changed)
            page.get_by_test_id("password-confirmation-field").fill("does not match")
            page.get_by_test_id("change-password-button").click()
            expect(page.get_by_role("alert")).to_be_visible()
            page.get_by_test_id("password-field").fill(changed)
            page.get_by_test_id("password-confirmation-field").fill(changed)
            page.get_by_test_id("change-password-button").click()
            page.wait_for_url(base + "/users/sign_in")
            for device in signed_in_devices:
                assert device.request.get(base + "/api/v4/user").status == 401
            replay = {"_method":"put", "user[reset_password_token]": token,
                      "user[password]": secrets.token_urlsafe(24), "user[password_confirmation]": changed}
            assert ctx.request.post(base+"/users/password", form=replay, headers={"Origin":base}).status == 422
            page.get_by_test_id("username-field").fill("alice@example.test")
            page.get_by_test_id("password-field").fill(changed)
            page.get_by_test_id("sign-in-button").click()
            page.wait_for_url(base + "/")
            assert ctx.request.get(base + "/api/v4/user").json()["username"] == "alice"
            mailbox.unlink()
            def next_reset():
                assert ctx.request.post(base + "/users/password", form={"user[email]":"alice@example.test"}, headers={"Origin":base}).status == 200
                for _ in range(60):
                    if mailbox.exists(): break
                    time.sleep(.1)
                return re.search(r"reset_password_token=([a-f0-9]{64})",mailbox.read_text())[1]
            expired = next_reset()
            smoke.run("psql",dsn,"-c","UPDATE account_password_resets SET requested_at=now()-interval '3 days'",env=env)
            replay |= {"user[reset_password_token]":expired,"user[password]":changed}
            assert ctx.request.post(base+"/users/password", form=replay, headers={"Origin":base}).status == 422
            mailbox.unlink()
            token = next_reset()
            from urllib import parse, request, error
            def consume(i):
                retry_pwd = changed + str(i)
                fields = replay | {"user[reset_password_token]": token,"user[password]":retry_pwd,"user[password_confirmation]":retry_pwd}
                req = request.Request(base + "/users/password",parse.urlencode(fields).encode(),headers={"Origin":base})
                try: return request.urlopen(req).status
                except error.HTTPError as exc: return exc.code
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                assert sorted(pool.map(consume,range(2))) == [200,422]
            b.close()
    print("PASS: primary email recovery, mail link, same-origin posts, validation, expiry, session revocation and atomic one-time redemption")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-password-recovery-") as folder:
        test(Path(folder), os.environ.copy())
