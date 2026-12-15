"""Check project labels and single assignees with real clients and concurrent writers."""
import concurrent.futures
import json
import v4


def check(base, owner, reader, outside, api, client):
    project = "/api/v4/projects/alice%2Fdemo"
    labels, issues, members = (project + "/" + path for path in ("labels","issues","members"))
    membership = "/api/projects/alice/demo/members/reader"
    def call(path, auth=owner, method="GET", body=None, expected=200):
        status, raw = api(base, path, auth, method, body)
        assert status == expected, (path, status, expected, raw[:300])
        return json.loads(raw) if raw else None

    call(labels, outside, expected=404)
    call(members, outside, expected=404)
    roster = {m["username"]:m for m in call(members, reader)}
    uid = roster["reader"]["id"]
    aid = roster["alice"]["id"]
    assert roster["reader"]["access_level"] == 20 and call(members+"/all/"+str(aid),reader)["access_level"] == 50
    assert [m["id"] for m in call(members+"?query=REA",reader)] == [uid]
    fixture = {"name":"needs review", "color":"#663399","description":"For triage"}
    call(labels, reader,"POST",fixture,403)
    call(membership, owner,"PUT",{"role":"writer"},204)
    original = call(labels,reader,"POST",fixture,201)
    lid = original["id"]
    assert original["text_color"] == "#FFFFFF"
    call(labels, reader,"POST",fixture,409)
    call(labels, owner,"POST",fixture|{"name":"bad","color":"invalid"},400)
    assert call(labels+"/needs%20review",reader) == call(labels+"/"+str(lid),reader)
    assert call("/api/v4/projects/alice%2Farchived/labels/"+str(lid),expected=404)["message"]
    created = call(issues,reader,"POST",{"title":"Labeled task","labels":"needs review,client","assignee_ids":[uid]},201)
    path = issues+"/"+str(created["iid"])
    assert created["labels"] == ["client","needs review"] and created["assignees"] == [created["assignee"]]
    assert created["assignee"]["username"] == "reader"
    before = call(path)
    call(path, owner,"PUT",{"title":"No partial edit","add_labels":"rollback","assignee_ids":[uid,aid]},400)
    assert call(path) == before and call(labels+"/rollback",expected=404)["message"]
    call(path, owner,"PUT",{"assignee_ids":[9999999]},400)
    call(path, owner,"PUT",{"assignee_id":aid,"assignee_ids":[uid]},400)
    def add(n):
        return call(path,owner,"PUT",{"add_labels":["triage-"+str(n)]})
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        list(pool.map(add,range(4)))
    assert len(call(path)["labels"]) == 6
    assert call(path,owner,"PUT",{"remove_labels":"triage-1,triage-2","add_labels":"triage-0"})["labels"] == ["client","needs review","triage-0","triage-3"]
    assert call(path,owner,"PUT",{"labels":["needs review","client"],"assignee_id":aid})["assignee"]["id"] == aid
    assert [i["id"] for i in call(issues+"?labels=client,needs%20review&assignee_username=alice")] == [created["id"]]
    assert call(issues+"?labels=missing,client") == []
    assert created["id"] in [i["id"] for i in call(issues+"?labels=Any&assignee_id=Any")]
    assert created["id"] not in [i["id"] for i in call(issues+"?labels=None&assignee_id=None")]
    counts = call(labels+"?with_counts=true&search=needs")
    assert len(counts)==1 and counts[0]["open_issues_count"]==1 and counts[0]["closed_issues_count"]==0
    call(path, owner, "PUT", {"state_event":"close"})
    assert call(labels+"?with_counts=true&search=needs")[0]["closed_issues_count"] == 1
    call(path, owner, "PUT", {"state_event":"reopen"})
    if client:
        import gitlab
        sdk = gitlab.Gitlab(base, private_token=v4.token(owner), per_page=1).projects.get("alice/demo")
        label = sdk.labels.get("needs review")
        label.new_name = "Ready"
        label.priority = 4
        label.save()
        assert label.name == "Ready" and label.priority == 4
        assert sdk.members.get(uid).username == "reader"
        obj = sdk.issues.get(created["iid"])
        obj.labels = ["Ready","SDK"]
        obj.assignee_ids = [uid]
        obj.save()
        assert sdk.issues.list(labels=["Ready","SDK"],assignee_id=uid,get_all=True)[0].iid == created["iid"]
        temp = sdk.labels.create({"name":"Short lived","color":"#223344"})
        temp.delete()
        assert not sdk.labels.list(search="Short lived",get_all=True)
    else:
        call(labels+"/"+str(lid),owner,"PUT",{"new_name":"Ready","priority":4})
        call(path,owner,"PUT",{"labels":"Ready,SDK","assignee_ids":str(uid)})
    assert call(labels+"/Ready")["id"] == lid
    call(labels+"/"+str(lid), owner,"PUT",{"priority":None,"archived":True})
    assert call(labels+"?archived=true")[0]["id"] == lid
    assert call(labels+"/"+str(lid))["priority"] is None
    call(labels+"/"+str(lid),owner,"PUT",{"archived":False})
    call(labels+"/SDK",owner,"DELETE",expected=204)
    assert call(path)["labels"] == ["Ready"]
    call(membership,owner,"DELETE",expected=204)
    assert call(path)["assignees"] == [] and call(path)["assignee"] is None
    call(membership,owner,"PUT",{"role":"reader"},204)
    assert call(path)["assignee"] is None
    assert call(path,reader,"PUT",{"assignee_ids":[uid]})["assignee"]["id"] == uid
    assert call(path,reader,"PUT",{"labels":[]})["labels"] == []
    call(path,owner,"PUT",{"assignee_ids":[aid],"labels":["Ready"]})
    print("PASS: scoped label CRUD, SDK save/delete, intersection filters, parallel changes, assignee ACL and revocation")
    return path, lid


def restored(base, path, label_id, who, api):
    issue = json.loads(api(base,path,who)[1])
    assert issue["assignee"]["username"]=="alice" and issue["labels"]==["Ready"]
    label = json.loads(api(base,path.split("/issues/")[0]+"/labels/"+str(label_id),who)[1])
    assert label["name"]=="Ready" and label["id"]==label_id
