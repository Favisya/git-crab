"""Compare GitLab user status wire behavior and home status controls on disposable accounts."""
import argparse
import json
import os
import re
from pathlib import Path
import secrets
import subprocess
import tempfile
import urllib.error
import urllib.request
from datetime import datetime, timezone

from playwright.sync_api import expect, sync_playwright

import smoke


def check(base, username, token, password, dsn=None, peer_password=None):
    def request(path, method="GET", body=None, anonymous=False):
        headers = {"Content-Type":"application/json"}
        if not anonymous:
            headers["PRIVATE-TOKEN"] = token
        req = urllib.request.Request(base+"/api/v4"+path, method=method, headers=headers,
                                     data=json.dumps(body).encode() if body is not None else None)
        try:
            with urllib.request.urlopen(req, timeout=15) as response:
                data = response.read()
                return response.status, json.loads(data) if data else None
        except urllib.error.HTTPError as error:
            return error.code, json.loads(error.read())

    def set_status(body, method="PUT"):
        code, result = request("/user/status", method, body)
        assert code == 200,(code,result)
        return result

    blank = {"emoji":None,"message":None,"message_html":"","availability":None,"clear_status_at":None}
    assert set_status({}) is None
    assert request("/user/status") == (200,blank)
    user = request("/user")[1]
    assert request("/users/"+str(user["id"])+"/status",anonymous=True) == (200,blank)
    until = datetime.now(timezone.utc)
    status = set_status({"message":"Hello & <world> :coffee:", "availability":"busy","clear_status_after":"3_hours"})
    assert status["emoji"] == "speech_balloon" and status["availability"] == "busy"
    assert status["message_html"] == 'Hello &amp; &lt;world&gt; <gl-emoji title="hot beverage" data-name="coffee" data-unicode-version="6.0">☕</gl-emoji>'
    expires = datetime.fromisoformat(status["clear_status_at"])
    assert abs((expires-until).total_seconds()-3*3600)<90
    assert request("/users/"+username+"/status",anonymous=True) == (200,status)
    patched = set_status({"emoji":"smirk"},"PATCH")
    assert patched == status | {"emoji":"smirk","availability":"not_set"}
    assert set_status({},"PATCH") is None
    assert request("/user/status") == (200,patched)
    assert set_status({"message":"Next"},"PATCH") == patched | {"emoji":"speech_balloon","message":"Next","message_html":"Next"}
    assert set_status({"clear_status_after":"1_day"},"PATCH") is None
    assert request("/user/status")[1] == blank
    for name in ("thumbs_up","+1","grinning_face",":coffee:"):
        assert set_status({"emoji":name}) == blank | {"emoji":name,"availability":"not_set"}
    assert set_status({"availability":"busy"}) == blank | {"availability":"busy","emoji":"speech_balloon"}
    assert set_status({"message":'a:coffee:b 😃 x\n& <tag> "q"'})["message_html"] == (
        'a:coffee:b <gl-emoji title="grinning face with big eyes" data-name="smiley" data-unicode-version="6.0">😃</gl-emoji> x&#x000A;&amp; &lt;tag&gt; "q"')
    for fields in ({"emoji":"invalid-emoji"},{"message":"x"*101},{"message":"test","clear_status_after":"never"}):
        assert request("/user/status","PUT",fields)[0]==400
    if dsn:
        set_status({"message":"expiring","clear_status_after":"30_minutes"})
        subprocess.run(["psql","-Xq",dsn,"-v","ON_ERROR_STOP=1","-c",
                        "UPDATE user_statuses SET clear_status_at=now()-interval '1 second'"],
                       check=True,stdout=subprocess.DEVNULL)
        assert request("/user/status")[1]==blank
        assert set_status({"emoji":"coffee"},"PATCH")["message"] is None
    set_status({})
    with sync_playwright() as pw:
        browser=pw.chromium.launch(executable_path=os.environ.get("CHROMIUM"))
        def sign_in(name, secret):
            page = browser.new_context(locale="en-US").new_page()
            page.goto(base + "/users/sign_in")
            page.get_by_test_id("username-field").fill(name)
            page.get_by_test_id("password-field").fill(secret)
            page.get_by_test_id("sign-in-button").click()
            page.wait_for_url(base + "/")
            return page

        profile_settings = base + "/-/user_settings/profile"
        message = "Reviewing the release"
        page = sign_in(username, password)
        page.goto(profile_settings)
        form = page.get_by_test_id("form-ready")
        form.get_by_role("textbox", name="Status message").fill(message)
        busy = form.get_by_role("checkbox", name="Set yourself as busy")
        busy.press("Space")
        expect(busy).to_be_checked()
        form.locator("#clear-status-after-value-listbox").press("Enter")
        page.get_by_role("option", name=re.compile("30 min", re.I)).click()
        form.locator("#user_bio").fill("Profile status verification")
        submitted_at = datetime.now(timezone.utc)
        with page.expect_response(lambda response: response.url == profile_settings and response.request.method == "POST") as result:
            form.get_by_role("button", name="Update profile settings").press("Enter")
        assert result.value.json()["message"] == "Profile was successfully updated"
        saved = request("/user/status")[1]
        assert saved["message"] == message and saved["availability"] == "busy"
        elapsed = (datetime.fromisoformat(saved["clear_status_at"]) - submitted_at).total_seconds()
        assert 1795 <= elapsed <= 1810, elapsed

        owner = sign_in(username, password)
        owner.goto(profile_settings)
        expect(owner.get_by_role("textbox", name="Status message")).to_have_value(message)
        expect(owner.locator("#user_bio")).to_have_value("Profile status verification")

        def multipart_status(fields):
            return owner.request.post(
                profile_settings,
                headers={"Origin": base, "Accept": "application/json"},
                multipart={"_method": "put", **fields},
            ).json()

        status_fields = {
            "user[status][message]": message,
            "user[status][emoji]": saved["emoji"],
            "user[status][availability]": "busy",
        }
        assert multipart_status(status_fields)["message"] == "Profile was successfully updated"
        assert request("/user/status")[1] == saved
        invalid = multipart_status({
            **status_fields,
            "user[status][message]": "x" * 101,
            "user[bio]": "This update should roll back",
        })
        assert invalid["status"] == "error"
        assert request("/user/status")[1] == saved
        assert multipart_status({
            **status_fields,
            "user[status][message]": "This update should roll back",
            "user[name]": "",
        })["status"] == "error"
        assert request("/user/status")[1] == saved
        owner.reload()
        expect(owner.locator("#user_bio")).to_have_value("Profile status verification")
        if peer_password:
            peer = sign_in("statuspeer", peer_password)
            peer.goto(user["web_url"])
            profile_status = peer.get_by_test_id("user-profile-header").locator(".cover-status")
            expect(profile_status).to_contain_text(message)
            peer_path = f"{base}/api/v4/users/{user['id']}/status"
            assert peer.request.get(peer_path).json() == saved

            expiry = "UPDATE user_statuses SET clear_status_at=now()-interval '1 second' WHERE username='statususer'"
            subprocess.run(
                ["psql", "-Xq", dsn, "-v", "ON_ERROR_STOP=1", "-c", expiry],
                check=True,
                stdout=subprocess.DEVNULL,
            )
            owner.reload()
            expect(owner.get_by_role("textbox", name="Status message")).to_have_value("")
            peer.reload()
            expect(profile_status).to_have_count(0)
            assert peer.request.get(peer_path).json() == blank
            assert request("/user/status")[1] == blank
            set_status({"message": message, "clear_status_after": "30_minutes"})

        assert request("/user/status")[1]["clear_status_at"] is not None
        assert multipart_status({
            **status_fields, "user[status][clear_status_after]": "",
        })["message"] == "Profile was successfully updated"
        assert request("/user/status")[1]["clear_status_at"] is None
        owner.reload()
        form = owner.get_by_test_id("form-ready")
        form.get_by_role("button", name="Clear status", exact=True).press("Enter")
        busy = form.get_by_role("checkbox", name="Set yourself as busy")
        if busy.is_checked():
            busy.press("Space")
        expect(busy).not_to_be_checked()
        with owner.expect_response(lambda response: response.url == profile_settings and response.request.method == "POST") as result:
            form.get_by_role("button", name="Update profile settings").press("Enter")
        if result.value.status == 302:
            expect(owner.get_by_text("Profile was successfully updated", exact=True)).to_be_visible()
        else:
            assert result.value.json()["message"] == "Profile was successfully updated"
        assert request("/user/status")[1] == blank

        owner.goto(base + "/dashboard/projects")
        owner.get_by_test_id("user-menu-toggle").click()
        item = owner.get_by_test_id("status-item")
        expect(item).to_contain_text("Set status")
        item.click()
        menu_status = owner.get_by_role("dialog", name="Set a status")
        menu_status.get_by_role("textbox", name="Status message").fill(message)
        with owner.expect_response(
            lambda response: response.url == base + "/api/v4/user/status"
            and response.request.method == "PATCH"
        ) as update:
            menu_status.get_by_role("button", name="Set status", exact=True).click()
        # CE immediately reloads the document on success. Read the stored status independently.
        assert update.value.ok
        expect(menu_status).not_to_be_visible()
        assert request("/user/status")[1]["message"] == message

        owner.goto(profile_settings)
        owner.get_by_test_id("user-menu-toggle").click()
        expect(item).to_contain_text("Edit status")
        item.click()
        expect(menu_status.get_by_role("textbox", name="Status message")).to_have_value(message)

        owner.goto(base + "/dashboard/home")
        owner.get_by_test_id("status-emoji-badge").click()
        dialog = owner.get_by_role("dialog", name="Set a status")
        dialog.get_by_role("button",name="Remove status",exact=True).click()
        expect(dialog).not_to_be_visible()
        assert request("/user/status")[1]==blank
        browser.close()
    print("PASS: status REST reads, replace/partial mutation, emoji HTML, expiry, validation, public lookup, persistent Chromium modal save and removal")


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--disposable-account",type=Path,help="JSON with base, username, token and password of a dedicated test user")
    args=parser.parse_args()
    if args.disposable_account:
        fixture=json.loads(args.disposable_account.read_text())
        check(**{name:fixture[name] for name in ("base","username","token","password")})
    else:
        with tempfile.TemporaryDirectory(prefix="forge-status-") as work:
            root=Path(work);env=os.environ.copy()
            with smoke.cluster(root,env) as dsn:
                env["DATABASE_URL"]=dsn;username="statususer";password=secrets.token_urlsafe(28)
                token=smoke.run(smoke.BINARY,"create-user",username,env=env).stdout.decode().strip()
                subprocess.run([smoke.BINARY,"set-password",username],input=password+"\n",text=True,env=env,check=True,stdout=subprocess.DEVNULL)
                peer_password = secrets.token_urlsafe(28)
                smoke.run(smoke.BINARY, "create-user", "statuspeer", env=env)
                subprocess.run(
                    [smoke.BINARY, "set-password", "statuspeer"],
                    input=peer_password + "\n",
                    text=True,
                    env=env,
                    check=True,
                    stdout=subprocess.DEVNULL,
                )
                with smoke.application(root,env) as base:
                    check(base, username, token, password, dsn, peer_password)
