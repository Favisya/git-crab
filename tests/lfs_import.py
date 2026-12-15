#!/usr/bin/env python3
"""Migrate historical pointers, project-scoped GitLab storage and a local Git LFS cache."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

import lfs
import smoke


def export_manifest(dsn, env, old_oid, old_size, head_oid, head_size, foreign):
    # Match the relevant CE columns, with legacy project links, other repository types and another project.
    schema = """
        CREATE SCHEMA source_gitlab;
        SET search_path TO source_gitlab;
        CREATE TABLE lfs_objects (id bigint, oid text, size bigint);
        CREATE TABLE lfs_objects_projects (lfs_object_id bigint, project_id bigint, repository_type smallint);
        INSERT INTO lfs_objects VALUES (1, :'old', :old_size), (2, :'head', :head_size), (3, :'foreign', 7);
        INSERT INTO lfs_objects_projects VALUES (1,123,NULL), (2,123,0), (2,123,NULL),
            (3,123,1), (3,123,2), (3,456,0);
    """
    subprocess.run(["psql", "-Xq", "-v", "ON_ERROR_STOP=1", "-v", "old="+old_oid,
                    "-v", "old_size="+str(old_size), "-v", "head="+head_oid, "-v", "head_size="+str(head_size),
                    "-v", "foreign="+foreign, dsn], input=schema, text=True, env=env, check=True)
    script=Path(__file__).resolve().parents[1]/"scripts"/"export-lfs-manifest.sql"
    return smoke.run("psql", "-Xq", "-v", "ON_ERROR_STOP=1", "-v", "project_id=123", dsn, "-f", script,
                     env=env|{"PGOPTIONS":"-c search_path=source_gitlab -c default_transaction_read_only=on"}).stdout


def exercise(root, env):
    env=env|{"GIT_CONFIG_GLOBAL":str(root/"gitconfig"),"GIT_CONFIG_NOSYSTEM":"1","GIT_TERMINAL_PROMPT":"0",
             "GIT_AUTHOR_NAME":"LFS","GIT_AUTHOR_EMAIL":"test@example.invalid",
             "GIT_COMMITTER_NAME":"LFS","GIT_COMMITTER_EMAIL":"test@example.invalid"}
    helper=root/"credential-test"
    helper.write_text('#!/bin/sh\nif [ "$1" = get ]; then printf "username=alice\\npassword=%s\\n" "$FIXTURE_TOKEN"; fi\n')
    helper.chmod(0o700)
    smoke.git(env,"config","--global","credential.helper",str(helper))
    smoke.git(env,"lfs","install","--skip-repo")
    source=root/"source"
    smoke.git(env,"init","-b","main",str(source))
    smoke.git(env,"lfs","track","*.bin",cwd=source)
    old=b"preserve the historical asset"
    big=(b"large binary for restart\0"*1024)*1024
    (source/"asset.bin").write_bytes(old)
    smoke.git(env,"add",".",cwd=source)
    smoke.git(env,"commit","-m","Old LFS object",cwd=source)
    smoke.git(env,"tag","release-one",cwd=source)
    (source/"asset.bin").write_bytes(big)
    smoke.git(env,"commit","-am","New LFS object",cwd=source)
    bare=root/"source.git"
    smoke.git(env,"clone","--bare",str(source),str(bare))
    old_oid,large_oid=(hashlib.sha256(b).hexdigest() for b in (old,big))
    cache=source/".git"/"lfs"/"objects"
    shared=root/"gitlab-store"
    bogus=b"belongs to a different project"
    foreign=hashlib.sha256(bogus).hexdigest()
    def path(store,oid,tail):
        return store/oid[:2]/oid[2:4]/(oid[4:] if tail else oid)
    for oid in [old_oid,large_oid,foreign]:
        obj=path(shared,oid,True)
        obj.parent.mkdir(parents=True,exist_ok=True)
        if oid==foreign: obj.write_bytes(bogus)
        else: shutil.copyfile(path(cache,oid,False),obj)

    manifest=root/"authorized.tsv"
    lines={oid:f"{oid}\t{size}\n" for oid,size in [(old_oid,len(old)),(large_oid,len(big))]}
    with smoke.cluster(root,env) as dsn:
        env=env|{"DATABASE_URL":dsn}
        owner_token=smoke.run(smoke.BINARY,"create-user","alice",env=env).stdout.decode().strip()
        auth=smoke.auth("alice",owner_token)
        outsider=smoke.auth("outsider",smoke.run(smoke.BINARY,"create-user","outsider",env=env).stdout.decode().strip())
        repos=root/"repos"
        with smoke.application(root,env) as base:
            for name in ["client","gitlab"]:
                smoke.run(smoke.BINARY,"import-repository","--owner","alice","--name",name,
                          "--repos",repos,"--source",bare,env=env)
            def command(name):
                return [smoke.BINARY,"import-lfs","--owner","alice","--name",name,"--repos",repos]
            client=command("client")+["--source",cache]
            gitlab=command("gitlab")+["--source",shared,"--layout","gitlab","--manifest",manifest]
            def denied(args,needle):
                result=smoke.run(*args,env=env,check=False)
                assert result.returncode and needle in result.stderr, result.stderr[-400:]
            denied(gitlab[:-2],b"--manifest")
            manifest.write_text(lines[old_oid])
            denied(gitlab,b"manifest does not authorize")
            exported=export_manifest(dsn,env,old_oid,len(old),large_oid,len(big),foreign)
            assert exported.decode().splitlines()==sorted(row.rstrip() for row in lines.values())
            manifest.write_bytes(exported)
            objects=base+"/alice/gitlab.git/info/lfs/objects/"
            assert lfs.request(objects+old_oid,auth)[0]==404
            # File is the right length, but its bytes disagree with its Git pointer.
            path(shared,old_oid,True).write_bytes(b"x"*len(old))
            denied(gitlab,b"SHA-256 mismatch")
            assert lfs.request(objects+old_oid,auth)[0]==404
            path(shared,old_oid,True).write_bytes(b"x")
            denied(gitlab,b"size mismatch")
            path(shared,old_oid,True).write_bytes(old)
            assert smoke.run(*gitlab,env=env).returncode==0
            assert lfs.request(objects+old_oid,auth)[2]==old
            assert lfs.request(objects+old_oid,outsider)[0]==404
            assert lfs.request(objects+foreign,auth)[0]==404
            assert lfs.request(base+"/alice/client.git/info/lfs/objects/"+old_oid,auth)[0]==404

            # Kill the CLI while streaming the new object. It must remain invisible to HTTP.
            process=subprocess.Popen(client,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
            try:
                end=time.monotonic()+12
                while time.monotonic()<end and process.poll() is None:
                    if any(f.stat().st_size>131072 for f in repos.glob(".forge-lfs-incoming/import-*")):
                        process.kill()
                        break
                    time.sleep(.002)
                assert process.wait(timeout=5)<0, "did not interrupt the active object copy"
            finally:
                if process.poll() is None: process.kill()
                process.wait(timeout=5)
                process.stderr.close()
            assert lfs.request(base+"/alice/client.git/info/lfs/objects/"+large_oid,auth)[0]==404
            with ThreadPoolExecutor(2) as pool:
                jobs=[pool.submit(smoke.run,*client,env=env) for _ in range(2)]
                lines_out=[job.result().stdout for job in jobs]
                assert any(b"0 copied, 2 already verified" in out for out in lines_out),lines_out
            assert not list(repos.glob(".forge-lfs-incoming/import-*"))
            for name in ["client","gitlab"]:
                smoke.run(smoke.BINARY,"check-lfs","--owner","alice","--name",name,"--repos",repos,env=env)
                copy=root/(name+"-fresh")
                client_env=env|{"FIXTURE_TOKEN":owner_token}
                smoke.git(client_env,"clone",base+"/alice/"+name+".git",str(copy))
                assert (copy/"asset.bin").read_bytes()==big
                smoke.git(client_env,"checkout","--detach","release-one",cwd=copy)
                assert (copy/"asset.bin").read_bytes()==old
                smoke.git(client_env,"lfs","fsck",cwd=copy)
                smoke.git(client_env,"fsck","--full",cwd=copy)
            stored=next(repos.glob("*.git/forge-lfs/"+old_oid[:2]+"/"+old_oid[2:]))
            stored.write_bytes(b"?"*len(old))
            candidates=[smoke.run(*args,env=env,check=False) for args in [client,gitlab]]
            assert sum(r.returncode!=0 and b"verify existing" in r.stderr for r in candidates)==1
            assert stored.read_bytes()==b"?"*len(old)
    print("PASS: local GitLab manifest and client cache, wrong digest and size, interrupted and concurrent import, isolated projects, fresh LFS clones at current and historical refs")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-import-lfs-") as tmp:
        exercise(Path(tmp),os.environ.copy())
