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
                tab=browser.new_page(locale="en-US",timezone_id="UTC");tab.goto(base+"/users/sign_in")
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
            errors=[]
            owner.on("pageerror",lambda error:errors.append(str(error)))
            def member_row():
                return owner.get_by_role("row").filter(has_text="@visitor")
            def invite(role):
                owner.get_by_role("button",name="Invite members",exact=True).click()
                dialog=owner.get_by_role("dialog",name="Invite members")
                dialog.get_by_test_id("members-token-select-input").fill("visitor")
                dialog.get_by_role("option",name="visitor").first.click()
                dialog.get_by_role("combobox",name="Role Guest").click()
                dialog.get_by_role("option",name=role).click()
                dialog.get_by_role("button",name="Grant temporary access").click()
                dialog.get_by_test_id("gl-datepicker-input").fill(future)
                dialog.get_by_role("heading").first.click()
                with owner.expect_response(lambda r:r.request.method=="POST" and r.url.endswith("/invitations")) as invited:
                    dialog.get_by_test_id("invite-modal-submit").click()
                assert invited.value.status==201
                row=member_row()
                expect(row.get_by_role("button",name=role,exact=True)).to_be_visible(timeout=12000)
                expect(row.get_by_role("textbox",name="Enter date")).to_have_value(future)
            def clear_expiration():
                with owner.expect_response(lambda r:r.request.method=="PUT" and "/-/members/" in r.url) as saved:
                    member_row().get_by_role("button",name="Clear date").click()
                assert saved.value.status==204
                expect(member_row().get_by_role("textbox",name="Enter date")).to_have_value("")
            def remove():
                member_row().get_by_role("button",name="More actions").click()
                owner.get_by_text("Remove member",exact=True).filter(visible=True).click()
                with owner.expect_navigation():
                    owner.get_by_test_id("remove-member-button").click()
            owner.goto(root_url+"/-/group_members")
            expect(owner.locator("body")).to_have_attribute("data-page","groups:group_members:index")
            invite("Developer")
            owner.goto(root_url)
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
            members=project.web_url+"/-/project_members"
            visitor.goto(members)
            expect(visitor.get_by_role("button",name="Invite members",exact=True)).to_have_count(0)
            expect(visitor.get_by_role("row").filter(has_text="@visitor")).to_contain_text("Inherited from")
            owner.goto(members)
            expect(owner.locator("body")).to_have_attribute("data-page","projects:project_members:index")
            expect(member_row()).to_contain_text("Inherited from")
            owner.get_by_test_id("directMembers-tab-title").click()
            expect(member_row()).to_have_count(0)
            # Direct grants may only increase effective access, matching the API.
            invite("Maintainer")
            clear_expiration()
            direct=next(m for m in project.members.list() if m.username=="visitor")
            assert direct.access_level==40 and direct.expires_at is None
            assert project.members_all.get(direct.id).access_level==40
            remove()
            assert project.members_all.get(direct.id).expires_at==future
            expect(member_row()).to_contain_text("Inherited from")
            owner.goto(root_url+"/-/group_members")
            clear_expiration()
            member_row().get_by_role("button",name="Developer",exact=True).click()
            drawer=owner.get_by_test_id("role-details-drawer")
            drawer.get_by_role("combobox").click()
            owner.get_by_role("option",name="Reporter").first.click()
            with owner.expect_response(lambda r:r.request.method=="PUT" and "/-/members/group/" in r.url) as updated:
                drawer.get_by_role("button",name="Update role").click()
            assert updated.value.status==204
            assert updated.value.request.post_data_json["access_level"]==20
            expect(drawer.get_by_text("Role was successfully updated.",exact=True)).to_be_visible()
            drawer.get_by_role("button",name="Close drawer").click()
            owner.reload()
            expect(member_row().get_by_role("button",name="Reporter",exact=True)).to_be_visible()
            assert project.members_all.get(direct.id).access_level==20
            remove()
            expect(member_row()).to_have_count(0)
            assert not errors, errors
            assert visitor.goto(project.web_url).status==404
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred,check=False).returncode
            browser.close()
    print("PASS: Chromium group/subgroup/project creation, inherited role, nested browser navigation, role change and revocation confirmed by Git")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-group-browser-") as d: exercise(Path(d),os.environ.copy())
