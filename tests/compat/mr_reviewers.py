"""Exercise CE's single reviewer and participant API on a private project and genuine Git branches."""
import argparse
from datetime import datetime
import os
from pathlib import Path
import tempfile
import uuid

from run import api, server, smoke


def check(base, owner_token, reviewer_token, group):
    def call(path, method="GET", payload=None, status=200, token=owner_token):
        actual, response = api(base, token, path, method, payload)
        assert actual == status, (path, method, actual, status)
        return response

    owner = call("/user")
    reviewer = call("/user", token=reviewer_token)
    assert owner["id"] != reviewer["id"]
    name = "mr-reviewer-" + uuid.uuid4().hex[:9]
    attrs = {"name": name, "visibility": "private", "initialize_with_readme": True}
    if group:
        attrs["namespace_id"] = call("/groups/" + group)["id"]
    project = call("/projects", "POST", attrs, 201)
    root = "/projects/" + str(project["id"])
    call(root + "/repository/commits", "POST", {
        "branch": "review", "start_branch": project["default_branch"], "commit_message": "Review this branch",
        "actions": [{"action": "create", "file_path": "readme.txt", "content": "A review\n"}],
    }, 201)
    call(root + "/members", "POST", {"user_id": reviewer["id"], "access_level": 30}, 201)
    mr = call(root + "/merge_requests", "POST", {
        "source_branch": "review", "target_branch": project["default_branch"], "title": name,
        "reviewer_ids": [owner["id"], reviewer["id"]],
    }, 201)
    path = root + "/merge_requests/" + str(mr["iid"])
    def ids(users):
        return [user["id"] for user in users]

    assert ids(mr["reviewers"]) == [owner["id"]]
    assert ids(call(path, "PUT", {"reviewer_ids": [reviewer["id"], owner["id"]]})["reviewers"]) == [reviewer["id"]]
    assert ids(call(root + "/merge_requests")[0]["reviewers"]) == [reviewer["id"]]
    index = root + "/merge_requests?"
    assert [item["iid"] for item in call(index+"reviewer_id=Any")] == [mr["iid"]]
    assert [item["iid"] for item in call(index+"reviewer_id="+str(reviewer["id"]))] == [mr["iid"]]
    assert [item["iid"] for item in call(index+"reviewer_username="+reviewer["username"])] == [mr["iid"]]
    assert call(index+"reviewer_id=None") == call(index+"reviewer_id="+str(owner["id"])) == []
    call(index+"reviewer_id=Any&reviewer_username="+reviewer["username"],status=400)
    cards = call(path + "/reviewers")
    assert len(cards) == 1 and cards[0]["user"]["id"] == reviewer["id"] and cards[0]["state"] == "unreviewed", cards
    assert {"id", "username", "name", "public_email", "avatar_url", "state", "locked", "web_url"} <= set(cards[0]["user"])
    assert datetime.fromisoformat(cards[0]["created_at"]).tzinfo is not None
    assert call(path + "/reviewers?per_page=1&page=2") == []
    assert ids(call(path + "/participants")) == [reviewer["id"], owner["id"]]
    assert ids(call(path + "/participants?per_page=1")) == [reviewer["id"]]
    call(path + "/approve", "POST", {}, 201, reviewer_token)
    assert call(path + "/reviewers")[0]["state"] == "approved"
    call(path + "/unapprove", "POST", {}, 201, reviewer_token)
    assert call(path + "/reviewers")[0]["state"] == "unapproved"
    assert ids(call(path, "PUT", {"reviewer_ids": [999999999]})["reviewers"]) == [reviewer["id"]]
    for empty in ([], [0]):
        assert call(path, "PUT", {"reviewer_ids": empty})["reviewers"] == []
        assert call(path + "/reviewers") == []
        assert [item["iid"] for item in call(index+"reviewer_id=None")] == [mr["iid"]]
        assert ids(call(path, "PUT", {"reviewer_ids": str(reviewer["id"])})["reviewers"]) == [reviewer["id"]]
    call(root + "/members/" + str(reviewer["id"]), "DELETE", status=204)
    call(path + "/reviewers", status=404, token=reviewer_token)
    call(path + "/participants", status=404, token=reviewer_token)
    print("PASS: FOSS reviewer create/update/clear, multi-ID selection, review states, participants, pagination and private-project ACL")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--group", default="")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-mr-reviewers-") as tmp:
        env = os.environ.copy()
        if args.base:
            check(args.base, env["QA_OWNER_TOKEN"], env["QA_REVIEWER_TOKEN"], args.group)
        else:
            with server(Path(tmp), env, None) as (url, _, owner):
                other = smoke.run(smoke.BINARY, "create-user", "reviewer", env=env).stdout.decode().strip()
                check(url, owner, other, "")
