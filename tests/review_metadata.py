"""Check v4 merge request labels, assignments, counts and membership changes."""
import concurrent.futures
import json
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import v4


def exercise(base, owner, writer, outside, api, client):
    project = "/api/v4/projects/alice%2Fdemo"
    requests = project+"/merge_requests"
    labels = project+"/labels"
    membership = "/api/projects/alice/demo/members/reader"

    def call(path, who=owner, method="GET", data=None, expected=200):
        status, body = api(base, path, who, method, data)
        assert status == expected, (path, status, expected, body[:250])
        return json.loads(body) if body else None

    users = {m["username"]:m["id"] for m in call(project+"/members")}
    body = {"title":"Plan package signing","source_branch":"main","target_branch":"topic",
            "labels":"MR tracking,release","assignee_ids":[users["reader"]]}
    call(requests, outside, "POST", body, 404)
    call(requests, writer, "POST", body|{"labels":"uncommitted","assignee_ids":[999999999]}, 400)
    call(labels+"/uncommitted", expected=404)
    review = call(requests, writer, "POST", body, 201)
    assert review["labels"] == ["MR tracking","release"]
    assert review["assignees"] == [review["assignee"]] and review["assignee"]["id"] == users["reader"]
    assert review["assignee"]["name"] == review["assignee"]["username"] == "reader"
    iid = review["iid"]
    path = requests+"/"+str(iid)
    activity = labels+"/MR%20tracking?with_counts=true"
    assert call(activity)["open_merge_requests_count"] == 1
    assert call(labels+"?with_counts=True&search=MR%20tracking")[0]["open_merge_requests_count"] == 1
    call(path, writer, "PUT", {"state_event":"close"})
    assert call(activity)["open_merge_requests_count"] == 0
    call(path, writer, "PUT", {"state_event":"reopen"})
    assert call(activity)["open_merge_requests_count"] == 1
    draft = call(path, writer, "PUT", {"title": "Draft: Plan package signing", "remove_source_branch": True})
    assert draft["draft"] is True and draft["force_remove_source_branch"] is True

    def form_edit(fields):
        request = Request(
            base + path,
            headers={"Authorization": writer, "Content-Type": "application/x-www-form-urlencoded"},
            method="PUT",
            data=urlencode(fields).encode(),
        )
        with urlopen(request, timeout=15) as response:
            assert response.status == 200
            return json.load(response)

    ready = {"title": "Plan package signing", "description": "C++ & spaces\nSecond line"}
    saved = form_edit(ready | {"remove_source_branch": "false"})
    assert saved["draft"] is False and saved["force_remove_source_branch"] is False
    current = call(path)
    assert {key: current[key] for key in ready} == ready
    assert current["draft"] is False
    assert form_edit({"description": ""})["description"] == ""
    assert call(path)["description"] == ""
    assert call(path, writer, "PUT", {"description": "JSON still works", "draft": None})["draft"] is False
    call(path, writer, "PUT", {"labels":["Rolled back"],"assignee_ids":list(users.values())}, 400)
    assert call(path)["labels"] == review["labels"]
    call(labels+"/Rolled%20back", expected=404)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        pending = [pool.submit(call,path,writer,"PUT",{"add_labels":"change-"+str(i)}) for i in range(4)]
        for job in pending:
            assert job.result()["id"] == review["id"]
    assert len(call(path)["labels"]) == 6
    assert [item["iid"] for item in call(requests+"?labels=MR%20tracking,release&assignee_username=reader")] == [iid]
    assert call(requests+"?labels=MR%20tracking,missing") == []
    call(requests+"?assignee_username=reader&assignee_id=Any",expected=400)
    assert iid in [item["iid"] for item in call(requests+"?assignee_id=Any&labels=Any")]
    assert iid not in [item["iid"] for item in call(requests+"?assignee_id=None&labels=None")]
    call(labels+"/release",owner,"PUT",{"new_name":"Release preparation"})
    assert "Release preparation" in call(path)["labels"]
    if client:
        import gitlab
        sdk=gitlab.Gitlab(base,private_token=v4.token(writer),per_page=1).projects.get("alice/demo")
        model=sdk.mergerequests.get(iid)
        model.title="(Draft) Packaging"
        model.save()
        assert sdk.mergerequests.get(iid).draft and [r.iid for r in sdk.mergerequests.list(iterator=True,draft=True)]==[iid]
        sdk.mergerequests.update(iid,{"draft":False})
        model=sdk.mergerequests.get(iid)
        assert not model.draft and model.title=="Packaging"
        model.labels=["MR tracking","Release preparation"]
        model.assignee_ids=[users["alice"]]
        model.save()
        assert model.assignees[0]["id"] == users["alice"]
        assert [m.iid for m in sdk.mergerequests.list(iterator=True,labels=["MR tracking","Release preparation"],
                                                     assignee_id=users["alice"])] == [iid]
    call(path,writer,"PUT",{"labels":"MR tracking,Release preparation","assignee_id":users["reader"]})
    call(membership,owner,"DELETE",expected=204)
    assert call(path)["assignees"] == []
    call(membership,owner,"PUT",{"role":"reader"},204)
    assert call(path)["assignee"] is None
    call(path,writer,"PUT",{"remove_labels":"MR tracking"},403)
    call(path,writer,"PUT",{"assignee_id":users["reader"]},403)
    call(membership,owner,"PUT",{"role":"writer"},204)
    call(path,owner,"PUT",{"add_labels":"temporary mr","remove_labels":"Release preparation","assignee_id":users["alice"]})
    call(labels+"/temporary%20mr",writer,"DELETE",expected=204)
    assert call(path)["labels"] == ["MR tracking"]
    print("PASS: MR labels and assignee in SDK, atomic edits, filters, open counts, ACL and revocation")
    return path


def restored(base, path, who, api):
    status, raw = api(base,path,who)
    item = json.loads(raw)
    assert status == 200 and item["labels"] == ["MR tracking"]
    assert item["assignees"] == [item["assignee"]] and item["assignee"]["username"] == "alice"
