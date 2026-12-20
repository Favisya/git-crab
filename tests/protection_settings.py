"""Exercise canonical repository settings in a browser, verify permissions and the actual Git refs."""
import concurrent.futures
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
from playwright.sync_api import expect, sync_playwright

import smoke


def exercise_grants(page, root, env, base, users, api):
    owner = users["ruleowner"][0]
    developer = users["ruledev"][0]
    key = root / "rules-key"
    smoke.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key, env=env)
    code, raw = smoke.api(base, api + "/deploy_keys", owner, "POST", {
        "title": "CI deploy", "key": key.with_suffix(".pub").read_text(), "can_push": True,
    })
    assert code == 201
    key_id = json.loads(raw)["id"]
    path = api + "/protected_branches/new-branch"
    assert smoke.api(base, path, owner, "PATCH", {"allowed_to_push": [{"deploy_key_id": key_id}]})[0] == 200
    page.reload()
    push = page.get_by_test_id("allowed-to-push-content")
    expect(push.get_by_test_id("deploy-key")).to_have_text("CI deploy")
    push.get_by_test_id("edit-rule-button").click()
    page.locator('[data-testid="maintainers-role-checkbox"] + label').click()
    page.get_by_test_id("save-allowed-to-merge").click()
    expect(push.get_by_test_id("access-level")).to_have_text("Maintainers", timeout=15000)
    expect(push.get_by_test_id("deploy-key")).to_have_text("CI deploy")
    expected = json.loads(smoke.api(base, path, owner)[1])["push_access_levels"]
    assert expected[0]["access_level"] == 40 and expected[1]["deploy_key_id"] == key_id

    # A rejected role, inaccessible deploy key or invalid actor must preserve all grants.
    query = """query { project(fullPath: "ruleowner/rule-tests") { branchRules { nodes { id name } } } }"""
    code, raw = smoke.api(base, "/api/graphql", owner, "POST", {"query": query})
    assert code == 200
    nodes = json.loads(raw)["data"]["project"]["branchRules"]["nodes"]
    rule_id = next(item["id"] for item in nodes if item["name"] == "new-branch")
    query = """mutation Update($input: BranchRuleUpdateInput!) { branchRuleUpdate(input: $input) { errors } }"""
    for actor, change in [(owner, {"accessLevel": 50}), (owner, {"deployKeyId": "gid://gitlab/DeployKey/999999"}),
                          (developer, {"accessLevel": 30})]:
        fields = {"id": rule_id, "branchProtection": {"pushAccessLevels": [change]}}
        code, raw = smoke.api(base, "/api/graphql", actor, "POST", {"query": query, "variables": {"input": fields}})
        assert code == 200 and json.loads(raw).get("errors")
        assert json.loads(smoke.api(base, path, owner)[1])["push_access_levels"] == expected


