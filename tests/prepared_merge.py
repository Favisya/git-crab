#!/usr/bin/env python3
"""Stop a server after preparing SQL but before its real Git child updates refs."""
import concurrent.futures
import fcntl
import http.client
import json
import os
from pathlib import Path
import shlex
import shutil
import tempfile

import issue_recovery
import smoke


def exercise(root,env):
    shim=root/"bin"
    shim.mkdir()
    gate, captured, release, outcome = (root/name for name in ("armed","captured","release","old-result"))
    real=shlex.quote(shutil.which("git"))
    # Hold only the actual update-ref command of the obsolete server. The held
    # child consumes exactly what the server wrote, then runs the original Git.
    script = f"""#!/bin/sh
if [ "$3" = update-ref ] && [ -f {shlex.quote(str(gate))} ]; then
    cat > {shlex.quote(str(captured))}.tmp
    mv {shlex.quote(str(captured))}.tmp {shlex.quote(str(captured))}
    for i in $(seq 1 600); do
        [ -f {shlex.quote(str(release))} ] && break
        sleep 0.05
    done
    {real} "$@" < {shlex.quote(str(captured))}
    code=$?
    echo "$code" > {shlex.quote(str(outcome))}
    exit "$code"
fi
exec {real} "$@"
"""
    (shim/"git").write_text(script)
    (shim/"git").chmod(0o700)
    env=env|{"GIT_AUTHOR_NAME":"Merge","GIT_AUTHOR_EMAIL":"test@example.invalid",
             "GIT_COMMITTER_NAME":"Merge","GIT_COMMITTER_EMAIL":"test@example.invalid"}
    with smoke.cluster(root,env) as dsn:
        native=env|{"DATABASE_URL":dsn}
        wrapped=native|{"PATH":str(shim)+":"+native["PATH"]}
        auth=smoke.auth("alice",smoke.run(smoke.BINARY,"create-user","alice",env=native).stdout.decode().strip())
        def sql(query):
            return smoke.run("psql","-XAtq",dsn,"-c",query,env=native).stdout.decode().strip()
        issues="/api/v4/projects/alice%2Fdemo/issues"
        mrs="/api/v4/projects/alice%2Fdemo/merge_requests"
        try:
            with issue_recovery.server(root,wrapped) as (proc,base):
                assert smoke.api(base,"/api/projects",auth,"POST",{"name":"demo"})[0]==201
                remote=base+"/alice/demo.git"
                local=root/"seed"
                smoke.git(native,"init","-b","main",str(local))
                smoke.git(native,"commit","--allow-empty","-m","Base",cwd=local)
                first=smoke.git(native,"rev-parse","HEAD",cwd=local).stdout.decode().strip()
                smoke.git(native,"push",remote,"main",cwd=local,credentials=auth)
                smoke.git(native,"commit","--allow-empty","-m","Fixes #1",cwd=local)
                head=smoke.git(native,"rev-parse","HEAD",cwd=local).stdout.decode().strip()
                smoke.git(native,"push",remote,"HEAD:refs/heads/feature",cwd=local,credentials=auth)
                assert smoke.api(base,issues,auth,"POST",{"title":"Unmerged issue"})[0]==201
                status,body=smoke.api(base,mrs,auth,"POST",{"title":"Resolve issue","source_branch":"feature","target_branch":"main"})
                assert status==201
                mr=mrs+"/"+str(json.loads(body)["iid"])
                gate.touch()
                with concurrent.futures.ThreadPoolExecutor(1) as pool:
                    attempt=pool.submit(smoke.api,base,mr+"/merge",auth,"PUT",{"sha":head,"should_remove_source_branch":True})
                    smoke.wait_for(captured.is_file,proc,root/"closure-server.log")
                    assert "verify refs/forge/merge-generations/" in captured.read_text()
                    assert sql("SELECT count(*) FROM merge_issue_jobs WHERE guarded")=="1"
                    proc.kill()
                    proc.wait(timeout=5)
                    # The delayed child inherits the exact policy lock checked before deletion.
                    bare,=(root/"repos").glob("*.git")
                    directory=os.open(bare,os.O_RDONLY)
                    try:
                        try:
                            fcntl.flock(directory,fcntl.LOCK_EX|fcntl.LOCK_NB)
                        except BlockingIOError:
                            pass
                        else:
                            raise AssertionError("Git lost its policy lock when the server died")
                    finally:
                        os.close(directory)
                    with (bare/"forge-discussion-policy.lock").open("rb") as discussion_guard:
                        try:
                            fcntl.flock(discussion_guard,fcntl.LOCK_SH|fcntl.LOCK_NB)
                        except BlockingIOError:
                            pass
                        else:
                            raise AssertionError("Git lost the discussion merge policy when the server died")
                    try:
                        attempt.result(timeout=5)
                        raise AssertionError("HTTP connection unexpectedly survived SIGKILL")
                    except (http.client.RemoteDisconnected,ConnectionResetError):
                        pass
            with issue_recovery.server(root,native) as (proc,base):
                assert sql("SELECT count(*) FROM merge_issue_jobs")=="0"
                assert json.loads(smoke.api(base,issues+"/1",auth)[1])["state"]=="opened"
                release.touch()
                smoke.wait_for(lambda:outcome.is_file() and bool(outcome.read_text().strip()),proc,root/"closure-server.log")
                assert outcome.read_text().strip()!="0"
                bare,=(root/"repos").glob("*.git")
                assert smoke.git(native,"--git-dir",str(bare),"rev-parse","main").stdout.decode().strip()==first
                assert smoke.git(native,"--git-dir",str(bare),"rev-parse","feature").stdout.decode().strip()==head
                assert smoke.api(base,mr+"/merge",auth,"PUT",{"sha":head,"should_remove_source_branch":True})[0]==200
                assert json.loads(smoke.api(base,issues+"/1",auth)[1])["state"]=="closed"
                assert smoke.git(native,"--git-dir",str(bare),"for-each-ref","refs/forge/merge-generations").stdout==b""
                assert not smoke.git(native,"--git-dir",str(bare),"for-each-ref","refs/heads/feature").stdout
                smoke.git(native,"--git-dir",str(bare),"fsck","--full")
        finally:
            release.touch()
    print("PASS: restart reclaims prepared SQL, stale Git child cannot publish, fresh retry merges and closes once")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-prepared-") as tmp:
        exercise(Path(tmp),os.environ.copy())
