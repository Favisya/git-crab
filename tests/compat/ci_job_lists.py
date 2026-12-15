"""Exercise CI job discovery and latest pipeline lookup through the same public API on Forge and CE."""
import argparse
import json
import os
import tempfile
import time
from pathlib import Path
from uuid import uuid4

from run import server, smoke


def exercise(base, token):
    def api(path, method="GET", data=None, expected=200):
        status, body = smoke.api(base, "/api/v4" + path, "Bearer " + token, method, data)
        assert status == expected, (method, path, status, expected)
        return json.loads(body) if body else None

    project = api("/projects", "POST", {"name": "job-list-" + uuid4().hex[:12]}, 201)
    scope = f"/projects/{project['id']}"
    assert api(scope + "/jobs") == []
    api(scope + "/pipelines/latest", expected=403)
    config = "stages: [build,test]\nbuild:\n  stage: build\n  tags: [absent-runner]\n  script: echo build\nverify:\n  stage: test\n  tags: [absent-runner]\n  script: echo verify\n"

    def commit(branch, action, start=None):
        data = {"branch": branch, "commit_message": "Change CI definition", "actions": [action]}
        if start:
            data["start_branch"] = start
        return api(scope + "/repository/commits", "POST", data, 201)["id"]

    for branch in ("main", "feature"):
        if branch == "main":
            sha = commit(branch, {"action": "create", "file_path": ".gitlab-ci.yml", "content": config})
        else:
            sha = commit(branch, {"action": "create", "file_path": "payload", "content": "x"}, "main")
        for _ in range(160):
            matches = api(scope + "/pipelines?sha=" + sha)
            if matches:
                break
            time.sleep(.25)
        assert matches, (branch, sha)
        latest = api(scope + "/pipelines/latest?ref=" + branch)
        by_id = api(scope + "/pipelines/" + str(latest["id"]))
        assert latest["sha"] == sha and latest.keys() == by_id.keys()
        for field in ("id", "iid", "ref", "sha", "project_id", "web_url", "user"):
            assert latest[field] == by_id[field]
        if branch == "main":
            assert latest["id"] == api(scope + "/pipelines/latest")["id"]
        items = api(scope + "/jobs?ref=" + branch)
        pipeline_jobs = api(f"{scope}/pipelines/{latest['id']}/jobs")
        assert [j["id"] for j in items] == [j["id"] for j in pipeline_jobs]
        assert {j["name"] for j in items} == {"build", "verify"}
        for job in items:
            assert job["commit"]["id"] == sha and job["pipeline"]["id"] == latest["id"]
            detail = api(scope + "/jobs/" + str(job["id"]))
            assert job.keys() == detail.keys()
            for field in ("id", "name", "ref", "stage", "commit", "user", "tag_list", "artifacts"):
                assert job[field] == detail[field], (job["name"], field)
            if job["status"] == detail["status"] == "pending":
                assert 0 <= job["queued_duration"] <= detail["queued_duration"]
        first_page = api(scope + "/jobs?ref=" + branch + "&per_page=1")
        assert [first_page[0]["id"], api(scope + "/jobs?ref=" + branch + "&per_page=1&page=2")[0]["id"]] == [j["id"] for j in items]

    all_jobs = api(scope + "/jobs")
    assert len(all_jobs) == 4 and all_jobs == sorted(all_jobs, key=lambda j: -j["id"])
    assert set(j["id"] for j in api(scope + "/jobs?scope%5B%5D=pending&scope%5B%5D=created")) == {j["id"] for j in all_jobs}
    assert api(scope + "/jobs?scope=success") == []
    api(scope + "/jobs?scope=not-a-status", expected=400)
    api(scope + "/pipelines/latest?ref=absent", expected=403)
    latest_main = api(scope + "/pipelines/latest")
    commit("feature", {"action": "delete", "file_path": ".gitlab-ci.yml"})
    api(scope + "/pipelines/latest?ref=feature", expected=403)
    assert api(scope + "/pipelines/latest")["id"] == latest_main["id"]
    print("PASS: latest follows branch HEAD; immutable nested commits, sorted job pages, status/ref filters and no-pipeline responses")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ci-job-list-") as tmp:
        with server(Path(tmp), os.environ.copy(), args.base) as (base, _, token):
            exercise(base, token)
