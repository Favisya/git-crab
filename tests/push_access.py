"""Order real HTTP/SSH receive-pack publication with membership updates."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import time

import gitlab
import smoke


def until(check, message):
    for _ in range(240):
        if check():
            return
        time.sleep(.025)
    raise AssertionError(message)


def exercise(root, env):
    env=env|{"GIT_AUTHOR_NAME":"Demo","GIT_AUTHOR_EMAIL":"demo@example.invalid",
             "GIT_COMMITTER_NAME":"Demo","GIT_COMMITTER_EMAIL":"demo@example.invalid",
             "GIT_TERMINAL_PROMPT":"0"}
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ["owner","writer"]}
        creds={u:smoke.auth(u,t) for u,t in tokens.items()}
        with smoke.application(root,env) as url:
            owner=gitlab.Gitlab(url,private_token=tokens["owner"])
            writer=gitlab.Gitlab(url,private_token=tokens["writer"]);writer.auth()
            org=owner.groups.create({"name":"Organization","path":"org"})
            member=org.members.create({"user_id":writer.user.id,"access_level":40})
            project=owner.projects.create({"name":"code","namespace_id":org.id,"initialize_with_readme":True})
            project.protectedbranches.create({"name":"protected","push_access_level":40,"merge_access_level":40})
            http=project.http_url_to_repo
            local=root/"client"
            smoke.git(env,"clone",http,local,credentials=creds["writer"])
            smoke.git(env,"commit","--allow-empty","-m","Prepare",cwd=local)
            key,key_record=smoke.register_key(root,env,url,"writer",creds["writer"])
            host=smoke.run("ssh-keygen","-y","-f",root/"repos/.forge-ssh-host-key",env=env).stdout
            (root/"known-hosts").write_bytes(b"forge-test "+host)
            ssh=smoke.ssh_context(root,env,key)
            bare=next((root/"repos").glob("*.git"))
            repo_fd=os.open(bare,os.O_RDONLY)
            inode=str(bare.stat().st_ino)
            def queued():
                return any("->" in line and "FLOCK" in line and (":"+inode+" ") in line
                           for line in Path("/proc/locks").read_text().splitlines())
            def push(remote,branch):
                is_ssh=remote.startswith("ssh:")
                return smoke.git(ssh if is_ssh else env,"push",remote,"HEAD:refs/heads/"+branch,
                                 cwd=local,credentials=None if is_ssh else creds["writer"],check=False)
            with ThreadPoolExecutor(max_workers=2) as threads:
                try:
                    for remote,branch in [(http,"revoked"),(project.ssh_url_to_repo,"protected")]:
                        fcntl.flock(repo_fd,fcntl.LOCK_EX)
                        job=threads.submit(push,remote,branch)
                        try:
                            until(queued,"receive-pack did not wait for the repository lock")
                            if branch=="revoked":
                                member.delete()
                            else:
                                member.access_level=30;member.save()
                        finally:
                            fcntl.flock(repo_fd,fcntl.LOCK_UN)
                        assert job.result().returncode
                        assert not smoke.git(env,"ls-remote",http,"refs/heads/"+branch,credentials=creds["owner"]).stdout
                        if branch=="revoked":
                            member=org.members.create({"user_id":writer.user.id,"access_level":40})
                finally:
                    os.close(repo_fd)
                assert push(project.ssh_url_to_repo,"allowed").returncode==0
                # A test-only reference hook pauses after pre-receive authorizes the pack.
                hooks=next((root/"repos").glob("*/pre-receive")).parent
                gate=root/"hold";gate.touch()
                flag=root/"publishing"
                hook=hooks/"reference-transaction"
                hook.write_text("#!/bin/sh\nif [ \"$1\" = prepared ]; then\n"
                                +"  touch "+shlex.quote(str(flag))+"\n"
                                +"  while [ -e "+shlex.quote(str(gate))+" ]; do sleep .03; done\nfi\n")
                hook.chmod(0o700)
                job=threads.submit(push,http,"ordered")
                try:
                    until(flag.exists,"push did not reach ref publication")
                    revoke=threads.submit(member.delete)
                    def waiting():
                        sql="SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock' AND query LIKE 'DELETE FROM group_members%'"
                        return int(smoke.run("psql","-XAtq",db,"-c",sql,env=env).stdout)>0
                    until(waiting,"revoke did not wait for authorized ref publication")
                finally:
                    gate.unlink(missing_ok=True)
                assert job.result().returncode==0
                revoke.result()
                assert smoke.git(env,"ls-remote",http,"ordered",credentials=creds["owner"]).stdout
                assert push(http,"later").returncode
                hook.unlink()
                member=org.members.create({"user_id":writer.user.id,"access_level":40})
                issue=project.issues.create({"title":"Keep open after revocation"})
                mr=project.mergerequests.create({"title":"Review", "description":f"Closes #{issue.iid}",
                                                "source_branch":"allowed","target_branch":"main"})
                def sql(statement):
                    return smoke.run("psql","-XAtq",db,"-v","ON_ERROR_STOP=1","-c",statement,env=env).stdout.strip()
                sql("""CREATE FUNCTION pause_merge() RETURNS trigger LANGUAGE plpgsql AS $$
                    BEGIN PERFORM pg_advisory_xact_lock(854172); RETURN NEW; END $$;
                    CREATE TRIGGER pause_merge BEFORE INSERT ON merge_issue_jobs FOR EACH ROW EXECUTE FUNCTION pause_merge()""")
                route=f"/api/v4/projects/{project.id}/merge_requests/{mr.iid}/merge"
                with subprocess.Popen(["psql","-XAtq",db],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as lock:
                    lock.stdin.write("SELECT pg_advisory_lock(854172);\n\\echo READY\n");lock.stdin.flush()
                    while lock.stdout.readline().strip()!="READY": assert lock.poll() is None
                    attempt=threads.submit(smoke.api,url,route,creds["writer"],"PUT",{"sha":mr.sha})
                    try:
                        until(lambda:sql("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND objid=854172 AND NOT granted")==b"1",
                              "merge did not reach issue preparation")
                        member.access_level=30;member.save()
                    finally:
                        lock.stdin.close()
                assert attempt.result()[0]==403
                assert project.issues.get(issue.iid).state=="opened" and project.mergerequests.get(mr.iid).state=="opened"
                assert sql("SELECT count(*) FROM merge_issue_jobs")==b"0"
                mr.merge(sha=mr.sha)
                assert project.issues.get(issue.iid).state=="closed"
                # An already authenticated connection can be waiting when its credential is revoked.
                repo_fd=os.open(bare,os.O_RDONLY)
                try:
                    for remote,branch in [(http,"retired-token"),(project.ssh_url_to_repo,"expired-key"),(project.ssh_url_to_repo,"retired-key")]:
                        fcntl.flock(repo_fd,fcntl.LOCK_EX)
                        job=threads.submit(push,remote,branch)
                        try:
                            until(queued,"credential test did not reach receive-pack")
                            if branch=="retired-token":
                                tokens["writer"]=smoke.run(smoke.BINARY,"rotate-token","writer",env=env).stdout.decode().strip()
                                creds["writer"]=smoke.auth("writer",tokens["writer"])
                            elif branch=="expired-key":
                                sql("UPDATE ssh_keys SET expires_at=clock_timestamp() WHERE username='writer'")
                            else:
                                status,_=smoke.api(url,"/api/ssh-keys/"+key_record["id"],creds["writer"],"DELETE")
                                assert status==204
                        finally:
                            fcntl.flock(repo_fd,fcntl.LOCK_UN)
                        assert job.result().returncode
                        assert not smoke.git(env,"ls-remote",http,"refs/heads/"+branch,credentials=creds["owner"]).stdout
                        if branch=="expired-key":
                            sql("UPDATE ssh_keys SET expires_at=NULL WHERE username='writer'")
                    fcntl.flock(repo_fd,fcntl.LOCK_EX)
                    pending=threads.submit(smoke.api,url,f"/api/v4/projects/{project.id}/repository/branches",creds["writer"],"POST",{"branch":"api-rotation","ref":"main"})
                    try:
                        until(queued,"API ref update did not reach receive-pack")
                        tokens["writer"]=smoke.run(smoke.BINARY,"rotate-token","writer",env=env).stdout.decode().strip()
                        creds["writer"]=smoke.auth("writer",tokens["writer"])
                    finally:fcntl.flock(repo_fd,fcntl.LOCK_UN)
                    assert pending.result()[0]>=400
                    assert not smoke.git(env,"ls-remote",http,"refs/heads/api-rotation",credentials=creds["owner"]).stdout
                finally:os.close(repo_fd)
                assert push(http,"replacement-token").returncode==0
    print("PASS: in-flight HTTP revocation, SSH Maintainer downgrade, protected refs, ordinary writer push, ordered publication and merge-role recheck before ref update")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-push-access-") as directory:
        exercise(Path(directory),os.environ.copy())
