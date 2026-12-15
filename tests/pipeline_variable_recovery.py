"""Verify upgrade policy, ciphertext binding, concurrent policy edits and offline recovery of pipeline variables."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

import smoke


def exercise(root, old):
    env=os.environ.copy()
    before=root/"original"
    after=root/"restored"
    before.mkdir()
    after.mkdir()
    snapshot=root/"backup"
    role="ci_pipeline_variables_minimum_override_role"
    plain=secrets.token_hex(18)
    current=smoke.BINARY

    def api(base,path,method="GET",data=None,status=200):
        code,raw=smoke.api(base,"/api/v4"+path,"Bearer "+owner,method,data)
        assert code==status,(method,path,code,status)
        return json.loads(raw) if code<400 and raw else None

    with smoke.cluster(before,env) as db:
        env["DATABASE_URL"]=db
        def sql(query):
            return smoke.run("psql","-XAt",db,"-v","ON_ERROR_STOP=1","-c",query,env=env).stdout.decode().strip()
        smoke.BINARY=str(old)
        try:
            owner=smoke.run(old,"create-user","owner",env=env).stdout.decode().strip()
            with smoke.application(before,env) as base:
                p=api(base,"/projects","POST",{"name":"from-old","initialize_with_readme":True},201)
                scope="/projects/"+str(p["id"])
                api(base,scope+"/repository/commits","POST",{"branch":"topic","start_branch":"main","commit_message":"Variables",
                    "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":"test: {script: echo checked}\n"}]},201)
                row=api(base,scope+"/pipeline","POST",{"ref":"topic"},201)
        finally:
            smoke.BINARY=current
        contents={"ref":"topic","variables":[{"key":"KEEP","value":plain}]}
        with smoke.application(before,env) as base:
            assert api(base,scope)[role]=="no_one_allowed"
            assert api(base,scope+"/pipelines/"+str(row["id"])+"/variables")==[]
            api(base,scope+"/pipeline","POST",contents,400)
            assert api(base,scope,"PUT",{role:"owner"})[role]=="owner"
            first,second=[api(base,scope+"/pipeline","POST",contents,201)["id"] for _ in range(2)]
            path=scope+"/pipelines/"+str(first)+"/variables"
            def cipher(number):
                return sql(f"SELECT encode(encrypted_value,'hex') FROM ci_pipeline_variables WHERE pipeline_id={number}")
            a,b=cipher(first),cipher(second)
            assert a!=b and plain.encode() not in bytes.fromhex(a)
            api(base,scope+"/variables","POST",{"key":"KEEP","value":plain},201)
            project=sql("SELECT encode(encrypted_value,'hex') FROM ci_project_variables WHERE key='KEEP'")
            for wrong in (b,project):
                sql(f"UPDATE ci_pipeline_variables SET encrypted_value=decode('{wrong}','hex') WHERE pipeline_id={first}")
                api(base,path,status=500)
            sql(f"UPDATE ci_pipeline_variables SET encrypted_value=decode('{a}','hex') WHERE pipeline_id={first}")
            assert api(base,path)[0]["value"]==plain
            # Hold the update uncommitted until a real HTTP create is waiting on PostgreSQL.
            with subprocess.Popen(["psql","-XAtq",db,"-v","ON_ERROR_STOP=1"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE,text=True,env=env) as conn:
                conn.stdin.write("BEGIN; UPDATE projects SET pipeline_variable_role='no_one_allowed' WHERE name='from-old'; SELECT 'locked';\n")
                conn.stdin.flush()
                assert conn.stdout.readline().strip()=="locked"
                with ThreadPoolExecutor(1) as pool:
                    future=pool.submit(api,base,scope+"/pipeline","POST",contents,400)
                    deadline=time.monotonic()+8
                    try:
                        while sql("SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock' AND query LIKE '%SELECT pipeline_variable_role FROM projects%'")=="0":
                            if time.monotonic()>deadline:
                                raise TimeoutError("pipeline creation did not wait for policy")
                            time.sleep(.05)
                    finally:
                        conn.stdin.write("COMMIT;\n\\q\n")
                        conn.stdin.flush()
                    future.result(timeout=10)
                assert conn.wait(timeout=5)==0
            assert sql("SELECT count(*) FROM ci_pipeline_variables")=="2"
        smoke.run(current,"backup","--repos",before/"repos","--destination",snapshot,env=env)
        smoke.run(current,"verify-backup","--source",snapshot,"--git-fsck",env=env)
    with smoke.cluster(after,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(current,"restore","--source",snapshot,"--repos",after/"repos",env=env)
        with smoke.application(after,env) as base:
            assert api(base,scope)[role]=="no_one_allowed"
            assert api(base,path)[0]["value"]==plain
            assert api(base,scope+"/variables/KEEP")["value"]==plain
            api(base,scope+"/pipeline","POST",contents,400)
    print("PASS: old project kept overrides disabled, ciphertext bound to project and pipeline, creation serialized with policy update, restored variables and restrictions")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous",type=Path,required=True,help="Server binary preceding the pipeline-variable migration")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="recover-pipeline-vars-") as tmp:
        exercise(Path(tmp),args.previous.resolve())
