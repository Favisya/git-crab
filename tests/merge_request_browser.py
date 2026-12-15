"""Exercise project-local MR URLs, the two-step form, tabs, scopes and actual patch streams."""
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import quote, urlencode, urljoin
from urllib.request import Request, urlopen

from playwright.sync_api import expect, sync_playwright

import smoke


def exercise(root):
    env = os.environ | {
        "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": str(root / "gitconfig"),
        "GIT_AUTHOR_NAME": "Reviewer", "GIT_COMMITTER_NAME": "Reviewer",
        "GIT_AUTHOR_EMAIL": "review@local.invalid", "GIT_COMMITTER_EMAIL": "review@local.invalid",
    }
    with smoke.cluster(root, env) as db:
        env["DATABASE_URL"] = db
        tokens = {user: smoke.run(smoke.BINARY, "create-user", user, env=env).stdout.decode().strip()
                  for user in ("owner", "reviewer", "outsider")}
        auth = {u: smoke.auth(u, token) for u, token in tokens.items()}
        with smoke.application(root, env) as base:
            def api(path, method="GET", data=None, status=200):
                actual, raw = smoke.api(base, path, auth["owner"], method, data)
                assert actual == status, (path, actual, raw[:140])
                return json.loads(raw) if raw else None

            group = api("/api/v4/groups", "POST", {"name":"parent","path":"parent"}, 201)
            sub = api("/api/v4/groups", "POST", {"name":"child","path":"child","parent_id":group["id"]}, 201)
            project = api("/api/v4/projects", "POST", {"name":"reviews","namespace_id":sub["id"],"initialize_with_readme":True}, 201)
            api_root = "/api/v4/projects/" + str(project["id"])
            project_path = "/parent/child/reviews"
            review_path = project_path + "/-/merge_requests"
            url = base + review_path
            checkout = root / "git"
            smoke.git(env,"clone",project["http_url_to_repo"],str(checkout),credentials=auth["owner"])
            branch = "feature/update-docs"
            smoke.git(env,"switch","-c",branch,cwd=checkout)
            (checkout / "one.txt").write_text("a real browser review\n")
            (checkout / "sample.bin").write_bytes(bytes([0,1,0,2,3]))
            smoke.git(env,"add","one.txt","sample.bin",cwd=checkout)
            smoke.git(env,"commit","-m","Describe how to configure",cwd=checkout)
            smoke.git(env,"push","origin",branch,cwd=checkout,credentials=auth["owner"])
            commit = smoke.git(env,"rev-parse","HEAD",cwd=checkout).stdout.strip().decode()
            reviewer = api("/api/v4/users?username=reviewer")[0]
            api(api_root+"/members","POST",{"user_id":reviewer["id"],"access_level":30},201)
            def form(path, fields):
                request = Request(base + api_root + path, data=urlencode(fields).encode(),
                                  headers={"Authorization": auth["owner"], "Content-Type": "application/x-www-form-urlencoded"})
                with urlopen(request) as response:
                    assert response.status == 201
                    return json.load(response)
            milestone = form("/milestones", {"title":"Launch","description":"Milestone from the QA client"})
            form("/labels", {"name":"UX","color":"#AABBDD"})
            with sync_playwright() as p:
                browser=p.chromium.launch(executable_path=env.get("CHROMIUM","chromium"))
                page=browser.new_page(http_credentials={"username":"owner","password":tokens["owner"]},locale="en-US")
                errors=[]
                page.on("pageerror", lambda error: errors.append(str(error)))
                assert page.goto(url).status==200
                page.get_by_test_id("new-merge-request-button").click()
                source = page.locator('[data-qa-compare-side="source"]')
                source.click()
                choice = source.locator("..")
                choice.get_by_role("searchbox").fill("update-docs")
                choice.get_by_role("button",name=branch,exact=True).click()
                page.get_by_test_id("compare-branches-button").click()
                page.get_by_test_id("issuable-form-title-field").fill("Review documentation")
                page.get_by_test_id("issuable-form-description-field").fill("Describe the **setup** in plain English.")
                page.get_by_test_id("assign-to-me-link").click()
                page.get_by_role("button",name="Select reviewer",exact=True).click()
                page.get_by_role("button",name="reviewer",exact=True).click()
                selector = page.get_by_test_id("issuable-milestone-dropdown")
                selector.get_by_role("button",name="Select milestone").click()
                selector.get_by_role("button",name="Launch").click()
                page.get_by_test_id("issuable-label-dropdown").click()
                page.get_by_role("button",name="UX",exact=True).click()
                page.get_by_test_id("issuable-create-button").click()
                page.wait_for_url(url + "/1")
                page.get_by_test_id("title-content").wait_for()
                for name in ["notes-tab","commits-tab","diffs-tab"]:
                    expect(page.get_by_test_id(name)).to_be_visible()
                assert page.get_by_test_id("title-content").inner_text()=="Review documentation"
                expect(page.get_by_test_id("description-content")).to_have_text("Describe the setup in plain English.")
                expect(page.get_by_test_id("description-content").locator("strong")).to_have_text("setup")
                assert page.get_by_test_id("description-content").locator("strong").inner_text()=="setup"
                assert "owner" in page.get_by_test_id("assignee-block-container").inner_text()
                reviewer_box = page.get_by_test_id("reviewer-block-container")
                reviewer_box.get_by_text("reviewer",exact=True).wait_for()
                reviewer_box.get_by_role("button",name="Change reviewer").click()
                reviewer_box.get_by_role("button",name="None",exact=True).click()
                reviewer_box.get_by_role("button",name="assign yourself").wait_for()
                page.get_by_test_id("add-reaction-button").click()
                page.get_by_role("searchbox",name="Search emoji").fill("heart")
                page.get_by_role("button",name="heart",exact=True).click()
                page.get_by_role("button",name="heart (1)").wait_for()
                assert page.get_by_test_id("milestone-link").inner_text()=="Launch"
                assert page.get_by_test_id("selected-label-content").inner_text()=="UX"
                field = page.get_by_test_id("comment-field")
                frame = field.locator("..")
                field.fill("Checked on Chromium")
                field.evaluate("(el)=>el.setSelectionRange(11,19)")
                field.press("Control+b")
                assert field.input_value()=="Checked on **Chromium**"
                frame.get_by_role("button",name="Preview",exact=True).click()
                frame.locator(".work-preview strong",has_text="Chromium").wait_for()
                frame.get_by_role("button",name="Continue editing").click()
                field.evaluate("(el)=>el.setSelectionRange(el.value.length,el.value.length)")
                frame.get_by_test_id("file-upload-field").set_input_files({
                    "name":"example.txt", "mimeType":"text/plain", "buffer":b"MR attachment\n"
                })
                expect(field).to_have_value(re.compile(r"/uploads/"))
                page.get_by_role("button",name="Comment",exact=True).click()
                note = page.get_by_test_id("noteable-note-container")
                note.locator("strong",has_text="Chromium").wait_for()
                attachment = note.get_by_role("link",name="example.txt").get_attribute("href")
                assert "/-/project/"+str(project["id"])+"/uploads/" in attachment
                download = urljoin(base,attachment)
                response = page.request.get(download, headers={"Authorization": auth["owner"]})
                assert response.status == 200 and response.body() == b"MR attachment\n"
                assert page.request.get(download, headers={"Authorization": auth["outsider"]}).status == 404
                discussion_root = api_root + "/merge_requests/1/discussions"
                assert api(discussion_root)[0]["individual_note"]
                page.get_by_role("combobox", name="Comment type").select_option("thread")
                page.get_by_test_id("comment-field").fill("Please review the example")
                page.get_by_role("button",name="Start thread",exact=True).click()
                page.get_by_text("Please review the example",exact=True).wait_for()
                assert any(not group["individual_note"] for group in api(discussion_root))
                page.get_by_role("link",name="Commits 1",exact=True).click()
                page.get_by_role("link",name="Describe how to configure",exact=True).wait_for()
                page.get_by_role("link",name="Changes 2",exact=True).click()
                page.get_by_text("+a real browser review",exact=False).wait_for()
                edit = page.get_by_test_id("edit-title-button")
                assert edit.get_attribute("href").endswith("/1/edit")
                edit.click()
                page.wait_for_url(url+"/1/edit")
                page.get_by_role("heading",name="Edit merge request !1").wait_for()
                assert page.get_by_test_id("issuable-form-title-field").input_value()=="Review documentation"
                page.get_by_test_id("issuable-form-description-field").fill("**Updated** branch documentation.")
                api(api_root+"/labels","POST",{"name":"Concurrent","color":"#445566"},201)
                api(api_root+"/merge_requests/1","PUT",{"add_labels":"Concurrent"})
                page.get_by_test_id("issuable-save-button").click()
                page.wait_for_url(url+"/1")
                page.get_by_test_id("description-content").locator("strong",has_text="Updated").wait_for()
                assert set(api(api_root+"/merge_requests/1")["labels"])=={"UX","Concurrent"}
                page.get_by_test_id("mr-code-dropdown").get_by_test_id("base-dropdown-toggle").click()
                assert page.get_by_test_id("download-email-patches-menu-item").get_attribute("href").endswith("/1.patch")
                assert page.get_by_test_id("download-plain-diff-menu-item").get_attribute("href").endswith("/1.diff")
                assert not errors, errors
                browser.close()
            mr=api(api_root+"/merge_requests/1")
            assert mr["web_url"]==url+"/1" and mr["sha"]==commit and mr["prepared_at"] and mr["milestone"]["id"]==milestone["id"]
            updated=api(api_root+"/merge_requests/1","PUT",{"title":"Renamed proposal"})
            assert updated["updated_at"]>mr["updated_at"]
            status, diff = smoke.api(base, review_path+"/1.diff",auth["owner"])
            base_sha = smoke.git(env,"rev-parse","HEAD^",cwd=checkout).stdout.strip().decode()
            expected_diff = smoke.git(env,"diff","--full-index",base_sha,commit,"--",cwd=checkout).stdout
            assert status==200 and diff==expected_diff and b"Binary files " in diff
            status, patch = smoke.api(base, review_path+"/1.patch",auth["owner"])
            expected_patch = smoke.git(env,"format-patch","--stdout","--binary","--signature=GitLab",
                                       base_sha+".."+commit,"--",cwd=checkout).stdout
            assert status==200 and patch==expected_patch and b"GIT binary patch" in patch
            for suffix in ["/1","/1.diff","/1.patch","/1/commits","/1/edit","/new",""]:
                assert smoke.api(base,review_path+suffix,auth["outsider"])[0]==404
            assert smoke.api(base,review_path+"/2",auth["owner"])[0]==404
            native="/api/projects/"+quote("parent/child",safe="")+"/reviews/reviews/"
            item=api(native+"1")["review"]
            assert api(native+item["id"])["review"]==item
            print("PASS: canonical nested MR creation, labels/assignee/milestone, integrated Chromium tabs, comment, exact patch/diff SHA, UUID aliases and ACLs")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-mr-ui-") as tmp:
        exercise(Path(tmp))
