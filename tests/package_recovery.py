"""Exercise registry grants, concurrent publishing, actual browser downloads and offline recovery."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import secrets
import tempfile
import time
from urllib import error, request

import smoke


def exercise(root, browser):
    env = os.environ.copy()
    original, restored, backup = (root / path for path in ("source","restored","backup"))
    original.mkdir()
    restored.mkdir()
    tokens = {}
    stored = secrets.token_bytes(16389)
    snapshots = {}
    scope = ""

    def raw(base,path,user=None,method="GET",body=None,job=None):
        headers = {"PRIVATE-TOKEN":tokens[user]} if user else {}
        if job:
            headers["JOB-TOKEN"]=job
        if body is not None:
            headers["Content-Type"]="application/octet-stream"
        req = request.Request(base+"/api/v4"+path,method=method,data=body,headers=headers)
        try:
            with request.urlopen(req,timeout=20) as response:
                return response.status,response.read()
        except error.HTTPError as exc:
            return exc.code,exc.read()

    def api(base,path,method="GET",payload=None,user="owner",status=200):
        code,data=smoke.api(base,"/api/v4"+path,"Bearer "+tokens[user],method,payload)
        assert code==status,(path,code,status)
        return json.loads(data) if data else None

    def check_blobs(base,scope,snapshots,package):
        for id,data in snapshots.items():
            code,body=raw(base,f"{scope}/packages/{package}/package_files/{id}/download","reader")
            assert code==200 and body==data
        code,body=raw(base,scope+"/packages/generic/tool/1/storage/archive.bin","reader")
        assert code==200 and body==stored
        assert raw(base,scope+"/packages/generic/tool/1/storage/archive.bin","outsider")[0] in (403,404)

    with smoke.cluster(original,env) as db:
        env["DATABASE_URL"]=db
        for user in ("owner","reader","writer","outsider"):
            tokens[user]=smoke.run(smoke.BINARY,"create-user",user,env=env).stdout.decode().strip()
        with smoke.application(original,env) as base:
            def project(name,visibility="private"):
                return api(base,"/projects","POST",{"name":name,"visibility":visibility,"initialize_with_readme":True},status=201)
            demo=project("registry")
            other=project("other")
            public=project("public-registry","public")
            scope="/projects/"+str(demo["id"])
            member="/api/projects/owner/registry/members/"
            for user,role in (("reader","reader"),("writer","writer")):
                assert smoke.api(base,member+user,smoke.auth("owner",tokens["owner"]),"PUT",{"role":role})[0]==204
            target=scope+"/packages/generic/tool/1/"
            assert raw(base,target+"storage/archive.bin","reader","PUT",stored)[0]==403
            assert raw(base,target+"storage/archive.bin","writer","PUT",stored)[0]==201
            assert raw(base,target+"storage/archive.bin",None)[0] in (401,403,404)
            payloads=[secrets.token_bytes(257+i) for i in range(6)]
            def put(data):
                code,body=raw(base,target+"same.bin?select=package_file","writer","PUT",data)
                assert code==200
                value=json.loads(body)
                assert value["file_sha256"]==hashlib.sha256(data).hexdigest()
                return value["id"],data
            with ThreadPoolExecutor(6) as pool:
                snapshots=dict(pool.map(put,payloads))
            assert len(snapshots)==6
            rows=api(base,scope+"/packages",user="reader")
            assert len(rows)==1 and "delete_api_path" not in rows[0]["_links"]
            pkg=rows[0]["id"]
            assert raw(base,f"{scope}/packages/{pkg}","writer","DELETE")[0]==403
            check_blobs(base,scope,snapshots,pkg)
            public_scope=f"/projects/{public['id']}/packages/generic/public/1/readme"
            assert raw(base,public_scope,"owner","PUT",b"release notes")[0]==201
            assert raw(base,public_scope)==(200,b"release notes")
            assert raw(base,public_scope,"outsider","PUT",b"new")[0]==403
            assert raw(base,f"/projects/{other['id']}/packages/{pkg}/package_files","owner")[0]==404
            if browser:
                from playwright.sync_api import sync_playwright, expect
                from work_item_session import password, sign_in
                with sync_playwright() as driver:
                    client=driver.chromium.launch(executable_path=env.get("CHROMIUM"))
                    try:
                        page=client.new_page(locale="ru-RU")
                        sign_in(page,base,"reader",password(env,"reader"))
                        page.goto(base+"/owner/registry")
                        sidebar=page.get_by_test_id("super-sidebar")
                        sidebar.get_by_role("button",name="Развёртывание").click()
                        sidebar.get_by_role("link",name="Реестр пакетов").click()
                        page.get_by_test_id("details-link").filter(has_text="tool").click()
                        expect(page.get_by_role("heading",name="tool · 1")).to_be_visible()
                        with page.expect_download() as pending:
                            page.get_by_role("link",name="storage/archive.bin").click()
                        assert Path(pending.value.path()).read_bytes()==stored
                    finally:
                        client.close()
            config="publish: {script: echo publishing}"
            api(base,scope+"/repository/commits","POST",{"branch":"job","start_branch":"main","commit_message":"Publishing identity",
                "actions":[{"action":"create","file_path":".gitlab-ci.yml","content":config}]},status=201)
            until=time.monotonic()+20
            while not api(base,scope+"/jobs"):
                assert time.monotonic()<until
                time.sleep(.1)
            pipe=api(base,scope+"/pipeline","POST",{"ref":"job"},user="writer",status=201)
            # The original push is by owner. Remove it from the pending queue.
            for row in api(base,scope+"/pipelines?ref=job"):
                if row["id"]!=pipe["id"]:
                    api(base,f"{scope}/pipelines/{row['id']}/cancel","POST")
            runner=api(base,"/user/runners","POST",{"runner_type":"project_type","project_id":demo["id"],"run_untagged":True},status=201)
            status,body=smoke.api(base,"/api/v4/jobs/request",None,"POST",{"token":runner["token"],"system_id":"s_123456789012"})
            assert status==201
            job=json.loads(body)
            credential=job["token"]
            assert job["job_info"]["pipeline_id"]==pipe["id"]
            assert raw(base,target+"from-job","", "PUT",b"job",job=credential)[0]==201
            assert raw(base,public_scope,job=credential)==(200,b"release notes")
            assert smoke.api(base,member+"writer",smoke.auth("owner",tokens["owner"]),"PUT",{"role":"reader"})[0]==204
            assert raw(base,target+"from-job",method="PUT",body=b"denied",job=credential)[0]==403
            assert raw(base,target+"from-job",job=credential)==(200,b"job")
            api(base,f"{scope}/jobs/{job['id']}/cancel","POST",status=201)
            assert raw(base,target+"from-job",job=credential)[0] in (401,403,404)
        smoke.run(smoke.BINARY,"backup","--repos",original/"repos","--destination",backup,env=env)
        smoke.run(smoke.BINARY,"verify-backup","--source",backup,"--git-fsck",env=env)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--source",backup,"--repos",restored/"repos",env=env)
        with smoke.application(restored,env) as base:
            check_blobs(base,scope,snapshots,pkg)
            assert raw(base,public_scope)==(200,b"release notes")
            assert raw(base,target+"from-job",job=credential)[0] in (401,403,404)
            assert raw(base,target+"after-restore","writer","PUT",b"new")[0]==403
    print("PASS: public and private access, six simultaneous uploads, file IDs and bytes, live role and job-token expiry, verified offline restore")
    if browser:
        print("PASS: Chromium followed the package permalink and downloaded the exact nested binary")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser",action="store_true")
    opts=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="package-recovery-") as tmp:
        exercise(Path(tmp),opts.browser)
