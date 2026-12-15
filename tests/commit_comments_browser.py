"""Post and read Markdown commit notes from owner, signed visitor and anonymous Chromium contexts."""
import os
from pathlib import Path
import tempfile

import requests
from playwright.sync_api import expect, sync_playwright

import smoke


def exercise(root):
    env = os.environ.copy()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"] = db
        tokens = {name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip()
                  for name in ("owner","visitor")}
        with smoke.application(root,env) as base, sync_playwright() as pw:
            owner = {"PRIVATE-TOKEN":tokens["owner"]}
            result = requests.post(base + "/api/v4/projects",headers=owner,json={
                "name":"commit-notes","visibility":"public","initialize_with_readme":True,
            },timeout=10)
            result.raise_for_status()
            project = result.json()
            api = base + "/api/v4/projects/" + str(project["id"]) + "/repository"
            requests.post(api + "/files/lines.txt", headers=owner, json={
                "branch":"main","content":"one\ntwo\n","commit_message":"Add two lines",
            },timeout=10).raise_for_status()
            commit = requests.get(api + "/commits/main",headers=owner,timeout=10).json()
            url = project["web_url"] + "/-/commit/" + commit["id"]
            browser = pw.chromium.launch(executable_path=env["CHROMIUM"])
            try:
                for user, body in [("owner","First **bold** comment"),("visitor","Another comment")]:
                    with browser.new_context(locale="en-US",extra_http_headers={"Authorization":smoke.auth(user,tokens[user])}) as context:
                        tab = context.new_page()
                        tab.goto(url)
                        form = tab.locator("#commit-note-form")
                        expect(form).to_be_visible()
                        if user == "owner":
                            tab.get_by_role("button",name="Comment on new line 2",exact=True).click()
                            expect(form.locator("#commit-note-position")).to_contain_text("lines.txt:2")
                        tab.locator("#commit-note-body").fill(body)
                        form.get_by_test_id("reply-comment-button").click()
                        expect(tab.locator("#commit-notes")).to_contain_text(user)
                        expect(tab.locator("#commit-note-body")).to_have_value("")
                tab = browser.new_page(locale="en-US")
                tab.goto(url)
                notes = tab.locator("#commit-notes")
                expect(notes.locator("article")).to_have_count(2)
                expect(notes.locator("strong")).to_have_text("bold")
                expect(notes.get_by_role("link",name="lines.txt:2")).to_have_attribute("href",project["web_url"].replace(base,"") + "/-/blob/" + commit["id"] + "/lines.txt#L2")
                expect(tab.locator("#commit-note-form")).to_be_hidden()
                records = requests.get(api + "/commits/" + commit["id"] + "/comments",timeout=10).json()
                assert [(note["note"],note["line"],note["line_type"]) for note in records] == [
                    ("First **bold** comment",2,"new"),("Another comment",None,None)]
            finally:
                browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-commit-composer-") as directory:
        exercise(Path(directory))
    print("PASS: inline and general commit comments, authenticated nonmember, Markdown, anonymous read and persistence")
