"""Compare the effective Docker image sent by the coordinator, including a retried attempt."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time
from uuid import uuid4

from run import api, server, smoke


def exercise(base, token):
    def public(path, method="GET", data=None, expected=200):
        status, result = api(base,token,path,method,data)
        assert status==expected,(path,status,expected)
        return result

    name="images-"+uuid4().hex[:12]
    project=public("/projects","POST",{"name":name,"initialize_with_readme":True},201)
    scope="/projects/"+str(project["id"])
    config=f"""
stages: [default, override]
default:
  tags: [{name}]
  image:
    name: curlimages/curl:latest
    entrypoint: [""]
    pull_policy: [always, if-not-present]
inherited: {{stage: default, script: echo inherited}}
override:
  stage: override
  image: alpine:latest
  script: echo override
"""
    commit=public(scope+"/repository/commits","POST",{"branch":"image","start_branch":"main","commit_message":"Resolve execution images",
                  "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]},201)
    registered=public("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type",
                      "tag_list":[name],"run_untagged":False},201)
    try:
        def claim():
            deadline=time.monotonic()+55
            while time.monotonic()<deadline:
                status,body=smoke.api(base,"/api/v4/jobs/request",None,"POST",{"token":registered["token"],"system_id":"s_102030405060",
                    "info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64","executor":"docker",
                            "features":{"image":True,"image_executor_opts":{"docker":True}}}})
                if status==201:
                    return json.loads(body)
                assert status==204,status
                time.sleep(.2)
            raise TimeoutError("Docker assignment did not become available")
        def finish(assignment,state):
            status,_=smoke.api(base,"/api/v4/jobs/"+str(assignment["id"]),None,"PUT",{"token":assignment["token"],"state":state})
            assert status in (200,201,202),status
        first=claim()
        expect={"name":"curlimages/curl:latest","entrypoint":[""],"pull_policy":["always","if-not-present"]}
        assert first["job_info"]["name"]=="inherited" and first["git_info"]["sha"]==commit["id"]
        assert all(first["image"].get(k)==v for k,v in expect.items()),first["image"]
        finish(first,"success")
        second=claim()
        assert second["job_info"]["name"]=="override"
        assert second["image"]["name"]=="alpine:latest"
        assert not second["image"].get("entrypoint") and not second["image"].get("pull_policy")
        finish(second,"failed")
        deadline=time.monotonic()+25
        while public(scope+"/jobs/"+str(second["id"]))["status"]!="failed":
            assert time.monotonic()<deadline
            time.sleep(.25)
        retried=public(scope+"/jobs/"+str(second["id"])+"/retry","POST",expected=201)
        replay=claim()
        assert replay["id"]==retried["id"] and replay["id"]!=second["id"]
        assert replay["image"]==second["image"]
        finish(replay,"success")
    finally:
        public("/runners/"+str(registered["id"]),"DELETE",expected=204)
    print("PASS: coordinator delivered inherited name, entrypoint and pull policies, replaced the whole image on override and retained it on retry")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ci-images-") as tmp:
        with server(Path(tmp),os.environ.copy(),args.base) as (base,user,token):
            exercise(base,token)
