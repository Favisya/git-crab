#!/usr/bin/env python3
"""Bound v4 pages that repeat the same commit or annotated tag message."""
import json
import os
from pathlib import Path
import tempfile

import smoke
import v4


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn, "GIT_AUTHOR_NAME":"Limits", "GIT_AUTHOR_EMAIL":"test@example.invalid",
                     "GIT_COMMITTER_NAME":"Limits", "GIT_COMMITTER_EMAIL":"test@example.invalid"}
        owner = smoke.auth("limits", smoke.run(smoke.BINARY, "create-user", "limits", env=env).stdout.decode().strip())
        repo = root / "seed"
        smoke.git(env, "init", "-b", "main", str(repo))
        message = root / "message"
        message.write_text("Subject\n\n" + '"' * 700000 + "\n")
        smoke.git(env, "commit", "--allow-empty", "-F", str(message), cwd=repo)
        smoke.git(env, "tag", "-a", "annotated", "-F", str(message), cwd=repo)
        with smoke.application(root, env) as base:
            assert smoke.api(base, "/api/projects", owner, "POST", {"name":"sized"})[0] == 201
            specs = ["main"]
            for i in range(14):
                specs.extend(["HEAD:refs/heads/repeat-"+str(i), "HEAD:refs/tags/light-"+str(i),
                              "annotated:refs/tags/repeat-"+str(i)])
            smoke.git(env, "push", base+"/limits/sized.git", *specs, cwd=repo, credentials=owner)
            path = base+"/api/v4/projects/limits%2Fsized/repository/"
            for kind, prefix in [("branches","repeat"), ("tags","light"), ("tags","repeat")]:
                query = path + kind + "?search=" + prefix
                status, _, data = v4.request(query+"&per_page=14", owner)
                assert status == 413 and len(data) < 200, (kind, prefix, status)
                status, headers, data = v4.request(query+"&per_page=1", owner)
                assert status == 200 and headers["X-Total"] == "14"
                assert len(json.loads(data)[0]["commit"]["message"]) > 700000
            assert smoke.api(base, "/health/ready")[0] == 200
            print("PASS: bounded v4 branch, lightweight tag and annotated tag pages; single-item pages remain readable")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-ref-budget-") as tmp:
        exercise(Path(tmp), os.environ.copy())
