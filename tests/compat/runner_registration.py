"""Register and verify a real GitLab Runner manager against Forge or a disposable CE."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import uuid
from uuid import uuid4

from run import HERE, PIN, git, server, smoke


def exercise(root, env, base, token, local, upstream, output):
    runner=env.get("GITLAB_RUNNER") or shutil.which("gitlab-runner")
    if not runner: raise SystemExit("Set GITLAB_RUNNER to the GitLab Runner executable.")
    def api(path,auth=token,method="GET",data=None,expected=200):
        status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+auth if auth else None,method,data)
        assert status==expected,(method,path,status,expected)
        return json.loads(raw) if raw else None
    project=api("/projects",method="POST",data={"name":"qa-runner-"+uuid4().hex[:10]},expected=201)
    scope="/projects/"+str(project["id"])
    config=root/"runner-config"/"config.toml"
    config.parent.mkdir(mode=0o700)
    options={"runner_type":"project_type","project_id":project["id"],"description":"Test executor",
             "tag_list":["private-lab"],"run_untagged":False}
    record=api("/user/runners",method="POST",data=options,expected=201)
    secret=record["token"]
    assert secret.startswith("glrt-") and record["id"]>0
    def cli(args, credential=False):
        child_env=env|{"CONFIG_FILE":str(config),"CI_SERVER_URL":base, "HOME":str(root)}
        if credential:child_env["CI_SERVER_TOKEN"]=secret
        result=subprocess.run([runner,*args],env=child_env,cwd=root,stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT,timeout=35,text=True)
        if result.returncode:
            log=re.sub(r"glrt-[A-Za-z0-9_-]+","[redacted]",result.stdout.replace(secret,"[redacted]"))
            raise AssertionError((args[0],result.returncode,log[-600:]))
        return result.stdout
    try:
        cli(["register","--non-interactive","--executor","shell","--name","forge-lab"],True)
        assert config.is_file() and secret in config.read_text() and (config.parent/".runner_system_id").is_file()
        cli(["verify"])
        system=(config.parent/".runner_system_id").read_text().strip()
        verified=api("/runners/verify",None,"POST",{"token":secret,"system_id":system})
        assert verified["id"]==record["id"]
        api("/runners/verify",None,"POST",{"token":"glrt-invalid","system_id":system},403)
        runners=api(scope+"/runners")
        assert any(r["id"]==record["id"] and r["description"]=="Test executor" for r in runners)
        assert all("token" not in r for r in runners)
        entity=next(r for r in runners if r["id"]==record["id"])
        assert uuid.UUID(entity["uuid"]) and entity["runner_type"]=="project_type"
        assert entity["ip_address"] is None and entity["job_execution_status"]=="idle"
        assert entity["created_by"]["id"]==api("/user")["id"]
        if upstream:
            checkout=upstream.resolve()
            relative="spec/fixtures/api/schemas/public_api/v4/runner.json"
            assert git(checkout,"rev-parse","HEAD")==PIN and not git(checkout,"diff","HEAD","--",relative)
            case={"schema":"public_api/v4/runner.json","route":"/projects/:id/runners (one entry)","http":200,"body":entity}
            result=subprocess.run([env.get("RUBY","ruby"),str(HERE/"schemas.rb"),str(checkout/"spec/fixtures/api/schemas")],
                      input=json.dumps([case]),env=env,text=True,capture_output=True,check=True)
            validation=json.loads(result.stdout)[0]
            print("Original runner schema:",len(validation["errors"]),"differences")
            if output:
                output.write_text(json.dumps({"upstream":PIN,"schema_check":validation,"response_keys":sorted(entity)},indent=2)+"\n")
        if local:
            outsider=smoke.run(smoke.BINARY,"create-user","reader",env=env).stdout.decode().strip()
            api("/user/runners",outsider,"POST",options,404)
            api("/runners/"+str(record["id"]),outsider,"DELETE",expected=404)
    finally:
        api("/runners/"+str(record["id"]),method="DELETE",expected=204)
    api("/runners/verify",None,"POST",{"token":secret,"system_id":"s_123456789abc"},403)
    assert all(r["id"]!=record["id"] for r in api(scope+"/runners"))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",help="Disposable CE server. Set QA_USERNAME and QA_TOKEN with API/runner permissions.")
    parser.add_argument("--upstream",type=Path,help="Validate an actual runner against the pinned FOSS schema.")
    parser.add_argument("--output",type=Path,help="Record schema differences separately from the functional test.")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="runner-registration-") as d:
        root,env=Path(d),os.environ.copy()
        with server(root,env,args.base) as (base,user,token):exercise(root,env,base,token,not args.base,args.upstream,args.output)
    print("PASS: official Runner registered and verified, project association, private token and revocation")
