"""Interrupt a restore after file publication and recover without replacing existing files."""
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import time

import gitlab
import smoke


def exercise(root):
    live, fresh = root/"live", root/"fresh"
    live.mkdir()
    fresh.mkdir()
    env=os.environ.copy()
    snapshot=root/"backup"
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(live,env) as base:
            client=gitlab.Gitlab(base,private_token=token)
            project=client.projects.create({"name":"saved","initialize_with_readme":True})
            tip=smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=auth).stdout.split()[0]
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",snapshot,env=env)
    scripts=root/"bin"
    scripts.mkdir()
    waiting,release,exited=(root/s for s in ("pg-restore-ready","pg-restore-continue","child-ended"))
    real=shutil.which("pg_restore")
    wrapped=scripts/"pg_restore"
    q=lambda path:shlex.quote(str(path))
    wrapped.write_text(f"""#!/bin/sh
case "$1" in
  --file=*) exec {q(real)} "$@" ;;
esac
touch {q(waiting)}
for n in $(seq 1 600); do [ -f {q(release)} ] && break; sleep .05; done
touch {q(exited)}
exit 71
""")
    wrapped.chmod(0o700)
    destination=fresh/"repos"
    with smoke.cluster(fresh,env) as db:
        env["DATABASE_URL"]=db
        args=[smoke.BINARY,"restore","--source",snapshot,"--repos",destination]
        def sql(query):
            return smoke.run("psql","-XAtq","-v","ON_ERROR_STOP=1",db,"-c",query,env=env).stdout.strip()
        log=root/"restore.log"
        with log.open("wb") as out, subprocess.Popen(args,env=env|{"PATH":str(scripts)+":"+env["PATH"]},
                                                     stdout=out,stderr=out) as service:
            try:
                smoke.wait_for(waiting.is_file,service,log)
                assert destination.is_dir() and list(destination.glob("*.git"))
                service.kill()
                service.wait(timeout=5)
                retry=smoke.run(*args,"--resume",env=env,check=False)
                assert retry.returncode and b"repository directory is in use" in retry.stderr,retry.stderr
                assert sql("SELECT count(*) FROM pg_tables WHERE schemaname='public'")==b"0"
            finally:
                release.touch()
        for _ in range(200):
            if exited.exists():
                break
            time.sleep(.025)
        assert exited.exists()
        assert smoke.run(*args,env=env,check=False).returncode
        # Resume cannot silently trust an altered ref or an unrelated file.
        ref=next(destination.glob("*.git/HEAD"))
        original=ref.read_bytes()
        ref.write_bytes(original+b"modified")
        assert b"differs from snapshot" in smoke.run(*args,"--resume",env=env,check=False).stderr
        assert ref.read_bytes()==original+b"modified"
        ref.write_bytes(original)
        extra=destination/"unrelated"
        extra.write_text("preserve this file")
        assert b"unlisted entry" in smoke.run(*args,"--resume",env=env,check=False).stderr
        assert extra.read_text()=="preserve this file"
        extra.unlink()
        # A real role without CREATE cannot load the dump. PostgreSQL rolls back,
        # then the same operator can retry after correcting the database privilege.
        sql("CREATE ROLE loader LOGIN; REVOKE CREATE ON SCHEMA public FROM PUBLIC")
        loader=env|{"DATABASE_URL":"postgresql://loader@"+db.partition("@")[2]}
        denied=smoke.run(*args,"--resume",env=loader,check=False)
        assert denied.returncode and b"permission denied" in denied.stderr,denied.stderr
        assert sql("SELECT count(*) FROM pg_tables WHERE schemaname='public'")==b"0"
        sql("GRANT CREATE ON SCHEMA public TO loader")
        smoke.run(*args,"--resume",env=loader)
        assert b"empty database" in smoke.run(*args,"--resume",env=env,check=False).stderr
        with smoke.application(fresh,env,repos=destination) as base:
            repo=gitlab.Gitlab(base,private_token=token).projects.get(project.id)
            assert smoke.git(env,"ls-remote",repo.http_url_to_repo,"HEAD",credentials=auth).stdout.split()[0]==tip
    print("PASS: PostgreSQL child retains file lock after supervisor death; mismatched storage and occupied DB stay untouched; real SQL permission failure rolls back and retry restores original Git SHA")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-restore-interruption-") as tmp:
        exercise(Path(tmp))
