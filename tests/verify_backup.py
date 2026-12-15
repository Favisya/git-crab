"""Check a backup on its own, reject incomplete storage, and restore the same Git history."""
import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile

import gitlab
import smoke


def exercise(root):
    live, restored = root/"live", root/"restored"
    live.mkdir()
    restored.mkdir()
    snapshot=root/"-2026-snapshot"
    env=os.environ.copy()
    def cli(*args,check=True):
        return smoke.run(smoke.BINARY,*args,env=env,check=check)
    def verify(path,deep=False,ok=True):
        args=[smoke.BINARY,"verify-backup","--source",path]
        if deep:
            args.append("--git-fsck")
        offline={k:v for k,v in env.items() if k!="DATABASE_URL"}
        result=smoke.run(*args,env=offline,check=ok)
        if ok:
            return json.loads(result.stdout)
        assert result.returncode
        return result.stderr
    def state(path):
        return {f.relative_to(path):(f.stat().st_size,f.stat().st_mtime_ns,stat.S_IMODE(f.stat().st_mode))
                for f in path.rglob("*")}
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        token=cli("create-user","owner").stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(live,env) as base:
            owner=gitlab.Gitlab(base,private_token=token)
            project=owner.projects.create({"name":"project","initialize_with_readme":True})
            oid=smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=auth).stdout.split()[0]
        cli("backup","--repos",live/"repos","--destination",snapshot)
        before=state(snapshot)
        result=verify(snapshot,True)
        assert result["repositories"]==1 and result["git_fsck"] and result["version"]==1 and result["ssh_host_key"]
        assert result["database_schema"]>=42 and result["pending_reviews"]==0 and state(snapshot)==before
        # A readable snapshot can still contain a repository that was already damaged on disk.
        bare=next((live/"repos").glob("*.git"))
        (bare/"refs/heads/incomplete").write_text("f"*40+"\n")
        cli("backup","--repos",live/"repos","--destination",root/"broken-git")
        assert verify(root/"broken-git")["repositories"]==1
        assert b"Git integrity check failed" in verify(root/"broken-git",True,False)
    manifest=snapshot/"manifest.json"
    original=manifest.read_bytes()
    metadata=json.loads(original)
    # A backup prepared by an older release has no schema field.
    old={k:v for k,v in metadata.items() if k!="database_schema"}
    manifest.write_text(json.dumps(old))
    assert verify(snapshot)["database_schema"] is None
    manifest.write_bytes(original)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        destination=restored/"projects"
        def rejected_restore():
            result=cli("restore","--source",snapshot,"--repos",destination,check=False)
            assert result.returncode and not destination.exists() and not list(restored.glob(".forge-restore-*"))
            count=smoke.run("psql","-XAtq",db,"-c","SELECT count(*) FROM pg_tables WHERE schemaname='public'",env=env).stdout.strip()
            assert count==b"0"
        manifest.write_text(json.dumps(metadata|{"database_schema":9999999}))
        rejected_restore()
        manifest.write_text(json.dumps(metadata|{"repositories":metadata["repositories"]*2}))
        assert b"duplicate" in verify(snapshot,ok=False)
        rejected_restore()
        manifest.write_bytes(original)
        unlisted=snapshot/"repositories/extra"
        unlisted.mkdir()
        assert b"unlisted" in verify(snapshot,ok=False)
        rejected_restore()
        unlisted.rmdir()
        repo=next((snapshot/"repositories").iterdir())
        head=repo/"HEAD"
        previous=head.read_bytes()
        head.write_bytes(previous+b"changed")
        assert b"checksum mismatch" in verify(snapshot,ok=False)
        rejected_restore()
        head.write_bytes(previous)
        key=snapshot/"ssh-host-key"
        key.rename(root/"held-key")
        key.symlink_to(root/"held-key")
        verify(snapshot,ok=False)
        rejected_restore()
        key.unlink()
        (root/"held-key").rename(key)
        dump=snapshot/"database.dump"
        dump.rename(root/"held-dump")
        dump.write_bytes(b"incomplete custom dump")
        manifest.write_text(json.dumps(metadata|{"database_sha256":hashlib.sha256(dump.read_bytes()).hexdigest()}))
        assert b"PostgreSQL archive" in verify(snapshot,ok=False)
        rejected_restore()
        (root/"held-dump").replace(dump)
        manifest.write_bytes(original)
        destination.mkdir()
        sentinel=destination/"keep"
        sentinel.write_text("existing data")
        assert cli("restore","--source",snapshot,"--repos",destination,check=False).returncode
        assert sentinel.read_text()=="existing data"
        sentinel.unlink()
        destination.rmdir()
        verify(snapshot,True)
        # A relative snapshot name can begin with a hyphen.
        smoke.run(smoke.BINARY,"restore",f"--source={snapshot.name}","--repos",destination,
                  env=env,cwd=root)
        assert stat.S_IMODE(destination.stat().st_mode)==0o700
        with smoke.application(restored,env,repos=destination) as base:
            current=gitlab.Gitlab(base,private_token=token).projects.get(project.id)
            assert smoke.git(env,"ls-remote",current.http_url_to_repo,"HEAD",credentials=auth).stdout.split()[0]==oid
    print("PASS: disconnected archive verification, checked schema and inventory, Git fsck, corrupt dump/content rejected before publication, retry to same path restores exact refs")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-verify-backup-") as tmp:
        exercise(Path(tmp))
