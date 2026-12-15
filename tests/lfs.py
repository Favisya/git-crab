#!/usr/bin/env python3
"""Exercise Git LFS Basic Transfer with git-lfs and a disposable PostgreSQL instance."""
import concurrent.futures
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import shlex
import tempfile
import urllib.error
import urllib.parse
import urllib.request

import smoke
import lfs_locks

MEDIA = "application/vnd.git-lfs+json"


def request(url, auth, method="GET", data=None, headers=None):
    h = {"Authorization":auth, "Accept":MEDIA}
    if isinstance(data, dict):
        data = json.dumps(data).encode()
        h["Content-Type"] = MEDIA
    h.update(headers or {})
    try:
        with urllib.request.urlopen(urllib.request.Request(url, data=data, method=method, headers=h), timeout=12) as res:
            return res.status, res.headers, res.read()
    except urllib.error.HTTPError as err:
        return err.code, err.headers, err.read()


def fixture_credentials(root, env):
    helper = root/"git-credential-fixture"
    helper.write_text('#!/bin/sh\nif [ "$1" = get ]; then printf "username=%s\\npassword=%s\\n" "$FORGE_FIXTURE_USER" "$FORGE_FIXTURE_TOKEN"; fi\n')
    helper.chmod(0o700)
    env = env | {"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":str(root/"gitconfig"), "GIT_TERMINAL_PROMPT":"0"}
    smoke.git(env, "config", "--global", "credential.helper", str(helper))
    return env


def missing_pointer(root, env, base, owner, batch):
    # A plain Git client can commit an existing pointer. Reject the entire
    # ref transaction if the corresponding object has not reached this project.
    repo = root / "plain-client"
    smoke.git(env, "init", "--template=", "-b", "topic", str(repo))
    content = b"payload available only after transfer"
    oid = hashlib.sha256(content).hexdigest()
    obj = {"oid":oid, "size":len(content)}
    (repo/"model.pointer").write_text(f"version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {len(content)}\n")
    smoke.git(env, "add", "model.pointer", cwd=repo)
    smoke.git(env, "commit", "-m", "Introduce referenced object", cwd=repo)
    smoke.git(env, "tag", "pointer-release", cwd=repo)
    remote = base+"/alice/other.git"
    refs = ["topic", "refs/tags/pointer-release"]
    result = smoke.git(env, "push", remote, *refs, cwd=repo, credentials=owner, check=False)
    assert result.returncode and b"missing LFS object" in result.stderr, result.stderr[-500:]
    assert smoke.git(env, "ls-remote", remote, credentials=owner).stdout == b""
    action = json.loads(batch(base,"other",owner,"upload",[obj])[2])["objects"][0]["actions"]
    assert request(action["upload"]["href"], owner, "PUT", content)[0] == 200
    smoke.git(env, "push", remote, *refs, cwd=repo, credentials=owner)
    assert b"refs/tags/pointer-release" in smoke.git(env,"ls-remote",remote,credentials=owner).stdout
    print("PASS: missing LFS content blocks the entire Git push; uploading the object makes the same push succeed")


def ssh_transfer(root, env, base, owner, guest, working, contents, batch, objects, outside, owner_env, guest_env):
    public = smoke.run("ssh-keygen", "-y", "-f", root/"repos"/".forge-ssh-host-key", env=env).stdout
    (root/"known-hosts").write_bytes(b"forge-test " + public)
    owner_key, _ = smoke.register_key(root, env, base, "alice", owner)
    guest_key, key = smoke.register_key(root, env, base, "guest", guest)
    ssh_owner = smoke.ssh_context(root, env, owner_key)
    ssh_guest = smoke.ssh_context(root, env, guest_key)
    remote = smoke.ssh_url(root).replace("demo.git","content.git")
    port = urllib.parse.urlsplit(remote).port
    def authenticate(ctx, mode):
        return smoke.run(*shlex.split(ctx["GIT_SSH_COMMAND"]), "-p", str(port), "git@127.0.0.1",
                         "git-lfs-authenticate", "alice/content.git", mode, env=ctx, check=False)
    assert authenticate(ssh_guest, "upload").returncode != 0
    grant = json.loads(authenticate(ssh_guest, "download").stdout)
    assert grant["href"] == base + "/alice/content.git/info/lfs" and grant["expires_in"] > 0
    ticket = grant["header"]["Authorization"]
    assert batch(base,"content",ticket,"download",[objects])[0] == 200
    assert batch(base,"content",ticket,"upload",[objects])[0] == 403
    own_ticket = json.loads(authenticate(ssh_owner,"download").stdout)["header"]["Authorization"]
    assert batch(base,"other",own_ticket,"download",[objects])[0] == 404

    # Neither SSH environment contains an HTTP account token.
    assert "FORGE_FIXTURE_TOKEN" not in ssh_guest and "FORGE_FIXTURE_TOKEN" not in ssh_owner
    copy = root / "ssh-reader"
    smoke.git(ssh_guest, "clone", remote, str(copy))
    assert (copy/"asset.bin").read_bytes() == contents
    second = secrets.token_bytes(129000)
    (working/"ssh.bin").write_bytes(second)
    smoke.git(env,"add","ssh.bin",cwd=working)
    smoke.git(env,"commit","-m","Transfer using SSH identity",cwd=working)
    smoke.git(env,"remote","add","key-origin",remote,cwd=working)
    smoke.git(ssh_owner,"push","key-origin","HEAD:refs/heads/ssh-lfs",cwd=working)
    smoke.git(ssh_guest,"fetch","origin","ssh-lfs",cwd=copy)
    smoke.git(ssh_guest,"checkout","--detach","FETCH_HEAD",cwd=copy)
    assert (copy/"ssh.bin").read_bytes() == second
    held = lfs_locks.check(root,env,base,owner,guest,outside,owner_env,guest_env,ssh_owner,ssh_guest,request)
    assert smoke.api(base, "/api/ssh-keys/"+key["id"],guest,"DELETE")[0] == 204
    assert batch(base,"content",ticket,"download",[objects])[0] == 401
    print("PASS: git-lfs clone and push over an SSH remote, scoped HTTP actions and immediate SSH key revocation")
    return held


