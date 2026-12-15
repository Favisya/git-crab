"""Import actual CE package/CI policy fields and verify effective access, repeat imports, and offline restore."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib import request,error

import smoke
from export_inventory import extract_relations


def exercise(root,fixture):
    source=extract_relations(root,fixture/"source.tar.gz")
    snapshot=fixture/"project-api.json"
    expected=json.loads(snapshot.read_text())
    source_id=expected["id"]
    assert expected["package_registry_access_level"]=="public" and expected["ci_pipeline_variables_minimum_override_role"]=="maintainer"
    before=root/"before"
    after=root/"after"
    before.mkdir()
    after.mkdir()
    env=os.environ.copy()
    def cli(*args,check=True):
        return smoke.run(smoke.BINARY,*args,env=env,check=check)
    common=["--owner","owner","--name","destination","--source",source,"--source-project",str(source_id)]
    def import_(params=None,check=True):
        return cli("import-project-policies",*common,*(params or []),check=check)
    def audit():
        return json.loads(cli("audit-project-export",*common,"--project-api",snapshot).stdout)["project_policies"]
    def api(base,path,method="GET",data=None,user="owner",expect=200):
        status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+tokens[user],method,data)
        assert status==expect,(method,path,status,expect)
        return json.loads(raw) if raw and status<400 else None
    def file(base,scope,method="GET"):
        req=request.Request(base+"/api/v4"+scope+"/packages/generic/export/1/file",method=method,
              headers={"PRIVATE-TOKEN":tokens["owner"]} if method=="PUT" else {},data=b"exported policy" if method=="PUT" else None)
        try:
            with request.urlopen(req) as r:return r.status,r.read()
        except error.HTTPError as e:return e.code,b""
    def trigger(base,scope):
        status,raw=smoke.api(base,"/api/v4"+scope+"/pipeline","Bearer "+tokens["writer"],"POST",
                             {"ref":"main","variables":[{"key":"VALUE","value":"1"}]})
        assert status==400 and b"Insufficient permissions to set pipeline variables" in raw,(status,raw)

    with smoke.cluster(before,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:cli("create-user",u).stdout.decode().strip() for u in ["owner","writer"]}
        with smoke.application(before,env) as base:
            p=api(base,"/projects","POST",{"name":"destination","initialize_with_readme":True},expect=201)
            scope="/projects/"+str(p["id"])
            assert smoke.api(base,"/api/projects/owner/destination/members/writer",smoke.auth("owner",tokens["owner"]),"PUT",{"role":"writer"})[0]==204
            api(base,scope+"/repository/commits","POST",{"branch":"main","commit_message":"CI test","actions":[{"action":"create","file_path":".gitlab-ci.yml","content":"test: {script: echo ok}"}]},expect=201)
            assert file(base,scope,"PUT")[0]==201 and file(base,scope)[0]==401
            initial=api(base,scope)
            assert {v["status"] for v in audit().values()}=={"no_import_receipt"}
            dry=json.loads(import_(["--project-api",snapshot,"--dry-run"]).stdout)
            assert dry["dry_run"] and all(v["status"]=="matched" for v in dry["fields"].values())
            assert api(base,scope)["ci_pipeline_variables_minimum_override_role"]==initial["ci_pipeline_variables_minimum_override_role"]
            partial=json.loads(import_().stdout)["fields"]
            assert partial["ci_pipeline_variables_minimum_override_role"]["status"]=="matched"
            assert partial["package_registry_access_level"]["status"]=="no_import_receipt" and file(base,scope)[0]==401
            trigger(base,scope)
            import_(["--project-api",snapshot])
            assert all(v["status"]=="matched" for v in audit().values())
            assert file(base,scope)==(200,b"exported policy") and smoke.api(base,"/api/v4"+scope)[0]==404
            wrong=root/"wrong.json"
            wrong.write_text(json.dumps(expected|{"id":source_id+1}))
            assert import_(["--project-api",wrong],False).returncode
            wrong.write_text(json.dumps(expected|{"package_registry_access_level":"disabled"}))
            assert import_(["--project-api",wrong],False).returncode
        cli("backup","--repos",before/"repos","--destination",root/"backup")
        cli("verify-backup","--source",root/"backup","--git-fsck")
    with smoke.cluster(after,env) as db:
        env["DATABASE_URL"]=db
        cli("restore","--repos",after/"repos","--source",root/"backup")
        with smoke.application(after,env) as base:
            assert file(base,scope)==(200,b"exported policy") and all(v["status"]=="matched" for v in audit().values())
            trigger(base,scope)
            api(base,scope,"PUT",{"packages_enabled":False,"ci_pipeline_variables_minimum_override_role":"no_one_allowed"})
            import_(["--project-api",snapshot])
            assert all(v["status"]=="local_value_changed" for v in audit().values())
            assert file(base,scope)[0]==401
            assert api(base,scope)["ci_pipeline_variables_minimum_override_role"]=="no_one_allowed"
    print("PASS: scoped real CE export and API snapshot, dry run and incremental import, effective private project and public download, override denial, restore and preservation of local restrictions")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="portable-policies-") as tmp:
        exercise(Path(tmp),args.fixture)
