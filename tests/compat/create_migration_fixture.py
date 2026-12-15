"""Create and export a disposable, private migration project on a specified GitLab CE instance."""
import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import time
from urllib import request
import uuid

from run import api


def create(base, destination, developer=None, reporter=None):
    token = os.environ["QA_TOKEN"]
    destination.mkdir(mode=0o700, parents=True, exist_ok=False)

    def call(path, method="GET", data=None, expected=200):
        status, response = api(base, token, path, method, data)
        assert status == expected, (method, path, status)
        return response

    project = call("/projects", "POST", {"name": "migration-" + uuid.uuid4().hex[:12],
                   "visibility": "private", "initialize_with_readme": True}, 201)
    prefix = "/projects/" + str(project["id"])
    expiry = (datetime.now(timezone.utc).date() + timedelta(days=14)).isoformat()
    for user, level in ((developer, 30), (reporter, 20)):
        if user:
            call(prefix + "/members", "POST", {"user_id": user, "access_level": level, "expires_at": expiry}, 201)
    label = call(prefix + "/labels", "POST", {"name": "migration", "color": "#3498db"}, 201)
    milestone = call(prefix + "/milestones", "POST", {"title": "Checkpoint"}, 201)
    for title in ("Review initial import", "Verify restored checkout"):
        issue = call(prefix + "/issues", "POST", {"title": title, "labels": label["name"], "milestone_id": milestone["id"]}, 201)
        call(prefix + f'/issues/{issue["iid"]}/notes', "POST", {"body": "Retain history during migration"}, 201)
    call(prefix + f'/issues/{issue["iid"]}/notes', "POST", {"body": "Internal note for this rehearsal", "internal": True}, 201)
    call(prefix + "/repository/commits", "POST", {"branch": "topic", "start_branch": "main", "commit_message": "Add migration fixture",
          "actions": [{"action": "create", "file_path": "payload.txt", "content": "sample export\n"}]}, 201)
    call(prefix + "/repository/tags", "POST", {"tag_name": "v1", "ref": "topic"}, 201)
    call(prefix + "/protected_tags", "POST", {"name": "v*", "create_access_level": 40}, 201)
    mr = call(prefix + "/merge_requests", "POST", {"title": "Review migration", "source_branch": "topic", "target_branch": "main"}, 201)
    call(prefix + f'/merge_requests/{mr["iid"]}/notes', "POST", {"body": "Preserve this discussion"}, 201)
    call(prefix + "/export", "POST", {}, 202)
    for _ in range(150):
        status = call(prefix + "/export")["export_status"]
        if status == "finished":
            break
        if status == "failed":
            raise RuntimeError("CE project export failed")
        time.sleep(2)
    else:
        raise TimeoutError("CE export exceeded five minutes")
    req = request.Request(base + "/api/v4" + prefix + "/export/download", headers={"PRIVATE-TOKEN": token})
    with request.urlopen(req, timeout=45) as response:
        body = response.read(32 * 1024 * 1024 + 1)
    assert len(body) <= 32 * 1024 * 1024
    (destination / "source.tar.gz").write_bytes(body)
    info = {"source_project": project["id"], "author": project["creator_id"]}
    if developer or reporter:
        info.update(developer=developer, reporter=reporter, expires_at=expiry)
    (destination / "fixture.json").write_text(json.dumps(info, indent=2) + "\n")
    print(json.dumps(info))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--destination", required=True, type=Path)
    parser.add_argument("--developer", type=int, help="Existing disposable CE user ID to grant Developer access")
    parser.add_argument("--reporter", type=int, help="Existing disposable CE user ID to grant Reporter access")
    options = parser.parse_args()
    create(options.base.rstrip("/"), options.destination, options.developer, options.reporter)
