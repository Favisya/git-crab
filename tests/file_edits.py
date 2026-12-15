"""Exercise GitLab's repository files API on real commits, verified with ordinary Git."""
import base64
import hashlib
import json
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import tempfile
from urllib.parse import quote

import smoke


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn, "GIT_LFS_SKIP_SMUDGE": "1"}
        users = {}
        for name in ("alice", "writer", "reader", "stranger"):
            token = smoke.run(smoke.BINARY, "create-user", name, env=env).stdout.decode().strip()
            users[name] = smoke.auth(name, token)
        smoke.run(smoke.BINARY, "set-primary-email", "writer", "writer+git@example.test", env=env)
        with smoke.application(root, env) as base:
            def api(method, route, data=None, user="alice"):
                return smoke.api(base, route, users[user], method, data)

            assert api("POST", "/api/projects", {"name": "demo"})[0] == 201
            native = "/api/projects/alice/demo"
            for name in ("writer", "reader"):
                assert api("PUT", native + "/members/" + name, {"role": name})[0] == 204
            prefix = "/api/v4/projects/alice%2Fdemo/repository/"
            def file_route(path):
                return prefix + "files/" + quote(path, safe="")

            def change(method, path, branch="main", user="alice", **fields):
                return api(method, file_route(path), {"branch": branch, "commit_message": "File edit"} | fields, user)

            def read(path, ref="main"):
                code, data = api("GET", file_route(path) + "?ref=" + quote(ref, safe=""))
                assert code == 200, (code, data)
                return json.loads(data)

            path = "scripts/привет.sh"
            status, payload = change("POST", path, content="first\n", execute_filemode=True,
                                     author_name="Code Author", author_email="author@example.org")
            assert status == 201 and json.loads(payload) == {"branch": "main", "file_path": path}, (status, payload)
            metadata = read(path)
            first = metadata["last_commit_id"]
            assert metadata["execute_filemode"] and base64.b64decode(metadata["content"]) == b"first\n"
            assert change("POST", path, content="again")[0] == 400
            assert change("POST", path + "/child", content="x")[0] == 400
            assert change("PUT", "scripts", content="overwrite directory")[0] == 400
            assert change("PUT", path, content="changed", last_commit_id="0" * 40)[0] == 400
            assert change("POST", "other", branch="missing", content="x")[0] == 400
            assert change("POST", "other", branch="topic/new", start_branch="main", content="topic")[0] == 201
            assert change("POST", "another", branch="topic/new", start_branch="main", content="x")[0] == 400
            assert change("POST", "untouched", content="second commit")[0] == 201
            assert read(path)["last_commit_id"] == first
            for name, code in [("reader", 403), ("stranger", 404)]:
                assert change("PUT", path, user=name, content="stop")[0] == code
            def writer_profile():
                status, data = api("GET", "/api/v4/user", user="writer")
                assert status == 200
                return json.loads(data)
            assert writer_profile()["commit_email"] == "writer@forge.invalid"
            assert change("POST", "private-author", user="writer", content="private")[0] == 201
            smoke.run(smoke.BINARY, "set-commit-email", "writer", "primary", env=env)
            assert writer_profile()["commit_email"] == "writer+git@example.test"
            assert change("POST", "primary-author", user="writer", content="primary")[0] == 201
            authored = {name: read(name)["last_commit_id"] for name in ("private-author", "primary-author")}
            smoke.run(smoke.BINARY, "set-commit-email", "writer", "private", env=env)
            assert writer_profile()["commit_email"] == "writer@forge.invalid"
            assert change("POST", "bad", encoding="base64", content="invalid?")[0] == 400
            assert change("DELETE", "absent")[0] == 400
            with ThreadPoolExecutor(2) as pool:
                outcomes = list(pool.map(lambda v: change("PUT", path, user="writer", content=v,
                                                         last_commit_id=first)[0], ["one", "two"]))
            assert sorted(outcomes) == [200, 400], outcomes
            assert read(path)["execute_filemode"]
            assert change("POST", ".gitattributes", content="*.dat filter=lfs diff=lfs merge=lfs -text\n")[0] == 201
            binary = bytes(range(256)) * 3
            encoded = base64.b64encode(binary).decode()
            assert change("POST", "data/blob.dat", encoding="base64", content=encoded)[0] == 201
            oid = hashlib.sha256(binary).hexdigest()
            pointer = f"version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {len(binary)}\n".encode()
            assert base64.b64decode(read("data/blob.dat")["content"]) == pointer
            assert api("GET", file_route("data/blob.dat") + "/raw?ref=main&lfs=true") == (200, binary)
            assert change("POST", "data/plain.bin", encoding="base64", content=encoded)[0] == 201
            assert api("GET", file_route("data/plain.bin") + "/raw?ref=main") == (200, binary)
            assert change("DELETE", "untouched") == (204, b"")
            assert api("PUT", native + "/protected-branches", {"pattern": "main"})[0] == 204
            assert change("PUT", path, user="writer", content="rejected")[0] == 400
            copy = root / "clone"
            smoke.git(env, "clone", base + "/alice/demo.git", str(copy), credentials=users["alice"])
            def git(*args):
                return smoke.git(env, *args, cwd=copy).stdout
            assert git("show", "-s", "--format=%an <%ae>", first).strip() == b"Code Author <author@example.org>"
            assert git("show", "-s", "--format=%ae%n%ce", authored["private-author"]).splitlines() == [b"writer@forge.invalid"] * 2
            assert git("show", "-s", "--format=%ae%n%ce", authored["primary-author"]).splitlines() == [b"writer+git@example.test"] * 2
            assert git("show", f"{first}:{path}") == b"first\n"
            assert git("show", "HEAD:data/blob.dat") == pointer
            assert git("show", "HEAD:data/plain.bin") == binary
            assert git("show", "origin/topic/new:other") == b"topic"
            assert not (copy / "untouched").exists() and (copy / path).stat().st_mode & 0o111
            git("fsck", "--full")
            previous = read(path)["last_commit_id"]
            git("checkout", "-b", "file-rename")
            destination = "scripts/moved.sh"
            git("mv", path, destination)
            git("-c", "user.name=File Author", "-c", "user.email=files@example.test", "commit", "-m", "Move script")
            smoke.git(env, "push", "origin", "file-rename", cwd=copy, credentials=users["alice"])
            history = prefix + "commits?ref_name=file-rename&path=" + quote(destination, safe="")
            code, data = api("GET", history + "&per_page=1&page=2&follow=true")
            assert code == 200 and [row["id"] for row in json.loads(data)] == [previous]
            code, data = api("GET", history + "&follow=false")
            assert code == 200 and [row["title"] for row in json.loads(data)] == ["Move script"]
    print("PASS: initial, nested and executable file commits, last change and racing writers, ACL, branch policy, LFS and raw binary, clone and fsck")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-file-edits-") as directory:
        exercise(Path(directory), os.environ.copy())
