"""Create and inspect real Git branches and tags using their canonical browser pages.

With SHELL_ACCOUNT and SHELL_PROJECT, perform the same workflow on a disposable
project in GitLab CE. Otherwise start a private Forge instance with a clean PostgreSQL DB.
"""
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import urllib.error
import urllib.request
from urllib.parse import quote
import gzip
import re
import requests
from playwright.sync_api import expect, sync_playwright

import smoke


def verify_asset_delivery(base):
    styles = Path(__file__).resolve().parents[1] / "web/ce_styles.html"
    url = base + re.search(r'/assets/application-[a-f0-9]+\.css', styles.read_text())[0]
    identity = requests.get(url, headers={"Accept-Encoding": "identity"}, timeout=5)
    identity.raise_for_status()
    assert "Content-Encoding" not in identity.headers
    with requests.get(url, headers={"Accept-Encoding": "gzip"}, stream=True, timeout=5) as compressed:
        compressed.raise_for_status()
        assert compressed.headers["Content-Encoding"] == "gzip"
        assert compressed.headers["Vary"] == "Accept-Encoding"
        assert compressed.headers["X-Content-Type-Options"] == "nosniff"
        assert compressed.headers["Cache-Control"] == "public, max-age=31536000, immutable"
        encoded = compressed.raw.read()
        etag = compressed.headers["ETag"]
    assert gzip.decompress(encoded) == identity.content
    assert len(encoded) < len(identity.content) / 2
    assert etag != identity.headers["ETag"]
    for encoding, expected in (("br, gzip;q=0, *;q=1", 200), ("gzip", 304)):
        response = requests.get(url, headers={"Accept-Encoding": encoding, "If-None-Match": "W/" + etag}, timeout=5)
        assert response.status_code == expected
        if expected == 304:
            assert response.content == b""
        else:
            assert "Content-Encoding" not in response.headers


def workflow(browser, base, project, account, *, upstream_components=False):
    git_url=base+"/"+project+".git"
    auth=smoke.auth(account["username"],account["token"])
    api="/api/v4/projects/"+quote(project,safe="")+"/repository/"
    nonce=secrets.token_hex(4)
    branch="topic/Mix+Fix-"+nonce
    tag="release-"+nonce
    root=base+"/"+project+"/-/"
    ctx=browser.new_context(viewport={"width":1440,"height":900})
    page=ctx.new_page()
    if upstream_components:
        verify_asset_delivery(base)
    def remote(ref):
        cmd=smoke.git(os.environ.copy(),"ls-remote",git_url,ref,credentials=auth)
        return cmd.stdout.decode().split()
    try:
        page.goto(base+"/users/sign_in")
        page.get_by_test_id("username-field").fill(account["username"])
        page.get_by_test_id("password-field").fill(account["password"])
        page.get_by_test_id("sign-in-button").click()
        page.wait_for_url(lambda u:"/users/sign_in" not in u)
        page.goto(root+"branches")
        if upstream_components:
            expect(page.get_by_role("tab", name="Overview")).to_have_class(re.compile(r"\bgl-tab-nav-item-active\b"))
            expect(page.get_by_test_id("crud-body").get_by_test_id("branch-link").first).to_be_visible()
            page.get_by_role("tab", name="Stale").click()
            expect(page.get_by_role("heading", name="No branches to show")).to_be_visible()
            for route in ("branches/all", "tags"):
                page.goto(root+route+"?search=missing-"+nonce)
                expect(page.get_by_role("heading", name="No results found")).to_be_visible()
                expect(page.get_by_test_id("empty-state-description")).to_have_text("Edit your search and try again.")
            page.goto(root+"branches")
        page.get_by_role("link",name="New branch",exact=True).click()
        page.get_by_label("Branch name",exact=True).fill(branch)
        page.get_by_role("button",name="Create branch",exact=True).click()
        page.wait_for_url(lambda u:"/-/tree/" in u)
        assert remote("refs/heads/"+branch)[0] == remote("HEAD")[0]
        page.goto(root+"branches/all")
        search = page.get_by_role("searchbox",name="Filter by branch name")
        search.fill(branch)
        search.press("Enter")
        target=page.get_by_test_id("branch-link").filter(has_text=branch)
        expect(target).to_be_visible()
        expect(page.get_by_test_id("branch-link")).to_have_count(1)
        if upstream_components:
            graph = page.get_by_role("button", name="0 commits behind main, 0 commits ahead")
            expect(graph).to_be_visible()
            graph.focus()
            expect(graph).to_be_focused()
            page.set_viewport_size({"width":390,"height":844})
            expect(graph).to_be_hidden()
            page.set_viewport_size({"width":1440,"height":900})
        page.goto(root+"tags")
        page.get_by_test_id("new-tag-button").click()
        if upstream_components:
            picker = page.locator("#new-tag-form")
            picker.get_by_test_id("base-dropdown-toggle").click()
            query = page.get_by_role("combobox",name="Search by Git revision")
            query.fill(branch)
            picker.get_by_role("option").filter(has_text=branch).click()
            expect(picker.get_by_test_id("selected-ref-form-field")).to_have_value("refs/heads/"+branch)
        page.get_by_test_id("tag-name-field").fill(tag)
        page.get_by_test_id("tag-message-field").fill("Browser ref parity "+nonce)
        page.get_by_test_id("create-tag-button").click()
        page.wait_for_url(lambda u:"/-/tags/"+tag in u)
        expect(page.get_by_test_id("tag-message-content")).to_contain_text("Browser ref parity "+nonce)
        assert remote("refs/tags/"+tag+"^{}")[0] == remote("HEAD")[0]
        page.goto(root+"tags")
        if upstream_components:
            expect(page.get_by_test_id("page-heading")).to_have_text("Tags")
        expect(page.get_by_role("link",name=tag,exact=True)).to_be_visible()
        if upstream_components:
            search = page.get_by_role("searchbox", name="Filter by tag name")
            search.fill(tag)
            search.press("Enter")
            page.wait_for_url(lambda u: "search="+tag in u)
            expect(page.get_by_role("link",name=tag,exact=True)).to_be_visible()
            tag_row = page.get_by_test_id("tag-row").filter(has_text=tag)
            tag_row.get_by_role("button", name="Delete tag").click()
            dialog = page.get_by_role("dialog",name="Delete tag?")
            expect(dialog).to_contain_text(tag)
            dialog.get_by_role("button",name="Cancel").click()
            expect(dialog).to_be_hidden()
            assert remote("refs/tags/"+tag)
            tag_row.get_by_role("button", name="Delete tag").click()
            dialog.get_by_test_id("delete-tag-confirmation-button").click()
            expect(page.get_by_role("heading", name="No matching results")).to_be_visible()
            page.goto(root+"tags")
            expect(page.get_by_test_id("tags-empty-state")).to_be_visible()
            assert not remote("refs/tags/"+tag)
            page.goto(root+"branches/all")
            branch_row = page.get_by_test_id("branch-container").filter(has_text=branch)
            branch_row.get_by_role("button",name="More actions").click()
            expect(branch_row.get_by_test_id("compare-branch-button")).to_be_visible()
            branch_row.get_by_test_id("delete-branch-button").click()
            dialog = page.get_by_role("dialog",name="Delete branch?")
            expect(dialog).to_contain_text(branch)
            dialog.get_by_test_id("delete-branch-confirmation-button").click()
            expect(page.get_by_test_id("branch-link")).to_have_count(1)
            assert not remote("refs/heads/"+branch)
    finally:
        ctx.close()
        for kind,ref in (("branches",branch),("tags",tag)):
            req=urllib.request.Request(base+api+kind+"/"+quote(ref,safe=""),headers={"PRIVATE-TOKEN":account["token"]},method="DELETE")
            try:
                with urllib.request.urlopen(req) as reply: assert reply.status==204
            except urllib.error.HTTPError as err:
                if err.code!=404: raise
            assert not remote("refs/"+("heads" if kind=="branches" else "tags")+"/"+ref)



