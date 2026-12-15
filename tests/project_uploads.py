"""Authorize project Markdown uploads, render a real attachment, import an extracted CE export, and restore a backup."""
import argparse
import binascii
import hashlib
import http.client
import json
import os
import re
from pathlib import Path
import secrets
import struct
import tempfile
from urllib.parse import urlsplit
import zlib

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def png():
    def chunk(kind,data):
        return struct.pack(">I",len(data))+kind+data+struct.pack(">I",binascii.crc32(kind+data))
    return (b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",1,1,8,2,0,0,0))+
            chunk(b"IDAT",zlib.compress(b"\0\xff\0\0"))+chunk(b"IEND",b""))


def request(base,path,user=None,method="GET",data=None,content_type=None):
    server=urlsplit(base)
    conn=http.client.HTTPConnection(server.hostname,server.port,timeout=20)
    headers={"Authorization":"Bearer "+user} if user else {}
    if content_type:headers["Content-Type"]=content_type
    try:
        conn.request(method,path,data,headers)
        response=conn.getresponse()
        return response.status,response.read(),response.headers
    finally:
        conn.close()


def upload(base,path,user,files):
    boundary=secrets.token_hex(16)
    body=bytearray()
    for name,data in files:
        body.extend(f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\nContent-Type: application/octet-stream\r\n\r\n'.encode())
        body.extend(data+b"\r\n")
    body.extend(f"--{boundary}--\r\n".encode())
    return request(base,path,user,"POST",body,"multipart/form-data; boundary="+boundary)


def checks(root,env,source,browser):
    image=png()
    if source is None:
        source=root/"ce-export"/"uploads"
        folder=source/("a"*32)
        folder.mkdir(parents=True)
        (folder/"diagram.png").write_bytes(image)
    source=source.resolve()
    relative=next(f.relative_to(source) for f in sorted(source.glob("*/*")) if f.is_file())
    original=(source/relative).read_bytes()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        users={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","reader","visitor")}
        owner,reader,visitor=users.values()
        def api(base,path,method="GET",body=None,expected=200,user=owner):
            status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+user if user else None,method,body)
            assert status==expected,(method,path,status,expected)
            return json.loads(raw) if raw else None
        with smoke.application(root,env) as base:
            project=api(base,"/projects","POST",{"name":"attachments","visibility":"private"},201)
            repo="/projects/"+str(project["id"])
            url="/api/v4"+repo+"/uploads"

            def assert_upload_usage(expected):
                stats = api(base, repo+"?statistics=true")["statistics"]
                assert stats["uploads_size"] == expected, stats
                assert stats["storage_size"] == sum(stats[key] for key in (
                    "repository_size", "lfs_objects_size", "job_artifacts_size",
                    "packages_size", "wiki_size", "uploads_size",
                )), stats

            assert_upload_usage(0)
            reviewer=api(base,"/user",user=reader)
            api(base,repo+"/members","POST",{"user_id":reviewer["id"],"access_level":20},201)
            issue=api(base,repo+"/issues","POST",{"title":"Document with attachments"},201)
            issue_api=repo+"/issues/"+str(issue["iid"])
            status,raw,_=upload(base,url,reader,[("A Test.png",image)])
            assert status==201,(status,raw)
            stored=json.loads(raw)
            assert stored["alt"]=="A_Test" and stored["url"].endswith("/A_Test.png")
            assert stored["markdown"]==f'![A_Test]({stored["url"]})' and stored["full_path"]=="/-/project/"+str(project["id"])+stored["url"]
            admin=url+"/"+str(stored["id"])
            known="/api/v4"+repo+stored["url"]
            for path in (admin,known,stored["full_path"],"/owner/attachments"+stored["url"]):
                assert request(base,path,visitor)[0]==404 and request(base,path)[0]==404
            for path in (url,admin):
                assert request(base,path,reader)[0]==403
            assert request(base,known,reader)[:2]==(200,image)
            assert request(base,admin,owner)[:2]==(200,image)
            status,body,headers=request(base,stored["full_path"],reader)
            assert (status,body,headers["content-type"])==(200,image,"image/png")
            assert headers["cache-control"]=="private, no-store"
            assert request(base,"/owner/attachments"+stored["url"],reader)[:2]==(200,image)
            meta=api(base,repo+"/uploads")[0]
            assert (meta["id"],meta["size"],meta["filename"],meta["uploaded_by"]["username"])==(stored["id"],len(image),"A_Test.png","reader")
            assert_upload_usage(len(image))
            api(base,issue_api+"/notes","POST",{"body":stored["markdown"]},201)
            assert upload(base,url,owner,[("first",b"x"),("second",b"y")])[0]==400
            assert len(api(base,repo+"/uploads"))==1
            assert_upload_usage(len(image))
            other=b"abc"*200000
            status,raw,_=upload(base,url,owner,[("sample.txt",other)])
            assert status==201
            text=json.loads(raw)
            assert text["markdown"]==f'[sample.txt]({text["url"]})'
            assert request(base,text["full_path"],reader)[:2]==(200,other)
            assert_upload_usage(len(image)+len(other))
            assert request(base,"/api/v4"+repo+text["url"],reader,"DELETE")[0]==403
            assert request(base,"/api/v4"+repo+text["url"],owner,"DELETE")[0]==204
            assert request(base,text["full_path"],reader)[0]==404
            assert_upload_usage(len(image))
            if browser:
                with sync_playwright() as p:
                    chromium=p.chromium.launch(executable_path=env["CHROMIUM"])
                    page=chromium.new_page(locale="en-US")
                    work_item_session.sign_in(page,base,"owner",work_item_session.password(env,"owner"))
                    page.goto(base+"/owner/attachments/-/work_items/"+str(issue["iid"]))
                    image_node=page.get_by_test_id("work-item-note-body").locator("img")
                    expect(image_node).to_be_visible()
                    image_node.scroll_into_view_if_needed()
                    expect(image_node).to_have_js_property("naturalWidth",1)
                    page.locator("#issue-note-body").fill("Another image\n")
                    page.locator(".dz-hidden-input").set_input_files({"name":"stock.png","mimeType":"image/png","buffer":image})
                    expect(page.locator("#issue-note-body")).to_have_value(re.compile(r"Another image\s*!\[stock\]\(/uploads/"))
                    page.get_by_test_id("confirm-button").click()
                    expect(page.get_by_test_id("work-item-note-body").locator("img")).to_have_count(2)
                    page.get_by_test_id("work-item-filter").click()
                    page.get_by_test_id("listbox-item-ONLY_HISTORY").click()
                    expect(page.get_by_test_id("work-item-note-body").first).not_to_be_visible()
                    chromium.close()
            import_cmd=(smoke.BINARY,"import-uploads","--owner","owner","--name","attachments","--source",source)
            result=json.loads(smoke.run(*import_cmd,env=env).stdout)
            assert result["imported"]>=1
            rerun=json.loads(smoke.run(*import_cmd,env=env).stdout)
            assert rerun=={"imported":0,"matched":result["imported"],"locally_deleted":0}
            imported="/-/project/"+str(project["id"])+"/uploads/"+relative.as_posix()
            assert request(base,imported,reader)[:2]==(200,original)
            assert request(base,imported,visitor)[0]==404
            manifest = root / "upload-identities.ndjson"
            users = root / "upload-users.tsv"
            users.write_text("789\treader\n")
            metadata = {
                "project_id": 432, "id": 800, "secret": relative.parts[0],
                "filename": relative.name, "sha256": hashlib.sha256(original).hexdigest(),
                "created_at": "2025-03-04T05:06:07Z", "uploaded_by": 789,
            }
            identity_cmd = (*import_cmd, "--metadata", manifest, "--source-project", "432", "--users", users)
            manifest.write_text(json.dumps(metadata | {"id": stored["id"]}) + "\n")
            collision = smoke.run(*identity_cmd, env=env, check=False)
            assert collision.returncode and b"identifies another attachment" in collision.stderr
            assert request(base, admin, owner)[:2] == (200, image)
            manifest.write_text(json.dumps(metadata | {"sha256": "0" * 64}) + "\n")
            tampered = smoke.run(*identity_cmd, env=env, check=False)
            assert tampered.returncode and b"checksum differs" in tampered.stderr
            numeric_import = url + "/" + str(metadata["id"])
            assert request(base, numeric_import, owner)[0] == 404
            manifest.write_text(json.dumps(metadata) + "\n")
            for _ in range(2):
                assert json.loads(smoke.run(*identity_cmd, env=env).stdout) == rerun
            imported_row = next(row for row in api(base, repo + "/uploads") if row["id"] == metadata["id"])
            assert imported_row["created_at"] == metadata["created_at"]
            assert imported_row["uploaded_by"]["username"] == "reader"
            assert request(base, numeric_import, owner)[:2] == (200, original)
            assert request(base, numeric_import, reader)[0] == 403
            assert request(base, numeric_import, visitor)[0] == 404
            status, new_upload, _ = upload(base, url, owner, [("after-import.txt", b"new upload")])
            assert status == 201 and json.loads(new_upload)["id"] > metadata["id"]
        snap=root/"backup"
        smoke.run(smoke.BINARY,"backup","--repos",root/"repos","--destination",snap,env=env)
        fresh=root/"restored"
        fresh.mkdir()
        with smoke.cluster(fresh,env) as restore_db:
            env2=env|{"DATABASE_URL":restore_db}
            smoke.run(smoke.BINARY,"restore","--source",snap,"--repos",fresh/"repos",env=env2)
            with smoke.application(fresh,env2) as base:
                assert request(base,stored["full_path"],reader)[:2]==(200,image)
                assert request(base,imported,reader)[:2]==(200,original)
                assert request(base,imported,visitor)[0]==404
                assert any(note["body"]==stored["markdown"] for note in api(base,issue_api+"/notes"))
                assert request(base, numeric_import, owner)[:2] == (200, original)
                assert request(base, numeric_import, owner, "DELETE")[0] == 204
                assert json.loads(smoke.run(*identity_cmd, env=env2).stdout)["locally_deleted"] == 1
                assert request(base, numeric_import, owner)[0] == 404
                assert request(base,imported,reader)[0]==404
                api(base,repo+"/members/"+str(reviewer["id"]),"DELETE",expected=204)
                assert request(base,stored["full_path"],reader)[0]==404
                api(base,repo+"/archive","POST",expected=201)
                assert upload(base,url,owner,[("blocked.txt",b"x")])[0] in (403,409)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--ce-export-uploads",type=Path)
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-uploads-") as tmp:checks(Path(tmp),os.environ.copy(),args.ce_export_uploads,args.browser)
    print("PASS: project uploads CRUD, visibility and revocation, multi-chunk reads, storage accounting, CE import and identity replay, offline backup/restore"+
          (", Chromium attachment comment" if args.browser else ""))
