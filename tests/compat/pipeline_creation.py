"""Push a real CI configuration and compare the stages and commit SHA on Forge and GitLab CE."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from urllib import parse
from uuid import uuid4

from run import HERE, PIN, git, server, smoke


def run_web_pipeline(root, env, api, base, token, scope, project_id, pipeline, sha):
    for push in api(f"{scope}/pipelines?source=push&sha={sha}"):
        api(f"{scope}/pipelines/{push['id']}/cancel", "POST")

    runner = api("/user/runners", "POST", {
        "runner_type":"project_type", "project_id":project_id,
        "tag_list":["ci-push-fixture"], "run_untagged":False,
    }, 201)
    runner_env = {
        "HOME":str(root), "PATH":env["PATH"], "LANG":"C.UTF-8", "CI_SERVER_URL":base,
        "CONFIG_FILE":str(root/"config.toml"), "RUNNER_BUILDS_DIR":str(root/"builds"),
        "RUNNER_CACHE_DIR":str(root/"cache"),
    }
    try:
        registration = runner_env | {"CI_SERVER_TOKEN":runner["token"]}
        smoke.run(env["GITLAB_RUNNER"], "register", "--non-interactive", "--executor", "shell",
                  "--name", "form-runner", cwd=root, env=registration)
        smoke.run(env["GITLAB_RUNNER"], "run-single", "-r", "form-runner", "--max-builds", "2",
                  "--wait-timeout", "25", cwd=root, env=runner_env)
        url = f"{scope}/pipelines/{pipeline}"
        assert api(url)["status"] == "success"
        jobs = api(url+"/jobs")
        for job in jobs:
            assert job["status"] == "success" and job["commit"]["id"] == sha
        compiled = next(job for job in jobs if job["name"] == "compile")
        status, trace = smoke.api(base, f"/api/v4{scope}/jobs/{compiled['id']}/trace", "Bearer "+token)
        assert status == 200 and ("checked-web-"+sha).encode() in trace
        print("PASS: official Runner consumed the selected tag, web source and resolved CI variables")
    finally:
        api(f"/runners/{runner['id']}", "DELETE", None, 204)


def exercise(root, env, base, user, token, local):
    def api(path,method="GET",data=None,code=200):
        status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
        assert status==code,(method,path,status,code)
        return json.loads(raw) if raw else None
    p=api("/projects","POST",{"name":"qa-ci-push-"+uuid4().hex[:10],"initialize_with_readme":True},201)
    scope="/projects/"+str(p["id"])
    remote=base+"/"+p["path_with_namespace"]+".git"
    credentials=smoke.auth(user,token)
    work=root/"client"
    smoke.git(env,"clone",remote,str(work),credentials=credentials)
    def g(*args):
        return smoke.git(env,*args,cwd=work,credentials=credentials).stdout.decode().strip()
    g("config","user.name","CI test")
    g("config","user.email","ci@example.invalid")
    config=work/".gitlab-ci.yml"
    def push_config(body):
        config.write_text(body)
        g("add",config.name);g("commit","-m","Change pipeline configuration")
        g("push","origin","HEAD")
        return g("rev-parse","HEAD")
    def pipeline(sha):
        end=time.monotonic()+50
        while True:
            rows=api(scope+"/pipelines?sha="+sha)
            if rows:break
            if time.monotonic()>end:raise AssertionError(("no pipeline for push",sha))
            time.sleep(.3)
        assert len(rows)==1
        pipe=api(scope+"/pipelines/"+str(rows[0]["id"]))
        assert pipe["sha"]==sha and pipe["ref"]=="main" and pipe["source"]=="push"
        return pipe
    sha=push_config("""stages: [build, deploy]
variables:
  TARGET:
    description: Choose a deployment target
    value: staging
    options: [staging, production]
  UNDOCUMENTED: plain value
compile:
  stage: build
  script:
    - |
      if [ "$CI_PIPELINE_SOURCE" = web ]; then
        test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA" || exit 4
        test "$TARGET" = production || exit 1
        test "$FROM_WEB" = 'from original form' || exit 2
        test "$(cat "$FILE_FROM_WEB")" = 'file contents' || exit 3
        echo "checked-web-$CI_COMMIT_SHA"
      fi
    - echo first
  tags: [ci-push-fixture]
publish:
  stage: deploy
  script: echo second
  tags: [ci-push-fixture]
