"""Exercise bounded responses of the GitLab v4 merge request changes route with ordinary Git."""
import json
import os
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root):
    env = os.environ | {
        "GIT_AUTHOR_NAME": "Owner", "GIT_COMMITTER_NAME": "Owner",
        "GIT_AUTHOR_EMAIL": "owner@local.invalid", "GIT_COMMITTER_EMAIL": "owner@local.invalid",
        "GIT_CONFIG_GLOBAL": str(root / "gitconfig"), "GIT_CONFIG_NOSYSTEM": "1",
    }
    with smoke.cluster(root, env) as db:
        env["DATABASE_URL"] = db
        token = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
        auth = smoke.auth("owner", token)
        with smoke.application(root, env) as base:
            client = gitlab.Gitlab(base, private_token=token)
            project = client.projects.create({"name": "changes", "initialize_with_readme": True})
            work = root / "checkout"
            smoke.git(env, "clone", project.http_url_to_repo, work, credentials=auth)

            def publish(message):
                smoke.git(env, "add", ".", cwd=work)
                smoke.git(env, "commit", "-m", message, cwd=work)
                smoke.git(env, "push", "origin", "HEAD:topic", cwd=work, credentials=auth)

            for number in range(1001):
                (work / f"file-{number:04}").write_text(f"{number}\n")
            publish("Add 1001 files")
            review = project.mergerequests.create({
                "title": "Many changes", "source_branch": "topic", "target_branch": "main",
            })
            limited = review.changes()
            assert limited["overflow"] is True and len(limited["changes"]) == 1000
            complete = review.changes(access_raw_diffs=True, unidiff=True)
            assert complete["overflow"] is False and len(complete["changes"]) == 1001
            assert complete["changes"][-1]["new_path"] == "file-1000"
            assert complete["changes"][-1]["diff"].startswith("--- /dev/null\n+++ b/file-1000\n@@ ")
            (work / "large.txt").write_bytes(b"x" * (8 * 1024 * 1024) + b"\n")
            publish("Exceed the diff byte budget")
            route = f"/api/v4/projects/{project.id}/merge_requests/{review.iid}/changes"
            status, response = smoke.api(base, route, auth)
            assert status == 200
            bounded = json.loads(response)
            assert bounded["overflow"] is True and bounded["changes"] == [] and bounded["iid"] == review.iid
            assert smoke.api(base, route + "?access_raw_diffs=true", auth)[0] == 413


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-review-changes-") as tmp:
        exercise(Path(tmp))
    print("PASS: SDK legacy changes, 1001 files and unified patches; file and byte overflow, bounded raw mode")
