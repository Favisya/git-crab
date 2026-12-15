#!/usr/bin/env python3
"""Restore a real backup created by the release before protected branches and SSH."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import tempfile

import smoke
import v4


@contextlib.contextmanager
def old_application(executable, root, env):
    log = root / "old.log"
    with smoke.process([executable, "serve", "--listen", "127.0.0.1:0", "--repos", root / "repos"], env, log) as app:
        smoke.wait_for(lambda: "Listening on 127.0.0.1:" in log.read_text(), app, log)
        port = log.read_text().split("Listening on 127.0.0.1:")[1].splitlines()[0]
        yield f"http://127.0.0.1:{int(port)}"


def exercise(root, old_bin, env):
    source = root / "old"
    target = root / "new"
    source.mkdir()
    target.mkdir()
    snapshot = root / "snapshot"
    project = "/api/projects/alice/demo"
    with smoke.cluster(source, env) as source_db:
        old_env = env | {"DATABASE_URL": source_db}
        token = smoke.run(old_bin, "create-user", "alice", env=old_env).stdout.decode().strip()
        account = smoke.auth("alice", token)
        with old_application(old_bin, source, old_env) as base:
            assert smoke.api(base, "/api/projects", account, "POST", {"name": "demo"})[0] == 201
            remote = base + "/alice/demo.git"
            copy = root / "copy"
            smoke.git(env, "init", "-b", "main", str(copy))
            (copy / "file").write_text("before\n")
            smoke.git(env, "add", "file", cwd=copy)
            smoke.git(env, "commit", "-m", "Base", cwd=copy)
            smoke.git(env, "push", remote, "main", cwd=copy, credentials=account)
            (copy / "file").write_text("after\n")
            smoke.git(env, "commit", "-am", "Feature", cwd=copy)
            smoke.git(env, "push", remote, "HEAD:refs/heads/feature", cwd=copy, credentials=account)
            review = {"title": "Original review", "source_branch": "feature", "target_branch": "main"}
            status, body = smoke.api(base, project+"/reviews", account, "POST", review)
            assert status == 201
            path = project+"/reviews/"+json.loads(body)["id"]
            smoke.git(env,"push",remote,"HEAD^:refs/heads/draft-base","HEAD:refs/heads/draft-feature",cwd=copy,credentials=account)
            draft={"title":"[dRaFt] Stored before migration","source_branch":"draft-feature","target_branch":"draft-base"}
            assert smoke.api(base, project+"/reviews",account,"POST",draft)[0]==201
            assert smoke.api(base, path+"/comments", account, "POST", {"body":"Original discussion"})[0] == 201
            tips = json.loads(smoke.api(base, path, account)[1])["revisions"]
            assert smoke.api(base, path+"/merge", account, "POST", tips)[0] == 204
            smoke.git(env, "push", remote, "--delete", "feature", cwd=copy, credentials=account)
        smoke.run(old_bin, "backup", "--repos", source/"repos", "--destination", snapshot, env=old_env)
    assert "ssh_host_key_sha256" not in json.loads((snapshot/"manifest.json").read_text())
    with smoke.cluster(target, env) as target_db:
        new_env = env | {"DATABASE_URL": target_db}
        smoke.run(smoke.BINARY, "restore", "--source", snapshot, "--repos", target/"repos", env=new_env)
        with smoke.application(target, new_env) as base:
            migrated = json.loads(v4.request(base+"/api/v4/projects/alice%2Fdemo",account)[2])
            assert migrated["id"]>0 and json.loads(v4.request(base+"/api/v4/projects/"+str(migrated["id"]),account)[2])==migrated
            detail = json.loads(smoke.api(base, path, account)[1])
            assert detail["review"]["iid"]==1
            legacy_mr=json.loads(v4.request(base+"/api/v4/projects/"+str(migrated["id"])+"/merge_requests/1",account)[2])
            assert legacy_mr["state"]=="merged" and legacy_mr["sha"]==tips["head"] and legacy_mr["id"]>0
            endpoint = "/api/v4/projects/"+str(migrated["id"])+"/merge_requests/1"
            collection=endpoint.rsplit("/",1)[0]
            old_draft,=json.loads(v4.request(base+collection+"?draft=true",account)[2])
            assert old_draft["title"]=="[dRaFt] Stored before migration" and old_draft["labels"]==old_draft["assignees"]==[]
            dp=collection+"/"+str(old_draft["iid"])
            assert smoke.api(base,dp+"/merge",account,"PUT",{"sha":tips["head"]})[0]==405
            code,body=smoke.api(base,dp,account,"PUT",{"draft":False,"add_labels":"Migrated","assignee_id":old_draft["author"]["id"]})
            assert code==200 and json.loads(body)["title"]=="Stored before migration" and json.loads(body)["labels"]==["Migrated"]
            assert smoke.api(base,dp+"/merge",account,"PUT",{"sha":tips["head"]})[0]==200
            note, = json.loads(v4.request(base+endpoint+"/notes",account)[2])
            assert note["body"] == "Original discussion" and note["created_at"] is None
            status, body = smoke.api(base, endpoint+"/notes/"+str(note["id"]), account, "PUT", {"body":"Preserved"})
            assert status == 200 and json.loads(body)["updated_at"]
            assert json.loads(v4.request(base+endpoint+"/commits",account)[2])[0]["id"] == tips["head"]
            assert b"+after" in v4.request(base+endpoint+"/raw_diffs",account)[2]
            assert detail["state"] == "merged" and detail["strategy"] == "fast_forward"
            assert detail["merge_sha"] == tips["head"] and detail["revisions"] == tips
            assert "after" in detail["patch"]
            assert smoke.api(base, path+"/merge", account, "POST", tips)[0] == 204
            profile = json.loads(smoke.api(base, "/api/account", account)[1])
            assert profile["ssh"]["fingerprint"].startswith("SHA256:")
            assert json.loads(smoke.api(base, project+"/protected-branches", account)[1])["patterns"] == []
            assert smoke.api(base, project+"/protected-branches", account, "PUT", {"pattern": "main"})[0] == 204
            remote = base + "/alice/demo.git"
            fresh = root/"clone"
            smoke.git(env, "clone", remote, str(fresh), credentials=account)
            assert smoke.git(env, "rev-parse", "HEAD", cwd=fresh).stdout.decode().strip() == tips["head"]
            assert (fresh/"file").read_text() == "after\n"
            (fresh/"file").write_text("next\n")
            smoke.git(env, "commit", "-am", "Attempt direct write", cwd=fresh)
            denied = smoke.git(env, "push", "origin", "main", cwd=fresh, credentials=account, check=False)
            assert denied.returncode and b"protected branch" in denied.stderr
            smoke.git(env, "fsck", "--full", cwd=fresh)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--old-bin", type=Path, required=True, help="build from the pre-SSH checkpoint 6e2ff15")
    args = parser.parse_args()
    env = os.environ | dict(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null", GIT_TERMINAL_PROMPT="0",
                            GIT_AUTHOR_NAME="Upgrade", GIT_AUTHOR_EMAIL="upgrade@example.invalid",
                            GIT_COMMITTER_NAME="Upgrade", GIT_COMMITTER_EMAIL="upgrade@example.invalid")
    with tempfile.TemporaryDirectory(prefix="forge-upgrade-") as tmp:
        exercise(Path(tmp), args.old_bin.resolve(), env)
    print("PASS: pre-SSH backup, user token, deleted source, old merge receipt, legacy draft migration, project metadata, new SSH identity and protected push")


if __name__ == "__main__":
    main()