def exercise(browser, root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL":dsn}
        users = {}
        for name in ("ruleowner", "ruledev", "rulemaint"):
            token = smoke.run(smoke.BINARY, "create-user", name, env=env).stdout.decode().strip()
            password = secrets.token_urlsafe(24)
            subprocess.run([smoke.BINARY,"set-password",name],env=env,input=password+"\n",text=True,check=True,capture_output=True)
            users[name] = (smoke.auth(name, token), password)
        with smoke.application(root, env) as base:
            owner = users["ruleowner"][0]
            code, body = smoke.api(base, "/api/v4/projects", owner, "POST", {"name":"rule-tests","initialize_with_readme":True})
            assert code == 201, (code,body)
            api = "/api/v4/projects/" + str(json.loads(body)["id"])
            local = "/api/projects/ruleowner/rule-tests"
            web = "/ruleowner/rule-tests/-/"
            for name, role in (("ruledev","writer"),("rulemaint","maintainer")):
                assert smoke.api(base, local+"/members/"+name,owner,"PUT",{"role":role})[0] == 204
            assert smoke.api(base, api+"/repository/branches",owner,"POST",{"branch":"new-branch","ref":"main"})[0] == 201
            assert smoke.api(base, web+"settings/repository",users["ruledev"][0])[0] == 404
            assert smoke.api(base, web+"settings/repository",users["rulemaint"][0])[0] == 200

            def login(name):
                ctx = browser.new_context(viewport={"width":1440,"height":900},locale="en-US")
                p = ctx.new_page()
                p.goto(base+"/users/sign_in")
                p.get_by_test_id("username-field").fill(name)
                p.get_by_test_id("password-field").fill(users[name][1])
                p.get_by_test_id("sign-in-button").click()
                p.wait_for_url(lambda url:"/users/sign_in" not in url)
                return ctx, p

            ctx, page = login("ruleowner")
            try:
                page.goto(base+web+"settings/repository")
                smoke.protect_ref(page, "branch", "new-branch", "No one")
                listing = page.get_by_test_id("branch-rules-content")
                listing.get_by_role("button",name="Expand").click()
                listing.get_by_test_id("branch-content").filter(has=page.get_by_text("new-branch", exact=True)).get_by_test_id("details-button").click()
                expect(page.get_by_test_id("allowed-to-push-content").get_by_test_id("access-level")).to_have_text("No one")
                expect(page.get_by_test_id("allowed-to-merge-content").get_by_test_id("access-level")).to_have_text("Maintainers")
                exercise_grants(page, root, env, base, users, api)
                page.goto(base+web+"settings/repository")
                smoke.protect_ref(page, "tag", "v*", "Maintainers")
            finally:
                ctx.close()

            update = local + "/settings/branch-rules/new-branch"
            assert smoke.api(base,update,users["ruledev"][0],"PATCH",{"push_access_level":30})[0] == 403
            assert smoke.api(base,update,owner,"PATCH",{"push_access_level":50})[0] == 400
            def write(change):
                return smoke.api(base,update,owner,"PATCH",change)[0]
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                assert list(pool.map(write,[{"push_access_level":30},{"allow_force_push":True}])) == [204,204]
            rule = json.loads(smoke.api(base,api+"/protected_branches/new-branch",owner)[1])
            assert rule["allow_force_push"] and rule["push_access_levels"][0]["access_level"] == 30
            git_url = base + "/ruleowner/rule-tests.git"
            head = smoke.git(env, "ls-remote", git_url, "HEAD", credentials=owner).stdout.split()[0]
            for name, tag, permitted in [
                ("ruledev","unrestricted-dev",True), ("rulemaint","unrestricted-maint",True),
                ("ruledev","version-dev",False), ("rulemaint","version-maint",True),
            ]:
                ctx, page = login(name)
                try:
                    page.goto(base+web+"tags/new")
                    page.get_by_test_id("tag-name-field").fill(tag)
                    page.get_by_test_id("tag-message-field").fill("Version "+tag)
                    page.get_by_test_id("create-tag-button").click()
                    if permitted:
                        expect(page.get_by_test_id("tag-name-content")).to_have_text(tag)
                        expect(page.get_by_test_id("tag-message-content")).to_contain_text("Version "+tag)
                        result = smoke.git(env, "ls-remote", git_url, "refs/tags/"+tag+"^{}", credentials=owner).stdout
                        assert result.split()[0] == head
                    else:
                        expect(page.get_by_text("You are not allowed to create this tag as it is protected.",exact=True)).to_be_visible()
                        expect(page.get_by_test_id("create-tag-button")).to_be_visible()
                        assert not smoke.git(env,"ls-remote",git_url,"refs/tags/"+tag,credentials=owner).stdout
                finally:
                    ctx.close()


if __name__ == "__main__":
    with sync_playwright() as driver, tempfile.TemporaryDirectory(prefix="forge-settings-") as temp:
        browser = driver.chromium.launch(executable_path=os.environ.get("CHROMIUM","/usr/bin/chromium"))
        try:
            exercise(browser,Path(temp),os.environ.copy())
        finally:
            browser.close()
    print("PASS repository settings branch rules, concurrent updates, and four protected-tag role cases")