""")
    pipe=pipeline(sha)
    url=scope+"/pipelines/"+str(pipe["id"])
    deadline=time.monotonic()+45
    while True:
        jobs=api(url+"/jobs")
        states={j["name"]:j["status"] for j in jobs}
        if states=={"compile":"pending","publish":"created"}: break
        if time.monotonic()>deadline: raise AssertionError(("unexpected job states",states))
        time.sleep(.25)
    assert {(j["name"],j["stage"]) for j in jobs}=={("compile","build"),("publish","deploy")}
    g("push","origin","HEAD")
    assert len(api(scope+"/pipelines?sha="+sha))==1
    if local:
        from playwright.sync_api import expect,sync_playwright
        with sync_playwright() as driver:
            browser=driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            page=browser.new_page(http_credentials={"username":user,"password":token})
            assert pipe["web_url"].endswith(f"/-/pipelines/{pipe['id']}")
            page.goto(p["web_url"] + "/-/pipelines")
            expect(page.get_by_test_id("ci-icon-text").first).to_have_text("Pending")
            page.get_by_role("link", name="Pending", exact=True).click()
            expect(page).to_have_url(pipe["web_url"])
            expect(page.locator("#ci-list")).to_contain_text("compile")
            expect(page.locator("#ci-list")).to_contain_text("publish")
            stage_summary = page.get_by_test_id("pipeline-stage-summary")
            stages = stage_summary.get_by_test_id("pipeline-mini-graph-dropdown-toggle")
            expect(stages).to_have_count(2)
            stages.first.press("Enter")
            expect(stage_summary.get_by_test_id("pipeline-stage-dropdown-menu-title").first).to_have_text("Stage: build")
            stage_summary.get_by_role("link", name="compile").click()
            expect(page).to_have_url(next(job["web_url"] for job in jobs if job["name"]=="compile"))
            expect(page.get_by_test_id("ci-icon-text")).to_have_text("Pending")
            assert page.request.get(p["web_url"]+"/-/pipelines/9223372036854775000").status == 404
            assert page.request.get(p["web_url"]+"/-/jobs/9223372036854775000").status == 404

            manual_sha = push_config("stages: [deploy]\npublish:\n  stage: deploy\n  when: manual\n  allow_failure: false\n  script: echo ready\n")
            manual_pipe = pipeline(manual_sha)
            job_api = scope + "/pipelines/" + str(manual_pipe["id"]) + "/jobs"
            stage_api = "/api/ui" + scope + "/pipelines/" + str(manual_pipe["id"]) + "/stages"
            page.goto(manual_pipe["web_url"])
            stages.first.click()
            initial_job = api(job_api)[0]["id"]
            stage_summary.get_by_role("button", name="Run", exact=True).click()
            expect(stage_summary.get_by_role("button", name="Cancel job", exact=True)).to_be_visible()
            assert api(job_api)[0]["status"] == "pending"
            stage_summary.get_by_role("button", name="Cancel job", exact=True).click()
            expect(stage_summary.get_by_role("button", name="Retry job", exact=True)).to_be_visible()
            assert api(job_api)[0]["status"] == "canceled"
            stage_summary.get_by_role("button", name="Retry job", exact=True).click()
            expect(stage_summary.get_by_role("button", name="Cancel job", exact=True)).to_be_visible()
            retried_jobs = api(job_api)
            assert len(retried_jobs) == 1 and retried_jobs[0]["id"] != initial_job
            assert retried_jobs[0]["status"] == "pending"

            visitor = "ci-guest"
            visitor_token = smoke.run(smoke.BINARY, "create-user", visitor, env=env).stdout.decode().strip()
            visitor_header = "Bearer " + visitor_token
            assert smoke.api(base, stage_api, visitor_header)[0] == 404
            _, visitor_raw = smoke.api(base, "/api/v4/user", visitor_header)
            visitor_id = json.loads(visitor_raw)["id"]
            api(scope+"/members", "POST", {"user_id":visitor_id,"access_level":20}, 201)
            status, reader_raw = smoke.api(base, stage_api, visitor_header)
            assert status == 200 and json.loads(reader_raw)["can_manage"] is False

            ref = "ci/source+selector"
            g("branch", ref, manual_sha)
            g("tag", ref, sha)
            g("push", "origin", "refs/heads/"+ref, "refs/tags/"+ref)
            page.goto(p["web_url"]+"/-/pipelines")
            page.get_by_test_id("run-pipeline-button").click()
            expect(page).to_have_url(p["web_url"]+"/-/pipelines/new")
            expect(page.get_by_role("heading", level=1, name="Run new pipeline")).to_be_visible()
            breadcrumbs = page.get_by_test_id("breadcrumb-links")
            expect(breadcrumbs.get_by_role("link", name="Pipelines", exact=True)).to_have_attribute(
                "href", "/"+p["path_with_namespace"]+"/-/pipelines",
            )
            expect(breadcrumbs.locator('[aria-current="page"]')).to_have_text("New pipeline")
            cancel = page.locator("#js-new-pipeline").get_by_role("link", name="Cancel", exact=True)
            expect(cancel).to_have_attribute(
                "href", "/"+p["path_with_namespace"]+"/-/pipelines",
            )
            ref_picker = page.locator("#pipeline-ref-label")
            ref_picker.get_by_test_id("base-dropdown-toggle").click()
            ref_picker.get_by_test_id("listbox-search-input").fill(ref)
            ref_picker.get_by_role("group", name="Tags", exact=False).get_by_role("option", name=ref, exact=True).click()
            rows = page.get_by_test_id("ci-variable-row-container")
            expect(rows).to_have_count(2)
            expect(rows.first.get_by_test_id("pipeline-form-ci-variable-key-field")).to_have_value("TARGET")
            expect(rows.first).to_contain_text("Choose a deployment target")
            choice = rows.first.get_by_test_id("pipeline-form-ci-variable-value-dropdown")
            expect(choice).to_contain_text("staging")
            choice.get_by_test_id("base-dropdown-toggle").press("Enter")
            page.get_by_role("option", name="production", exact=True).click()
            rows.nth(1).get_by_test_id("pipeline-form-ci-variable-key-field").fill("FROM_WEB")
            rows.nth(1).get_by_test_id("pipeline-form-ci-variable-value-field").fill("from original form")
            expect(rows).to_have_count(3)
            file_row = rows.nth(2)
            file_row.get_by_test_id("pipeline-form-ci-variable-type").get_by_role("combobox").click()
            page.get_by_role("option", name="File", exact=True).click()
            file_row.get_by_test_id("pipeline-form-ci-variable-key-field").fill("FILE_FROM_WEB")
            file_row.get_by_test_id("pipeline-form-ci-variable-value-field").fill("file contents\n")
            web_api = "/api/ui" + scope + "/pipelines"
            with page.expect_response(lambda response: response.url == base + web_api
                                      and response.request.method == "POST") as response:
                page.get_by_test_id("run-pipeline-button").click()
            assert response.value.status == 201, response.value.status
            launched = api(scope+"/pipelines?source=web")
            assert len(launched) == 1
            expect(page).to_have_url(launched[0]["web_url"])
            web_id = str(launched[0]["id"])
            actual = api(scope+"/pipelines/"+web_id)
            assert actual["tag"] is True and actual["sha"] == sha and actual["ref"] == ref
            values = api(scope+"/pipelines/"+web_id+"/variables")
            assert {(variable["key"],variable["value"],variable["variable_type"]) for variable in values} == {
                ("TARGET","production","env_var"), ("FROM_WEB","from original form","env_var"),
                ("FILE_FROM_WEB","file contents\n","file"),
            }
            if env.get("GITLAB_RUNNER"):
                run_web_pipeline(root, env, api, base, token, scope, p["id"], web_id, sha)
            assert smoke.api(base, web_api, visitor_header)[0] == 403
            assert smoke.api(base, "/"+p["path_with_namespace"]+"/-/pipelines/new", visitor_header)[0] == 403
            prefill_api = "/api/ui"+scope+"/pipeline-prefill?" + parse.urlencode({"ref":"refs/tags/"+ref})
            assert smoke.api(base, prefill_api, visitor_header)[0] == 403
            api(scope, "PUT", {"ci_pipeline_variables_minimum_override_role": "no_one_allowed"})
            assert smoke.api(base, prefill_api, "Bearer "+token)[0] == 403
            page.goto(p["web_url"]+"/-/pipelines/new")
            expect(page.get_by_test_id("run-pipeline-button")).to_be_visible()
            expect(page.get_by_test_id("ci-variable-row-container")).to_have_count(0)
            assert smoke.api(base, web_api, "Bearer "+token, "POST", {
                "ref": "refs/heads/main", "variables": [{"key": "DENIED", "value": "test"}],
            })[0] == 400
            browser.close()
    bad=push_config("stages: [test]\nbroken:\n  stage: unknown\n  script: echo never\n")
    failed=pipeline(bad)
    assert failed["status"]=="failed"
    if local: assert failed["config_error"]
    assert api(scope+"/pipelines/"+str(failed["id"])+"/jobs")==[]
    return api(scope+"/pipelines?sha="+sha)


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--base")
    args.add_argument("--upstream",type=Path)
    args.add_argument("--output",type=Path)
    a=args.parse_args()
    with tempfile.TemporaryDirectory(prefix="ci-push-") as temp:
        root,env=Path(temp),os.environ.copy()
        with server(root,env,a.base) as (base,user,token):
            rows=exercise(root,env,base,user,token,not a.base)
            if a.upstream:
                checkout=a.upstream.resolve()
                assert git(checkout,"rev-parse","HEAD")==PIN and not git(checkout,"diff","HEAD","--","spec/fixtures/api/schemas")
                cases=[{"route":"/projects/:id/pipelines","schema":"public_api/v4/pipelines.json","http":200,"body":rows}]
                report=subprocess.run([env.get("RUBY","ruby"),str(HERE/"schemas.rb"),str(checkout/"spec/fixtures/api/schemas")],
                       input=json.dumps(cases),env=env,text=True,capture_output=True,check=True)
                if a.output:a.output.write_text(report.stdout)
                errors=json.loads(report.stdout)[0]["errors"]
                assert not errors, errors
                print("Original pipeline schema differences:",len(errors))
    print("PASS: real push, two ordered CI stages, exact SHA, repeat push and invalid stage handling")
