"""A visitor can request an account; activation requires a real operator decision."""
import os
from pathlib import Path
import secrets
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke


def verify(root, env):
    with smoke.cluster(root,env) as dsn:
        env |= {"DATABASE_URL":dsn}
        pwd=secrets.token_urlsafe(22)
        with smoke.application(root,env) as base, sync_playwright() as driver:
            browser=driver.chromium.launch(executable_path=env["CHROMIUM"])
            page=browser.new_page()
            page.goto(base+"/users/sign_in")
            page.get_by_test_id("register-link").click()
            page.wait_for_url(base+"/users/sign_up")
            expect(page.locator("body")).to_have_attribute("data-page","registrations:new")
            expect(page.get_by_test_id("new-user-password-field")).to_have_attribute("type","password")
            fields={"first-name":"Alice","last-name":"Example","username":"alice","email":"alice@example.test","password":pwd}
            for key,val in fields.items():page.get_by_test_id(f"new-user-{key}-field").fill(val)
            expect(page.get_by_text("Username is available.",exact=True)).to_be_visible()
            page.get_by_role("button",name="Reveal password").click()
            expect(page.get_by_test_id("new-user-password-field")).to_have_attribute("type","text")
            page.get_by_role("button",name="Hide password").click()
            page.get_by_test_id("new-user-register-button").click()
            expect(page.get_by_role("status")).to_contain_text("awaiting approval")
            assert [cookie["name"] for cookie in page.context.cookies()] == ["forge_login_form"]
            assert b"alice\talice@example.test" in smoke.run(smoke.BINARY,"list-registrations",env=env).stdout
            assert page.request.get(base+"/users/ALICE/exists").json()=={"exists":True}
            page.goto(base+"/users/sign_up?invite_email=invite%40example.test")
            expect(page.get_by_test_id("invite-email")).to_have_text("invite@example.test")
            expect(page.get_by_test_id("new-user-email-field")).to_have_count(0)
            def login(secret):
                page.goto(base+"/users/sign_in")
                page.get_by_test_id("username-field").fill("alice@example.test")
                page.get_by_test_id("password-field").fill(secret)
                page.get_by_test_id("sign-in-button").click()
            login("wrong password")
            expect(page.get_by_role("alert")).to_have_text("Invalid login or password.")
            login(pwd)
            expect(page.get_by_role("status")).to_contain_text("pending approval")
            assert [cookie["name"] for cookie in page.context.cookies()] == ["forge_login_form"]
            assert page.request.get(base+"/api/v4/user").status==401
            smoke.run(smoke.BINARY,"approve-registration","alice",env=env)
            assert smoke.run(smoke.BINARY,"approve-registration","alice",env=env,check=False).returncode!=0
            login(pwd)
            page.wait_for_url(base+"/")
            profile=page.request.get(base+"/api/v4/user").json()
            assert (profile["username"],profile["name"],profile["email"])==("alice","Alice Example","alice@example.test")
            public=page.request.get(base+"/api/v4/users/"+str(profile["id"])).json()
            assert public["name"]=="Alice Example" and "email" not in public
            found=page.request.get(base+"/api/v4/users",params={"search":"Example"}).json()
            assert [(row["username"],row["name"]) for row in found]==[("alice","Alice Example")]
            assert "email" not in found[0]
            signup_context=browser.new_context()
            request=signup_context.request
            form={"new_user["+key+"]":val for key,val in {"username":"alice","email":"other@example.test","first_name":"New","last_name":"Person","password":pwd}.items()}
            assert request.post(base+"/users",form=form).status==403
            assert request.post(base+"/users",form=form,headers={"Origin":base}).status==422
            form["new_user[username]"]="bob"
            assert request.post(base+"/users",form=form,headers={"Origin":base}).status==200
            smoke.run(smoke.BINARY,"reject-registration","bob",env=env)
            assert smoke.run(smoke.BINARY,"list-registrations",env=env).stdout==b""
            guest=signup_context.new_page()
            guest.goto(base+"/users/sign_in")
            token=guest.locator('meta[name="csrf-token"]').get_attribute("content")
            assert token
            rejected=request.post(base+"/users/sign_in", form={"authenticity_token":token,"user[login]":"bob","user[password]":pwd},headers={"Origin":base})
            assert rejected.status==422 and "Invalid login or password." in rejected.text()
            browser.close()
        with smoke.application(root,env|{"FORGE_SIGNUP_ENABLED":"false"}) as base:
            from urllib.request import urlopen
            html=urlopen(base+"/users/sign_in").read()
            assert b'data-testid="register-link"' not in html
            assert smoke.api(base,"/users/sign_up",{})[0]==404
            assert smoke.api(base,"/users/alice/exists",{})[0]==404
    print("PASS: registration through Chromium, pending-login policy, duplicate address/name handling, approval/rejection and closed registration")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-signup-") as path:verify(Path(path),os.environ.copy())
