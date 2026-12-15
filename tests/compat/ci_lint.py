"""Compare GitLab's CI Lint responses, permissions and side effects on isolated CE and Forge."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote, urlsplit
from uuid import uuid4
import yaml

from run import api, disposable_server, smoke


def check_syntax(lint):
    cases = {
        "unclosed_yaml_sequence": (
            "build:\n  script: [echo fixture\n",
            "(): did not find expected ',' or ']' while parsing a flow sequence at line 2 column 11",
            False,
        ),
        "unclosed_yaml_mapping": (
            "build: {script: echo fixture\n",
            "(): did not find expected ',' or '}' while parsing a flow mapping at line 1 column 8",
            False,
        ),
        "unclosed_sequence_after_spec": (
            "spec:\n  inputs:\n    target:\n      default: fixture\n---\nbuild:\n  script: [echo fixture\n",
            "(): did not find expected ',' or ']' while parsing a flow sequence at line 2 column 11",
            False,
        ),
        "unclosed_exists_character_class": (
            "build:\n  script: echo fixture\n  rules:\n    - exists: {regexp: '['}\n",
            "jobs:build:rules:rule:exists regexp is invalid: premature end of char-class: /[/",
            True,
        ),
        "unclosed_changes_group": (
            "build:\n  script: echo fixture\n  rules:\n    - changes: {regexp: '('}\n",
            "jobs:build:rules:rule:changes regexp is invalid: end pattern with unmatched parenthesis: /(/",
            True,
        ),
        "backwards_repeat": (
            "build:\n  script: echo fixture\n  rules:\n    - changes: {regexp: 'a{2,1}'}\n",
            "jobs:build:rules:rule:changes regexp is invalid: upper is smaller than lower in repeat range: /a{2,1}/",
            True,
        ),
        "unmatched_close": (
            "build:\n  script: echo fixture\n  rules:\n    - changes: {regexp: 'a)'}\n",
            "jobs:build:rules:rule:changes regexp is invalid: unmatched close parenthesis: /a)/",
            True,
        ),
        "invalid_initial_repeat": (
            "build:\n  script: echo fixture\n  rules:\n    - changes: {regexp: '*a'}\n",
            "jobs:build:rules:rule:changes regexp is invalid: target of repeat operator is not specified: /*a/",
            True,
        ),
        "bad_class_range": (
            "build:\n  script: echo fixture\n  rules:\n    - exists: {regexp: '[z-a]'}\n",
            "jobs:build:rules:rule:exists regexp is invalid: empty range in char class: /[z-a]/",
            True,
        ),
    }
    control = lint("build: {script: echo fixture}")
    assert control["valid"] and [job["name"] for job in control["jobs"]] == ["build"], control
    observed = {}
    for name, (content, expected_error, merged_yaml) in cases.items():
        reply = lint(content)
        assert not reply["valid"] and not reply["jobs"] and reply["errors"], reply
        observed[name] = {
            "errors": reply["errors"],
            "merged_yaml_present": reply.get("merged_yaml") is not None,
        }
        assert observed[name] == {"errors": [expected_error], "merged_yaml_present": merged_yaml}, reply
    return observed


def exercise(base, token):
    def call(path,method="GET",data=None,expected=200):
        code,obj=api(base,token,path,method,data)
        assert code==expected,(path,method,code,expected)
        return obj
    private=call("/projects","POST",{"name":"private-lint-"+uuid4().hex[:12],"visibility":"private"},201)
    private_lint="/api/v4/projects/"+str(private["id"])+"/ci/lint"
    assert smoke.api(base,private_lint)[0]==404
    p=call("/projects","POST",{"name":"lint-"+uuid4().hex[:12],"visibility":"public","initialize_with_readme":True},201)
    scope="/projects/"+str(p["id"])
    lint=scope+"/ci/lint"
    assert call(lint+"?include_jobs=true")=={"valid":False,"errors":["Please provide content of .gitlab-ci.yml"],
        "warnings":[],"merged_yaml":None,"includes":None,"jobs":[]}
    base_yaml="include: config/build.yml\nconsumer:\n  extends: .defaults\n  needs: [{job: producer, artifacts: false}]\n  script: echo consume\n"
    inc_yaml="default: {before_script: [echo before], tags: [linux]}\n.defaults: {after_script: echo after}\nproducer: {stage: build, script: echo old, when: manual}\n"
    def commit(branch,actions):
        d={"branch":branch,"commit_message":"Lint fixture","actions":actions}
        if branch!="main":d["start_branch"]="main"
        return call(scope+"/repository/commits","POST",d,201)["id"]
    sha=commit("main",[{"action":"create","file_path":".gitlab-ci.yml","content":base_yaml},
                      {"action":"create","file_path":"config/build.yml","content":inc_yaml}])
    new=commit("side",[{"action":"update","file_path":"config/build.yml","content":inc_yaml.replace("echo old","echo new")}])
    # Wait for both push-created records before checking that lint creates none.
    end=time.monotonic()+50
    while len(call(scope+"/pipelines"))<2:
        assert time.monotonic()<end
        time.sleep(.2)
    before={i["id"] for i in call(scope+"/pipelines")}
    def verify(body,kind,ref,command):
        assert body["valid"] and body["errors"]==body["warnings"]==[]
        assert [j["name"] for j in body["jobs"]]==["producer","consumer"]
        producer,consumer=body["jobs"]
        assert producer["script"]==[command] and producer["allow_failure"] and producer["when"]=="manual"
        assert consumer["before_script"]==["echo before"] and consumer["after_script"]==["echo after"]
        assert consumer["tag_list"]==["linux"] and not consumer["allow_failure"]
        if kind=="static":
            assert consumer["only"]=={"refs":["branches","tags"]} and consumer["except"] is None
            assert consumer["needs"]==[{"name":"producer","artifacts":False,"optional":False}]
        else:
            assert not ({"only","except","needs"} & set(consumer))
        doc=yaml.safe_load(body["merged_yaml"])
        assert doc["consumer"]["extends"]==".defaults" and doc["consumer"]["after_script"]=="echo after"
        record,=body["includes"]
        assert record["context_sha"]==ref and record["type"]=="local" and record["location"]=="config/build.yml"
        assert record["context_project"]==p["path_with_namespace"] and record["extra"]=={}
        for key in ("raw","blob"):
            url=urlsplit(record[key])
            assert url.path.endswith("/-/"+key+"/"+ref+"/config/build.yml")
            if key=="raw":
                status,data=smoke.api(base,url.path)
                assert status==200 and command.encode() in data
    verify(call(lint+"?include_jobs=true&content_ref="+sha),"static",sha,"echo old")
    verify(call(lint+"?include_jobs=true&content_ref=side"),"static",new,"echo new")
    verify(call(lint+"?include_jobs=true&dry_run=true&content_ref="+sha+"&dry_run_ref=side"),"dry",new,"echo new")
    verify(call(lint,"POST",{"include_jobs":True,"content":base_yaml}),"static",sha,"echo old")
    assert "jobs" not in call(lint,"POST",{"content":"short: {script: echo hi}"})
    via_path="/projects/"+quote(p["path_with_namespace"],safe="")+"/ci/lint"
    assert call(via_path+"?sha="+sha)["valid"]
    call(lint+"?content_ref=main&sha="+sha,expected=400)
    call(lint+"?content_ref=missing",expected=404)
    for content in ("include: missing.yml",".hidden: {script: echo hi}","test: [:::: "):
        invalid=call(lint,"POST",{"content":content,"include_jobs":True})
        assert invalid["valid"] is False and invalid["errors"] and invalid["jobs"]==[] and invalid["warnings"]==[]
    assert call(lint,"POST",{"content":"run: {script: echo}","dry_run":True,"ref":"does-not-exist"})["errors"]==["Reference not found"]
    syntax = check_syntax(lambda content: call(lint, "POST", {
        "content": content, "ref": "refs/heads/main", "dry_run": True, "include_jobs": True,
    }))
    assert before=={i["id"] for i in call(scope+"/pipelines")}
    print("PASS: CI Lint refs, merged YAML, jobs, syntax diagnostics, private scope and no pipeline side effects")
    return {"cases": syntax, "pipelines_created": 0}


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--output", type=Path, help="Record syntax diagnostics for comparison with CE")
    args = parser.parse_args()
    with disposable_server(args.base, prefix="forge-ci-lint-") as (_, _, base, _, token):
        report = exercise(base, token)
    if args.output:
        args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
