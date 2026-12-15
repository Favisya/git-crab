"""Exercise role-aware branch protection with Git over SSH/HTTP and GitLab clients."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shlex
import shutil
import tempfile
import time

import gitlab
import smoke


def exercise(root,env):
    shim=root/"bin"
    shim.mkdir()
    gate=root/"pause"
    paused=root/"paused"
    resume=root/"resume"
    script=shim/"git"
    script.write_text(f"""#!/bin/sh
if [ "$3" = merge-base ] && [ "$4" = --is-ancestor ] && mv {gate} {paused} 2>/dev/null; then
  while test ! -e {resume}; do sleep 0.02; done
fi
exec {shlex.quote(shutil.which("git"))} "$@"
""")
    script.chmod(0o700)
    env=env|{"PATH":str(shim)+":"+env["PATH"],"GIT_AUTHOR_NAME":"Test","GIT_AUTHOR_EMAIL":"test@example.invalid",
             "GIT_COMMITTER_NAME":"Test","GIT_COMMITTER_EMAIL":"test@example.invalid","GIT_CONFIG_GLOBAL":"/dev/null"}
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        tokens={name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip() for name in ["owner","writer","reader"]}
        creds={name:smoke.auth(name,token) for name,token in tokens.items()}
        def api(path,method="GET",data=None,user="owner"):
            return smoke.api(base,path,creds[user],method,data)
        with smoke.application(root,env) as base:
            assert api("/api/projects","POST",{"name":"demo"})[0]==201
            native="/api/projects/owner/demo"
            for name in ["writer","reader"]:
                assert api(native+"/members/"+name,"PUT",{"role":name})[0]==204
            clients={name:gitlab.Gitlab(base,private_token=token).projects.get("owner/demo") for name,token in tokens.items()}
            owner,writer=clients["owner"],clients["writer"]
            prefix=f"/api/v4/projects/{owner.id}"
            rules=owner.protectedbranches
            local=root/"local"
            smoke.git(env,"init","-b","main",str(local))
            def git(*cmd):
                return smoke.git(env,*cmd,cwd=local).stdout.decode().strip()
            git("commit","--allow-empty","-m","Base")
            old=git("rev-parse","HEAD")
            git("commit","--allow-empty","-m","Feature")
            tip=git("rev-parse","HEAD")
            remote=base+"/owner/demo.git"
            def push(user,spec,allowed):
                result=smoke.git(env,"push",remote,spec,cwd=local,credentials=creds[user],check=False)
                assert (result.returncode==0)==allowed,(user,spec,result.stderr)
            push("owner",tip+":refs/heads/main",True)
            for branch in ["old","review/base","review/denied","review/race","fast/one","fast/two"]:
                push("owner",old+":refs/heads/"+branch,True)
            bare,=(root/"repos").glob("*.git")
            # A pre-migration bare repository contains a JSON array of names.
            (bare/"forge-protected-branches.json").write_text('["old"]')
            assert rules.get("old").push_access_levels[0]["access_level"]==0
            assert not owner.branches.get("old").can_push
            push("owner",tip+":refs/heads/old",False)
            default=rules.create({"name":"maint/*"})
            assert default.push_access_levels[0]["access_level"]==40 and not default.allow_force_push
            push("writer",tip+":refs/heads/maint/one",False)
            push("owner",old+":refs/heads/maint/one",True)
            assert owner.branches.get("maint/one").can_push and not writer.branches.get("maint/one").can_push
            fast=rules.create({"name":"fast/*","push_access_level":30,"merge_access_level":0})
            public_host=smoke.run("ssh-keygen","-y","-f",root/"repos"/".forge-ssh-host-key",env=env).stdout
            (root/"known-hosts").write_bytes(b"forge-test "+public_host)
            key,_=smoke.register_key(root,env,base,"writer",creds["writer"])
            ssh=smoke.ssh_context(root,env,key)
            addr=smoke.ssh_url(root).replace("/alice/demo.git","/owner/demo.git")
            def ssh_push(spec,want):
                result=smoke.git(ssh,"push",addr,spec,cwd=local,check=False)
                assert (result.returncode==0)==want,(spec,result.stderr)
            git("commit","--allow-empty","-m","New quarantined commit")
            new=git("rev-parse","HEAD")
            ssh_push(new+":refs/heads/fast/one",True)
            ssh_push("+"+old+":refs/heads/fast/one",False)
            fast.allow_force_push=True
            fast.save()
            ssh_push("+"+old+":refs/heads/fast/one",True)
            ssh_push(":refs/heads/fast/one",False)
            assert rules.get("fast/*").allow_force_push
            assert api(prefix+"/protected_branches","POST",{"name":"bad","push_access_level":99})[0]==400
            assert api(prefix+"/protected_branches","POST",{"name":"bad"},"reader")[0]==403
            assert api(prefix+"/protected_branches","POST",{"name":"fast/*"})[0]==409
            assert [r.name for r in rules.list(search="fast",per_page=1,iterator=True)]==["fast/*"]

            rule=rules.create({"name":"review/*","push_access_level":0,"merge_access_level":30})
            for client in (owner, writer, clients["reader"]):
                info=client.branches.get("review/base")
                assert not info.developers_can_push and info.developers_can_merge
            push("writer",tip+":refs/heads/review/base",False)
            def mr(target):
                return writer.mergerequests.create({"title":"Policy review","source_branch":"main","target_branch":target})
            first=mr("review/base")
            first.merge(sha=tip)
            assert writer.branches.get("review/base").commit["id"]==tip
            race=mr("review/race")
            gate.touch()
            with ThreadPoolExecutor(1) as pool:
                pending=pool.submit(api,prefix+f"/merge_requests/{race.iid}/merge","PUT",{"sha":tip},"writer")
                try:
                    for _ in range(250):
                        if paused.is_file(): break
                        time.sleep(.02)
                    assert paused.exists()
                    rule.delete()
                    rules.create({"name":"review/*","push_access_level":0,"merge_access_level":0})
                finally:
                    resume.touch()
                assert pending.result()[0]==403
            assert writer.branches.get("review/race").commit["id"]==old
            deny=mr("review/denied")
            assert api(prefix+f"/merge_requests/{deny.iid}/merge","PUT",{"sha":tip},"owner")[0]==403
            rules.create({"name":"review/denied","push_access_level":0,"merge_access_level":40})
            assert api(prefix+f"/merge_requests/{deny.iid}/merge","PUT",{"sha":tip},"owner")[0]==200
            assert not clients["reader"].branches.get("maint/one").can_push
            assert rules.get("old").merge_access_levels[0]["access_level"]==40
            assert api(native+"/protected-branches","DELETE",{"pattern":"old"})[0]==204
            assert "old" not in {r.name for r in rules.list(iterator=True)}
            smoke.git(env,"--git-dir",str(bare),"fsck","--full")
    print("PASS: legacy rules, role thresholds and overlapping protection, SDK CRUD and pagination, SSH quarantine and force push, writer MR and policy revocation during merge")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-branch-policy-") as tmp:
        exercise(Path(tmp),os.environ.copy())