def exercise(root, env):
    root_db = root / "live"
    root_db.mkdir()
    env = fixture_credentials(root, env | {"GIT_AUTHOR_NAME":"Binary", "GIT_AUTHOR_EMAIL":"large@example.invalid",
                                          "GIT_COMMITTER_NAME":"Binary", "GIT_COMMITTER_EMAIL":"large@example.invalid"})
    smoke.git(env, "lfs", "install", "--skip-repo")
    contents = secrets.token_bytes(2 * 1024 * 1024 + 19)
    oid = hashlib.sha256(contents).hexdigest()
    snapshot = root/"snapshot"

    def batch(base, name, auth, operation, objects):
        return request(base+"/alice/"+name+".git/info/lfs/objects/batch", auth, "POST", {"operation":operation, "objects":objects})

    with smoke.cluster(root_db, env) as dsn:
        native = env | {"DATABASE_URL":dsn}
        tokens = {name:smoke.run(smoke.BINARY,"create-user",name, env=native).stdout.decode().strip()
                  for name in ("alice","guest","outside")}
        auth = {name:smoke.auth(name,token) for name,token in tokens.items()}
        owner, guest, outside = (auth[n] for n in ("alice","guest","outside"))
        def as_user(name):
            return env | {"FORGE_FIXTURE_USER":name, "FORGE_FIXTURE_TOKEN":tokens[name]}
        with smoke.application(root_db,native,with_process=True) as (base, proc):
            for name in ("content","other"):
                assert smoke.api(base, "/api/projects", owner, "POST", {"name":name})[0] == 201
            member = "/api/projects/alice/content/members/guest"
            assert smoke.api(base, member, owner, "PUT", {"role":"reader"})[0] == 204
            before = root/"publish"
            remote = base+"/alice/content.git"
            smoke.git(env,"init","-b","main",str(before))
            smoke.git(env,"lfs","install","--local",cwd=before)
            smoke.git(env,"lfs","track","*.bin",cwd=before)
            (before/"asset.bin").write_bytes(contents)
            smoke.git(env,"add",".",cwd=before)
            smoke.git(env,"commit","-m","Publish LFS file",cwd=before)
            pointer = smoke.git(env,"show","HEAD:asset.bin",cwd=before).stdout
            assert oid.encode() in pointer and len(pointer)<180
            smoke.git(env,"remote","add","origin",remote,cwd=before)
            smoke.git(as_user("alice"),"push","origin","main",cwd=before)
            clone = root/"clone"
            smoke.git(as_user("guest"),"clone",remote,str(clone))
            assert (clone/"asset.bin").read_bytes() == contents
            smoke.git(as_user("guest"),"lfs","fsck",cwd=clone)
            obj = {"oid":oid, "size":len(contents)}
            saved_lock = ssh_transfer(root_db, env, base, owner, guest, before, contents, batch, obj, outside, as_user("alice"), as_user("guest"))
            assert batch(base, "content", outside, "download", [obj])[0] == 404
            assert batch(base, "content", guest, "upload", [obj])[0] == 403
            assert "actions" not in json.loads(batch(base,"content",owner,"upload",[obj])[2])["objects"][0]
            assert json.loads(batch(base,"other",owner,"download",[obj])[2])["objects"][0]["error"]["code"] == 404
            download = json.loads(batch(base,"content",guest,"download",[obj])[2])["objects"][0]["actions"]["download"]["href"]
            status, headers, part = request(download,guest,headers={"Range":"bytes=3-11"})
            assert status == 206 and part == contents[3:12] and headers["Content-Range"] == f"bytes 3-11/{len(contents)}"
            assert request(download,guest,headers={"Range":"bytes=-5"})[2] == contents[-5:]
            assert request(download,guest,headers={"Range":"bytes=999999999999-"})[0] == 416
            assert request(download,guest,"HEAD")[1]["Content-Length"] == str(len(contents))
            assert request(download, outside)[0] == 404
            assert request(download.replace("/content.git/","/other.git/"),owner)[0] == 404
            new = secrets.token_bytes(32768)
            descriptor = {"oid":hashlib.sha256(new).hexdigest(), "size":len(new)}
            action = json.loads(batch(base,"content",owner,"upload",[descriptor])[2])["objects"][0]["actions"]
            put = action["upload"]["href"]
            assert request(put,guest,"PUT",new)[0] == 403
            assert request(put,owner,"PUT",b"x"*len(new))[0] == 400
            assert request(action["verify"]["href"],owner,"POST",descriptor)[0] == 404
            with concurrent.futures.ThreadPoolExecutor(3) as pool:
                assert list(pool.map(lambda _:request(put,owner,"PUT",new)[0], range(3))) == [200]*3
            assert request(action["verify"]["href"],owner,"POST",descriptor)[0] == 200
            assert request(action["verify"]["href"],owner,"POST",descriptor|{"size":19})[0] == 422
            assert smoke.api(base,member,owner,"DELETE")[0] == 204 and request(download,guest)[0] == 404
            assert smoke.api(base,member,owner,"PUT",{"role":"reader"})[0] == 204
            missing_pointer(root, env, base, owner, batch)
            # Interrupt before publication and check that a process restart reclaims the temporary file.
            lost = {"oid":hashlib.sha256(b"interrupted").hexdigest(), "size":100000}
            target = json.loads(batch(base,"content",owner,"upload",[lost])[2])["objects"][0]["actions"]["upload"]["href"]
            url = urllib.parse.urlsplit(target)
            conn = http.client.HTTPConnection(url.hostname,url.port,timeout=5)
            try:
                conn.putrequest("PUT",url.path)
                conn.putheader("Authorization",owner)
                conn.putheader("Content-Length",str(lost["size"]))
                conn.endheaders()
                conn.send(b"partial")
                stage = root_db/"repos"/".forge-lfs-incoming"
                smoke.wait_for(lambda: bool(list(stage.glob("upload-*"))),proc,root_db/"app.log")
                proc.kill()
                proc.wait(timeout=5)
            finally:
                conn.close()
        with smoke.application(root_db,native) as base:
            assert not list(stage.glob("upload-*"))
            assert json.loads(batch(base,"content",owner,"download",[lost])[2])["objects"][0]["error"]["code"] == 404
        smoke.run(smoke.BINARY,"backup","--repos",root_db/"repos","--destination",snapshot,env=native)
    new_db = root/"restored"
    new_db.mkdir()
    with smoke.cluster(new_db,env) as dsn:
        native = env|{"DATABASE_URL":dsn}
        smoke.run(smoke.BINARY,"restore","--source",snapshot,"--repos",new_db/"repos",env=native)
        with smoke.application(new_db,native) as base:
            restored_locks=json.loads(request(base+"/alice/locks.git/info/lfs/locks",owner)[2])["locks"]
            assert restored_locks==[saved_lock]
            copy = root/"restored-clone"
            smoke.git(as_user("guest"),"clone",base+"/alice/content.git",str(copy))
            assert (copy/"asset.bin").read_bytes() == contents
            smoke.git(as_user("guest"),"lfs","fsck",cwd=copy)
        check = [smoke.BINARY, "check-lfs", "--repos", new_db/"repos", "--owner", "alice", "--name", "content"]
        report = smoke.run(*check, env=native).stdout
        assert b"3 stored objects" in report and b"2 reachable pointer blobs" in report, report
        stored, = (new_db/"repos").glob("*.git/forge-lfs/"+oid[:2]+"/"+oid[2:])
        stored.write_bytes(b"x" * len(contents))
        assert b"checksum mismatch" in smoke.run(*check, env=native, check=False).stderr
        parked = root/"removed-object"
        stored.rename(parked)
        assert b"missing LFS object" in smoke.run(*check, env=native, check=False).stderr
        print("PASS: project-wide LFS audit reports stored bytes and detects damaged or missing content")
    print("PASS: git-lfs push, fresh clone, SHA-256 and fsck, range, project ACL, concurrent uploads, interrupted upload and restored checkout")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-lfs-") as tmp:
        exercise(Path(tmp),os.environ.copy())