def isolated(browser, root, env):
    with smoke.cluster(root,env) as dsn:
        env=env|{"DATABASE_URL":dsn}
        token=smoke.run(smoke.BINARY,"create-user","refowner",env=env).stdout.decode().strip()
        owner=smoke.auth("refowner",token)
        password=secrets.token_urlsafe(24)
        subprocess.run([smoke.BINARY,"set-password","refowner"],env=env,input=password+"\n",text=True,check=True,capture_output=True)
        with smoke.application(root,env) as base:
            status,raw=smoke.api(base,"/api/v4/projects",owner,"POST",{"name":"ref-pages","initialize_with_readme":True,"visibility":"private"})
            assert status==201,(status,raw)
            project=json.loads(raw)
            status,_=smoke.api(base,"/refowner/ref-pages/-/tags")
            assert status in (401,404),status
            workflow(browser,base,"refowner/ref-pages",{"username":"refowner","password":password,"token":token}, upstream_components=True)
            internal="/api/projects/refowner/ref-pages/repository/branch-list"
            state=smoke.api(base,internal+"?state=overview",owner)
            assert state[0]==200 and json.loads(state[1])["groups"][0]["state"]=="active",state
            assert smoke.api(base,internal+"?state=stale",owner)[0]==200
            assert smoke.api(base,internal+"?state=bad",owner)[0]==400
            assert smoke.api(base,internal+"?page=0",owner)[0]==400
            assert smoke.api(base,"/refowner/ref-pages/-/branches/bad",owner)[0]==404
            assert smoke.api(base,"/refowner/ref-pages/-/tags/no-such-tag",owner)[0]==404
            # Recheck source integrity and access checks after creating and deleting through API/browser.
            assert smoke.api(base,"/api/v4/projects/"+str(project["id"])+"/repository/tags",owner)[1].strip()==b"[]"


if __name__=="__main__":
    with sync_playwright() as driver:
        browser=driver.chromium.launch(executable_path=os.environ.get("CHROMIUM"))
        if "SHELL_ACCOUNT" in os.environ:
            account=json.loads(Path(os.environ["SHELL_ACCOUNT"]).read_text())
            workflow(browser,account["base"].rstrip("/"),os.environ["SHELL_PROJECT"],account)
        else:
            with tempfile.TemporaryDirectory(prefix="forge-ref-pages-") as d:
                isolated(browser,Path(d),os.environ.copy())
        browser.close()
    print("PASS canonical branch and tag browser pages and real Git refs")
