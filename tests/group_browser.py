"""Administer a subgroup from Chromium; verify members' live Git and browser access."""
from pathlib import Path
import os
import secrets
import subprocess
import tempfile
import gitlab
from playwright.sync_api import sync_playwright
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
            owner.get_by_label("Имя пользователя").fill("visitor")
            owner.get_by_label("Роль в группе").select_option("30")
            owner.locator("#add-group-member").get_by_label("Доступ до (UTC)").fill(future)
            owner.get_by_role("button",name="Добавить в группу").click()
            owner.locator("#group-members").get_by_text("До "+future+" (UTC)",exact=True).wait_for()
            owner.get_by_text("visitor · Запись",exact=True).wait_for()
            owner.get_by_role("button",name="Создать подгруппу").click()
            owner.get_by_label("Название подгруппы").fill("Tools")
            owner.get_by_label("Адрес подгруппы").fill("tools")
            owner.get_by_role("button",name="Сохранить подгруппу").click()
            owner.get_by_role("heading",name="Research / Tools",exact=True).wait_for()
            subgroup_url=owner.url
            owner.get_by_role("button",name="Создать проект в группе").click()
            owner.get_by_label("Название проекта в группе").fill("Runner")
            owner.get_by_label("Адрес проекта",exact=True).fill("runner")
            owner.get_by_role("button",name="Сохранить проект").click()
            owner.get_by_role("link",name="README.md").wait_for()
            assert owner.url.endswith("/research/tools/runner")
            visitor=page("visitor")
            visitor.goto(subgroup_url)
            visitor.get_by_role("heading",name="Research / Tools",exact=True).wait_for()
            assert visitor.get_by_role("button",name="Создать проект в группе").is_hidden()
            visitor.get_by_role("link",name="Runner",exact=True).click()
            visitor.get_by_role("link",name="README.md").click()
            visitor.get_by_text("# Runner",exact=True).wait_for()
            visitor.goto(base+"/research/tools/runner/-/work_items")
            visitor.locator("#issue-new").wait_for()
            visitor.goto(base+"/research/tools/runner?view=settings")
            visitor.get_by_role("heading",name="Защищённые ветки").wait_for()
            assert visitor.get_by_role("button",name="Защитить",exact=True).is_hidden()
            admin=gitlab.Gitlab(base,private_token=tokens["owner"])
            project=admin.projects.get("research/tools/runner")
            cred=smoke.auth("visitor",tokens["visitor"])
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred).stdout
            owner.goto(project.web_url+"?view=settings")
            form=owner.locator("#member-form")
            form.get_by_label("Пользователь").fill("visitor")
            form.get_by_label("Права").select_option("reader")
            form.get_by_label("Доступ до (UTC)").fill(future)
            form.get_by_role("button",name="Сохранить права").click()
            project_row=owner.locator("#member-list li").filter(has_text="visitor · Запись")
            project_row.get_by_role("button",name="Изменить доступ").click()
            assert form.get_by_label("Права").input_value()=="reader" and form.get_by_label("Доступ до (UTC)").input_value()==future
            form.get_by_label("Доступ до (UTC)").fill("")
            with owner.expect_response(lambda r:r.request.method=="PUT" and r.url.endswith("/members/visitor")) as saved:
                form.get_by_role("button",name="Сохранить права").click()
            assert saved.value.status==204
            direct=next(m for m in project.members.list() if m.username=="visitor")
            assert direct.access_level==20 and direct.expires_at is None
            assert project.members_all.get(direct.id).expires_at==future
            project_row.get_by_role("button",name="Удалить",exact=True).click()
            project_row.get_by_role("button",name="Изменить доступ").wait_for(state="detached")
            owner.goto(root_url)
            row=owner.locator("#group-members li").filter(has_text="visitor · Запись")
            row.get_by_role("button",name="Изменить доступ").click()
            assert row.get_by_label("Доступ до (UTC)").input_value()==future
            row.get_by_label("Доступ до (UTC)").fill("")
            row.get_by_label("Прямая роль").select_option("20")
            row.get_by_role("button",name="Сохранить роль").click()
            row=owner.locator("#group-members li").filter(has_text="visitor · Чтение")
            row.get_by_role("button",name="Изменить доступ").click()
            assert row.get_by_label("Доступ до (UTC)").input_value()==""
            row.get_by_role("button",name="Удалить из группы").click()
            row.wait_for(state="detached")
            assert visitor.goto(project.web_url).status==404
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred,check=False).returncode
            browser.close()
    print("PASS: Chromium group/subgroup/project creation, inherited role, nested browser navigation, role change and revocation confirmed by Git")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-group-browser-") as d: exercise(Path(d),os.environ.copy())
