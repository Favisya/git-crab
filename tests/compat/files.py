"""Compare the repository file API and the resulting Git objects on a disposable server."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import quote
import uuid

from run import api, server, smoke


def check(root, env, base, user, token):
    project_name = "qa-files-" + uuid.uuid4().hex[:10]
    status, project = api(base, token, "/projects", "POST", {"name": project_name})
    assert status == 201, status
    prefix = "/api/v4/projects/" + str(project["id"]) + "/repository/files/"
    credentials = smoke.auth(user, token)

    def change(method, path, status, **fields):
        body = {"branch": "main", "commit_message": "Change from REST"} | fields
        observed, raw = smoke.api(base, prefix + quote(path, safe=""), "Bearer " + token, method, body)
        assert observed == status, (method, path, observed, status, raw[:160])
        if status in (200, 201):
            assert json.loads(raw) == {"branch": body["branch"], "file_path": path}
        if status == 204:
            assert not raw

    path = "tools/сборка.sh"
    change("POST", path, 201, content="version one\n", execute_filemode=True,
           author_name="Test Author", author_email="author@example.org")
    code, raw = smoke.api(base, prefix + quote(path, safe="") + "?ref=main", "Bearer " + token)
    assert code == 200
    first = json.loads(raw)["last_commit_id"]
    change("POST", path, 400, content="exists")
    change("POST", "elsewhere", 201, content="keep")
    change("PUT", path, 200, content="version two\n", last_commit_id=first)
    change("PUT", path, 400, content="stale", last_commit_id=first)
    change("POST", "side", 201, branch="topic/new", start_branch="main", content="topic")
    change("POST", ".gitattributes", 201, content="*.dat filter=lfs diff=lfs merge=lfs -text\n")
    data = bytes(range(256)) * 4
    change("POST", "assets/data.dat", 201, content=base64.b64encode(data).decode(), encoding="base64")
    change("DELETE", "elsewhere", 204)
    clone = root / "checked-clone"
    env = env | {"GIT_LFS_SKIP_SMUDGE": "1"}
    smoke.git(env, "clone", base + "/" + project["path_with_namespace"] + ".git", str(clone), credentials=credentials)
    def git(*args):
        return smoke.git(env, *args, cwd=clone).stdout
    assert git("show", first + ":" + path) == b"version one\n"
    assert git("show", "-s", "--format=%an <%ae>", first).strip() == b"Test Author <author@example.org>"
    assert git("show", "main:" + path) == b"version two\n"
    assert git("ls-tree", "main", "--", path).startswith(b"100755 blob ")
    assert git("show", "origin/topic/new:side") == b"topic"
    assert not (clone / "elsewhere").exists()
    oid = hashlib.sha256(data).hexdigest()
    assert git("show", "main:assets/data.dat") == f"version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {len(data)}\n".encode()
    git("fsck", "--full")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--base", help="Disposable CE server. Set QA_USERNAME and QA_TOKEN.")
    with tempfile.TemporaryDirectory(prefix="qa-repository-files-") as directory:
        root, env = Path(directory), os.environ.copy()
        with server(root, env, args.parse_args().base) as target:
            check(root, env, *target)
    print("PASS: identical repository file statuses, executable flag, author, branch, stale edit, LFS pointer and cloned Git content")
