"""Replace the running Linux binary and verify both receive-pack transports still use its hook."""
from pathlib import Path
import os
import shutil
import sys
import tempfile
import smoke


def exercise(root, env):
    original = smoke.BINARY
    binary = root/"server"
    shutil.copy2(original,binary)
    smoke.BINARY = str(binary)
    env = env | {"GIT_AUTHOR_NAME":"Test","GIT_AUTHOR_EMAIL":"test@example.invalid",
                 "GIT_COMMITTER_NAME":"Test","GIT_COMMITTER_EMAIL":"test@example.invalid"}
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"] = db
        owner=smoke.auth("alice",smoke.run(binary,"create-user","alice",env=env).stdout.decode().strip())
        with smoke.application(root,env) as base:
            assert smoke.api(base,"/api/projects",owner,"POST",{"name":"demo"})[0]==201
            http=base+"/alice/demo.git"
            public_host=smoke.run("ssh-keygen","-y","-f",root/"repos"/".forge-ssh-host-key",env=env).stdout
            (root/"known-hosts").write_bytes(b"forge-test "+public_host)
            key,_=smoke.register_key(root,env,base,"alice",owner)
            ssh=smoke.ssh_context(root,env,key)
            gitdir=root/"local"
            smoke.git(env,"init","-b","main",gitdir)
            smoke.git(env,"commit","--allow-empty","-m","before upgrade",cwd=gitdir)
            smoke.git(env,"push",http,"main",cwd=gitdir,credentials=owner)
            replacement=root/"replacement"
            replacement.write_text("#!/bin/sh\nexit 91\n");replacement.chmod(0o700)
            replacement.replace(binary)
            smoke.git(env,"commit","--allow-empty","-m","after upgrade",cwd=gitdir)
            rule="/api/v4/projects/alice%2Fdemo/protected_branches"
            assert smoke.api(base,rule,owner,"POST",{"name":"locked","push_access_level":0,"merge_access_level":40})[0]==201
            for transport,peer,credentials in [(env,http,owner),(ssh,smoke.ssh_url(root),None)]:
                target="http" if credentials else "ssh"
                smoke.git(transport,"push",peer,"HEAD:refs/heads/"+target,cwd=gitdir,credentials=credentials)
                rejection=smoke.git(transport,"push",peer,"HEAD:refs/heads/locked",cwd=gitdir,credentials=credentials,check=False)
                assert rejection.returncode and b"protected" in rejection.stderr.lower(),rejection.stderr
            assert len(smoke.git(env,"ls-remote","--heads",http,credentials=owner).stdout.splitlines())==3
    print("PASS: atomic on-disk binary replacement preserves running hooks, allowed and protected pushes over HTTP and SSH")


if __name__=="__main__" and sys.platform.startswith("linux"):
    with tempfile.TemporaryDirectory(prefix="forge-hot-upgrade-") as tmp:
        exercise(Path(tmp),os.environ.copy())
