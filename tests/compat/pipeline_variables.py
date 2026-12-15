"""Compare pipeline override permissions, file-variable expansion and actual shell Runner execution on Forge and CE."""
import argparse
import json
import subprocess
import time
from urllib import parse, request
from uuid import uuid4

from run import disposable_server, smoke


def exercise(root, env, base, owner, peer):
    def api(path, method="GET", data=None, token=owner, expected=200):
        status, raw = smoke.api(base, "/api/v4" + path, "Bearer " + token, method, data)
        assert status == expected, (method, path, status, expected)
        return json.loads(raw) if raw else None

    role_key = "ci_pipeline_variables_minimum_override_role"
    tag = "pipeline-vars-" + uuid4().hex[:10]
    project = api("/projects", "POST", {"name":tag, "initialize_with_readme":True, "visibility":"private"}, expected=201)
    scope = "/projects/" + str(project["id"])
    assert project[role_key] == "developer"
    peer_id = api("/user", token=peer)["id"]
    api(scope + "/members", "POST", {"user_id":peer_id, "access_level":30}, expected=201)
    assert role_key not in api(scope, token=peer)
    api(scope + "/variables", "POST", {"key":"SHARED", "value":"from-project"}, expected=201)
    config = f"""default:
  tags: [{tag}]
variables:
  SHARED: from-yaml
test:
  script:
    - |
      if [ "$CI_PIPELINE_SOURCE" = api ]; then
        test "$SHARED" = from-pipeline || exit 1
        test "$(cat "$FROM_FILE")" = 'multiline content' || exit 2
        test "$LITERAL" = '$SHARED' || exit 3
        test "$ALIAS" = from-pipeline || exit 4
        echo "verified-pipeline-overrides-$CI_PIPELINE_ID-ok"
      fi
"""
    result = api(scope + "/repository/commits", "POST", {"branch":"topic", "start_branch":"main",
                 "commit_message":"Check run-specific variables", "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]}, expected=201)
    variables = [{"key":"SHARED","value":"from-pipeline"}, {"key":"FROM_FILE","variable_type":"file","value":"multiline content\n"},
                 {"key":"LITERAL","value":"$SHARED","raw":True}, {"key":"ALIAS","value":"$SHARED"}, {"key":"EMPTY_VALUE"}]
    def trigger(values, token=peer, status=201):
        return api(scope+"/pipeline","POST",{"ref":"topic", "variables":values},token,status)
    trigger([{"key":"BAD-KEY","value":"x"}],status=400)
    trigger([variables[0],variables[0]],status=400)
    assert api(scope,"PUT",{role_key:"maintainer"})[role_key]=="maintainer"
    trigger(variables,status=400)
    assert api(scope,"PUT",{role_key:"developer"})[role_key]=="developer"
    # RestClient emits an array of hashes without numerical indices.
    fields=[("ref","topic")]
    for v in variables:
        for key,value in v.items():
            fields.append(("variables[]["+key+"]",str(value).lower() if isinstance(value,bool) else value))
    form=request.Request(base+"/api/v4"+scope+"/pipeline",method="POST",data=parse.urlencode(fields).encode(),
                         headers={"Content-Type":"application/x-www-form-urlencoded","PRIVATE-TOKEN":peer})
    with request.urlopen(form,timeout=20) as resp:
        assert resp.status==201
        row=json.load(resp)
    path=scope+"/pipelines/"+str(row["id"])
    assert row["sha"]==result["id"]
    expected={v["key"]:{"value":v.get("value"),"variable_type":v.get("variable_type","env_var"),"raw":v.get("raw",False)} for v in variables}
    def assert_values(token):
        response=api(path+"/variables",token=token)
        assert {v["key"]:{k:v[k] for k in ("variable_type","value","raw")} for v in response}==expected

    assert_values(owner)
    assert_values(peer)
    runner=api("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type","tag_list":[tag],"run_untagged":False},expected=201)
    runner_env={"HOME":str(root),"LANG":"C.UTF-8","PATH":env["PATH"],"CI_SERVER_URL":base,"CONFIG_FILE":str(root/"config.toml"),
                "RUNNER_BUILDS_DIR":str(root/"builds"),"RUNNER_CACHE_DIR":str(root/"cache")}
    def run(*args, registration=False):
        proc=subprocess.run([env["GITLAB_RUNNER"],*args],cwd=root,env=runner_env|({"CI_SERVER_TOKEN":runner["token"]} if registration else {}),
                            timeout=120,capture_output=True)
        assert proc.returncode==0,(args[0],proc.returncode)
    try:
        run("register","--non-interactive","--executor","shell","--name","variable-runner",registration=True)
        run("run-single","-r","variable-runner","--max-builds","2","--wait-timeout","40")
        deadline=time.monotonic()+30
        while api(path)["status"]!="success":
            assert time.monotonic()<deadline and api(path)["status"] not in ("failed","canceled")
            time.sleep(.2)
        job=api(path+"/jobs")[0]
        assert job["commit"]["id"]==result["id"]
        code, trace=smoke.api(base,"/api/v4"+scope+"/jobs/"+str(job["id"])+"/trace","Bearer "+owner)
        assert code==200 and f"verified-pipeline-overrides-{row['id']}-ok".encode() in trace
    finally:
        api("/runners/"+str(runner["id"]),"DELETE",expected=204)
    other=trigger(variables,token=owner)
    api(scope+"/pipelines/"+str(other["id"])+"/variables",token=peer,expected=403)
    api(scope+"/members/"+str(peer_id),"PUT",{"access_level":20})
    api(path+"/variables",token=peer,expected=403)
    api(scope,"PUT",{role_key:"no_one_allowed"})
    trigger(variables,token=owner,status=400)
    trigger([],token=owner)
    assert_values(owner)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",help="Existing disposable target, with QA_USERNAME, QA_TOKEN, QA_PEER_TOKEN")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='pipeline-variables-') as (root, env, base, user, token):
        peer=env["QA_PEER_TOKEN"] if args.base else smoke.run(smoke.BINARY,"create-user","other",env=env).stdout.decode().strip()
        exercise(root,env,base,token,peer)
    print("PASS: real Runner overrides, raw and file variables, minimum roles, author visibility, revocation, empty and duplicate inputs")
