"""Follow issue and release authors to real account profiles with a separate reader."""
import json
import os
from pathlib import Path
import tempfile
from urllib import request
from xml.etree import ElementTree
from playwright.sync_api import expect, sync_playwright
import smoke


def exercise(root,env):
    with smoke.cluster(root,env) as dsn:
        env=env|{"DATABASE_URL":dsn}
        users={name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip() for name in ("alice","reader")}
        creds={name:smoke.auth(name,token) for name,token in users.items()}
        with smoke.application(root,env) as base:
            def call(path,user="alice",method="GET",data=None,expected=200):
                code,raw=smoke.api(base,path,creds.get(user),method,data)
                assert code==expected,(path,code,expected)
                return json.loads(raw) if raw else None
            author=call("/api/v4/user")
            reader=call("/api/v4/user","reader")
            assert author["state"]=="active" and author["locked"] is False
            assert author["avatar_url"].startswith(base+"/") and author["avatar_url"]!=reader["avatar_url"]
            with request.urlopen(author["avatar_url"]) as response:
                assert response.headers.get_content_type()=="image/svg+xml"
                assert "A" in list(ElementTree.fromstring(response.read()).itertext())
            profile="/api/v4/users/"+str(author["id"])
            assert call(profile,"reader")==author
            call(profile,None,expected=401)
            call("/api/v4/users/999999",expected=404)
            p=call("/api/v4/projects",method="POST",data={"name":"handbook","initialize_with_readme":True},expected=201)
            call("/api/projects/alice/handbook/members/reader",method="PUT",data={"role":"reader"},expected=204)
            scope="/api/v4/projects/"+str(p["id"])
            issue=call(scope+"/issues",method="POST",data={"title":"Check proposal","assignee_id":reader["id"]},expected=201)
            release=call(scope+"/releases",method="POST",data={"tag_name":"v1","ref":"main","name":"First"},expected=201)
            assert issue["author"]==release["author"]==author and issue["assignee"]==reader
            call(scope+"/issues/"+str(issue["iid"]),"reader","PUT",{"state_event":"close"},403)
            closed=call(scope+"/issues/"+str(issue["iid"]),method="PUT",data={"state_event":"close"})
            assert closed["closed_by"]==author
            with sync_playwright() as driver:
                browser=driver.chromium.launch(executable_path=env.get("CHROMIUM"))
                page=browser.new_page(http_credentials={"username":"reader","password":users["reader"]})
                for url, selector in [(issue["web_url"],"#issue-status"),(p["web_url"]+"?release=v1","#release-meta")]:
                    page.goto(url)
                    page.locator(selector).get_by_role("link",name="alice").click()
                    expect(page).to_have_url(author["web_url"])
                    expect(page.locator("#profile-username")).to_have_text("@alice")
                    page.wait_for_function("document.querySelector('#profile-avatar').naturalWidth === 80")
                page.goto(base+"/?profile=me")
                expect(page.locator("#profile-username")).to_have_text("@reader")
                browser.close()
    print("PASS: real user profiles, issue author/assignee/closer and release author, browser links and account visibility")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-profiles-") as directory:
        exercise(Path(directory),os.environ.copy())
