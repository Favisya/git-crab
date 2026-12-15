"""Exercise CI variables through the API, real pushes, Runner protocol and an offline restore."""
import json
import os
from pathlib import Path
import tempfile
import time

import smoke


def exercise(root):
    env = os.environ.copy()
    original, restored = root / "original", root / "restored"
    original.mkdir()
    restored.mkdir()
    snapshot = root / "snapshot"
    def cli(*args, check=True):
        return smoke.run(smoke.BINARY, *args, env=env, check=check)
    with smoke.cluster(original, env) as db:
        env["DATABASE_URL"] = db
        owner=cli("create-user","owner").stdout.decode().strip()
        dev=cli("create-user","dev").stdout.decode().strip()
        with smoke.application(original, env) as base:
            def api(path, method="GET", data=None, token=owner, expected=200):
                code,raw=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
                assert code==expected,(method,path,code,expected)
                return json.loads(raw) if raw else None
            project=api("/projects","POST",{"name":"variables","initialize_with_readme":True},expected=201)
            scope="/projects/"+str(project["id"])
            variables=scope+"/variables"
            assert smoke.api(base,"/api/projects/owner/variables/members/dev",smoke.auth("owner",owner),"PUT",{"role":"writer"})[0]==204
            api(variables,token=dev,expected=403)
            def add(key,value,**args):
                return api(variables,"POST",{"key":key,"value":value}|args,expected=201)
            assert add("FILE_VAR","file content\n",variable_type="file")["raw"] is False
            secret="ci-private-12345678"
            hidden=add("SECRET",secret,masked_and_hidden=True,protected=True)
            assert hidden["value"] is None and hidden["masked"] and hidden["hidden"]
            glob=add("SCOPED","general")
            add("SCOPED","for-staging",environment_scope="staging")
            assert glob["environment_scope"]=="*"
            api(variables+"/SCOPED",expected=409)
            scoped=variables+"/SCOPED?filter%5Benvironment_scope%5D=staging"
            assert api(scoped)["value"]=="for-staging"
            assert api(scoped,"PUT",{"description":"used at staging"})["description"]=="used at staging"
            assert api(variables+"/SECRET","PUT",{"description":"hidden"})["value"] is None
            api(variables+"/SECRET","PUT",{"masked":False},expected=400)
            api(variables,"POST",{"key":"SECRET","value":"again"},expected=400)
            assert len(api(variables+"?per_page=1"))==1
            api(scoped,"DELETE",expected=204)
            assert api(variables+"/SCOPED")["value"]=="general"
            sql="SELECT encode(encrypted_value,'hex') FROM ci_project_variables WHERE key='SECRET'"
            encrypted=bytes.fromhex(smoke.run("psql","-XAtq",db,"-c",sql,env=env).stdout.decode())
            assert secret.encode() not in encrypted and len(encrypted)==len(secret)+12+16
            runner=api("/user/runners","POST",{"project_id":project["id"],"runner_type":"project_type","run_untagged":True},expected=201)
            def claim(sha):
                for _ in range(80):
                    status,raw=smoke.api(base,"/api/v4/jobs/request",None,"POST",{"token":runner["token"],"system_id":"s_1234567890ab"})
                    if status==201:
                        job=json.loads(raw)
                        assert job["git_info"]["sha"]==sha
                        return job, {v["key"]:v for v in job["variables"]}
                    assert status==204,status
                    time.sleep(.15)
                raise TimeoutError("Runner did not receive a job")
            def finish(job):
                status,_=smoke.api(base,"/api/v4/jobs/"+str(job["id"]),None,"PUT",{"token":job["token"],"state":"success"})
                assert status==200
            config="variables: {SHARED: global, OTHER: path, SCOPED: yaml}\nprobe:\n  variables: {SHARED: local}\n  script: echo job\n"
            commit=api(scope+"/repository/commits","POST",{"branch":"topic","start_branch":"main","commit_message":"Variables",
                "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]},expected=201)
            # Protect the branch after push publication. This must not grant access to the queued old job.
            api(scope+"/protected_branches","POST",{"name":"topic","push_access_level":40,"merge_access_level":40},expected=201)
            job,data=claim(commit["id"])
            assert "SECRET" not in data and data["FILE_VAR"]["file"] and data["FILE_VAR"]["value"]=="file content\n"
            assert data["SHARED"]["value"]=="local" and data["SCOPED"]["value"]=="general"
            finish(job)
            api(scope+"/pipeline","POST",{"ref":"topic"},expected=201)
            job,data=claim(commit["id"])
            assert data["SECRET"]["value"]==secret and data["SECRET"]["masked"]
            finish(job)
            # A protected push carries the protection decision in its durable receipt.
            extra=api(scope+"/repository/commits","POST",{"branch":"topic","commit_message":"Protected push",
                "actions":[{"action":"create","file_path":"additional","content":"text"}]},expected=201)
            job,data=claim(extra["id"])
            assert data["SECRET"]["value"]==secret
            finish(job)
            api(scope+"/pipeline","POST",{"ref":"topic"},expected=201)
            api(scope+"/protected_branches/topic","DELETE",expected=204)
            job,data=claim(extra["id"])
            assert data["CI_COMMIT_REF_PROTECTED"]["value"]=="true" and "SECRET" not in data
            finish(job)
        cli("backup","--repos",original/"repos","--destination",snapshot)
        assert json.loads(cli("verify-backup","--source",snapshot,"--git-fsck").stdout)["ci_variable_key"]
        saved=(snapshot/"ci-variable-key").read_bytes()
        (snapshot/"ci-variable-key").write_bytes(os.urandom(32))
        assert cli("verify-backup","--source",snapshot,check=False).returncode
        (snapshot/"ci-variable-key").write_bytes(saved)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        cli("restore","--source",snapshot,"--repos",restored/"repos")
        key=restored/"repos/.forge-ci-variable-key"
        assert key.read_bytes()==saved and key.stat().st_mode & 0o777==0o600
        key.rename(key.with_suffix(".held"))
        assert b"encryption key is missing" in cli("serve","--repos",restored/"repos",check=False).stderr
        key.write_bytes(os.urandom(32))
        key.chmod(0o600)
        assert b"does not match" in cli("serve","--repos",restored/"repos",check=False).stderr
        key.with_suffix(".held").replace(key)
        with smoke.application(restored,env) as base:
            status,raw=smoke.api(base,"/api/v4"+variables+"/FILE_VAR","Bearer "+owner)
            assert status==200 and json.loads(raw)["value"]=="file content\n"
            status,raw=smoke.api(base,"/api/v4"+variables+"/SECRET","Bearer "+owner)
            assert status==200 and json.loads(raw)["value"] is None
    print("PASS: maintainer ACL, scope disambiguation, encrypted and hidden values, push-time protection, YAML precedence, key integrity and decryption after recovery")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="ci-variables-") as tmp:
        exercise(Path(tmp))
