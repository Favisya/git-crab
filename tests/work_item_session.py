"""Create ordinary browser sessions for the work item acceptance tests."""
import secrets
import subprocess

from playwright.sync_api import expect

import smoke


def password(env, username):
    value=secrets.token_urlsafe(24)
    subprocess.run([smoke.BINARY,"set-password",username],input=value+"\n",text=True,env=env,check=True,capture_output=True)
    return value


def sign_in(page, base, username, value):
    page.goto(base+"/users/sign_in")
    page.get_by_test_id("username-field").fill(username)
    page.get_by_test_id("password-field").fill(value)
    page.get_by_test_id("sign-in-button").click()
    expect(page).to_have_url(base+"/")
