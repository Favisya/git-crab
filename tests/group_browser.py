"""Administer a subgroup from Chromium; verify members' live Git and browser access."""
from pathlib import Path
import os
import secrets
import subprocess
import tempfile
import gitlab
from playwright.sync_api import expect, sync_playwright
import smoke


def exercise(root, env):
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ["owner","visitor"]}
        future=smoke.run("psql","-XAtq",db,"-c","SELECT (statement_timestamp() AT TIME ZONE 'UTC')::date+3",env=env).stdout.decode().strip()
        with smoke.application(root,env) as base, sync_playwright() as driver:
            browser=driver.chromium.launch(executable_path=os.environ["CHROMIUM"])
            def page(user):
                password=secrets.token_urlsafe(24)
                subprocess.run([smoke.BINARY,"set-password",user],input=password+"\n",text=True,check=True,env=env,stdout=subprocess.DEVNULL)
                tab=browser.new_page(locale="en-US");tab.goto(base+"/users/sign_in")
                tab.get_by_test_id("username-field").fill(user);tab.get_by_test_id("password-field").fill(password)
                tab.get_by_test_id("sign-in-button").click();tab.wait_for_url(base+"/");return tab
            owner=page("owner");owner.goto(base+"/dashboard/groups")
            owner.get_by_test_id("new-group-button").click()
            owner.get_by_test_id("panel-link").filter(has_text="Create group").click()
            owner.get_by_test_id("group-name-field").fill("Research")
            owner.get_by_test_id("group-path-field").fill("research")
            owner.get_by_test_id("create-group-button").click()
            owner.get_by_role("heading",name="Research",exact=True).wait_for()
            root_url=owner.url
            owner.get_by_label("Username").fill("visitor")
            owner.get_by_label("Group role").select_option("30")
            owner.locator("#add-group-member").get_by_label("Access expiration (UTC)").fill(future)
            owner.get_by_role("button",name="Add to group").click()
            owner.locator("#group-members").get_by_text("Until "+future+" (UTC)",exact=True).wait_for()
            owner.get_by_text("visitor · Writer",exact=True).wait_for()
            owner.get_by_role("link",name="Create subgroup").click()
            owner.get_by_test_id("group-name-field").fill("Tools")
            owner.get_by_test_id("group-path-field").fill("tools")
            owner.get_by_test_id("create-group-button").click()
            owner.get_by_role("heading",name="Research / Tools",exact=True).wait_for()
            subgroup_url=owner.url
            owner.get_by_role("link",name="Create project in group").click()
            owner.get_by_test_id("project-name").fill("Runner")
            owner.get_by_test_id("project-path").focus()
            expect(owner.get_by_test_id("project-path")).to_have_value("runner")
            owner.get_by_test_id("project-create-button").click()
            owner.get_by_test_id("file-name-link").filter(has_text="README.md").wait_for()
            assert owner.url.endswith("/research/tools/runner")
            visitor=page("visitor")
            visitor.goto(subgroup_url)
            visitor.get_by_role("heading",name="Research / Tools",exact=True).wait_for()
            assert visitor.get_by_role("link",name="Create project in group").is_hidden()
            visitor.get_by_role("link",name="Runner",exact=True).click()
            visitor.get_by_test_id("file-name-link").filter(has_text="README.md").click()
            visitor.get_by_test_id("simple-blob-viewer-button").click()
            visitor.locator("main code[data-testid=content]").filter(has_text="# Runner").wait_for()
            visitor.goto(base+"/research/tools/runner/-/work_items")
            visitor.get_by_role("link",name="New item",exact=True).first.wait_for()
            visitor.goto(base+"/research/tools/runner?view=settings")
            visitor.get_by_role("heading",name="Protected branches").wait_for()
            assert visitor.get_by_role("button",name="Protect",exact=True).is_hidden()
            admin=gitlab.Gitlab(base,private_token=tokens["owner"])
            project=admin.projects.get("research/tools/runner")
            cred=smoke.auth("visitor",tokens["visitor"])
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred).stdout
            owner.goto(project.web_url+"?view=settings")
            form=owner.locator("#member-form")
            form.get_by_label("User").fill("visitor")
            form.get_by_label("Permissions").select_option("reader")
            form.get_by_label("Access expiration (UTC)").fill(future)
            form.get_by_role("button",name="Save permissions").click()
            project_row=owner.locator("#member-list li").filter(has_text="visitor · Writer")
            project_row.get_by_role("button",name="Edit access").click()
            assert form.get_by_label("Permissions").input_value()=="reader" and form.get_by_label("Access expiration (UTC)").input_value()==future
            form.get_by_label("Access expiration (UTC)").fill("")
            with owner.expect_response(lambda r:r.request.method=="PUT" and r.url.endswith("/members/visitor")) as saved:
                form.get_by_role("button",name="Save permissions").click()
            assert saved.value.status==204
            direct=next(m for m in project.members.list() if m.username=="visitor")
            assert direct.access_level==20 and direct.expires_at is None
            assert project.members_all.get(direct.id).expires_at==future
            project_row.get_by_role("button",name="Remove",exact=True).click()
            project_row.get_by_role("button",name="Edit access").wait_for(state="detached")
            owner.goto(root_url)
            row=owner.locator("#group-members li").filter(has_text="visitor · Writer")
            row.get_by_role("button",name="Edit access").click()
            assert row.get_by_label("Access expiration (UTC)").input_value()==future
            row.get_by_label("Access expiration (UTC)").fill("")
            row.get_by_label("Direct role").select_option("20")
            row.get_by_role("button",name="Save role").click()
            row=owner.locator("#group-members li").filter(has_text="visitor · Reader")
            row.get_by_role("button",name="Edit access").click()
            assert row.get_by_label("Access expiration (UTC)").input_value()==""
            row.get_by_role("button",name="Remove from group").click()
            row.wait_for(state="detached")
            assert visitor.goto(project.web_url).status==404
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred,check=False).returncode
            browser.close()
    print("PASS: Chromium group/subgroup/project creation, inherited role, nested browser navigation, role change and revocation confirmed by Git")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-group-browser-") as d: exercise(Path(d),os.environ.copy())
