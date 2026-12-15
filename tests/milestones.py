"""Cover project milestones, issue and review links with HTTP and python-gitlab."""
import concurrent.futures
import json
import v4

def exercise(base, owner, reader, stranger, api, client):
    root = "/api/v4/projects/alice%2Fdemo"
    catalog = root + "/milestones"
    def call(path, who=owner, method="GET", data=None, status=200):
        code, body = api(base,path,who,method,data)
        assert code==status,(path,code,status,body[:220])
        return json.loads(body) if body else None
    # At this point in smoke.py reader has been granted the writer role.
    entry={"title":"Winter release","description":"Prepare distribution","start_date":"2026-12-01","due_date":"2026-12-24"}
    item=call(catalog,reader,"POST",entry,201)
    mid=item["id"]
    path=catalog+"/"+str(mid)
    assert item["iid"]==1 and item["state"]=="active" and item["due_date"]=="2026-12-24"
    assert call(path,stranger,status=404)["message"]
    duplicate = call(catalog,owner,"POST",entry,400)
    assert duplicate == {"message":'Failed to create milestone {:title=>["already being used for another group or project milestone."]}'}
    invalid = call(path,owner,"PUT",{"due_date":"2026-10-01"},400)
    assert invalid == {"message":'Failed to update milestone {:due_date=>["must be greater than start date"]}'}
    assert call(path)["due_date"]=="2026-12-24"
    call(path,reader,"PUT",{"due_date":None})
    assert call(path)["due_date"] is None
    other="/api/v4/projects/alice%2Farchived/milestones"
    foreign=call(other,owner,"POST",entry,201)
    assert foreign["iid"]==1 and foreign["id"]!=mid
    call(other+"/"+str(mid),owner,status=404)
    marker=call(root+"/issues",reader,"POST",{"title":"Milestone issue","milestone_id":mid},201)
    issue_path=root+"/issues/"+str(marker["iid"])
    assert marker["milestone"]==call(path)
    call(issue_path,owner,"PUT",{"title":"Should roll back","milestone_id":foreign["id"]},400)
    assert call(issue_path)["title"]=="Milestone issue"
    mr=call(root+"/merge_requests",reader,"POST",{"title":"Release review","source_branch":"main","target_branch":"topic","milestone_id":mid},201)
    review_path=root+"/merge_requests/"+str(mr["iid"])
    assert mr["milestone"]["id"]==mid
    assert [m["id"] for m in call(path+"/merge_requests")]==[mr["id"]]
    assert [i["id"] for i in call(path+"/issues")]==[marker["id"]]
    assert call(root+"/issues?milestone=Winter%20release")[0]["id"]==marker["id"]
    reviews=root+"/merge_requests"
    assert [r["id"] for r in call(reviews+"?milestone=Winter%20release")]==[mr["id"]]
    assert [r["id"] for r in call(reviews+"?milestone_id=Any&per_page=1")]==[mr["id"]]
    assert call(reviews+"?milestone_id="+str(foreign["id"]))==[]
    call(reviews+"?milestone_id=-3",owner,status=400)
    assert all(r["milestone"] is None for r in call(reviews+"?milestone=None"))
    call(review_path,reader,"PUT",{"milestone_id":0})
    assert call(reviews+"?milestone=Winter%20release")==[]
    assert call(path+"/merge_requests")==[]
    call(review_path,reader,"PUT",{"milestone_id":mid})
    if client:
        import gitlab
        sdk=gitlab.Gitlab(base,private_token=v4.token(reader),per_page=1).projects.get("alice/demo")
        filters={"milestone":"Winter release","source_branch":"main","target_branch":"topic",
                 "author_id":mr["author"]["id"],"state":"opened"}
        assert [r.id for r in sdk.mergerequests.list(iterator=True,**filters)]==[mr["id"]]
        assert list(sdk.mergerequests.list(iterator=True,**(filters|{"target_branch":"missing"})))==[]
        assert list(sdk.mergerequests.list(iterator=True,**(filters|{"source_branch":"missing"})))==[]
        assert list(sdk.mergerequests.list(iterator=True,**(filters|{"author_id":999999999})))==[]
        filters.pop("author_id")
        assert [r.id for r in sdk.mergerequests.list(iterator=True,**filters,author_username=mr["author"]["username"])]==[mr["id"]]
        assert list(sdk.mergerequests.list(iterator=True,**filters,author_username="unknown"))==[]
        call(reviews+"?author_id=1&author_username=alice",owner,status=400)
        model=sdk.milestones.get(mid)
        assert [i.id for i in model.issues()]==[marker["id"]]
        assert [r.id for r in model.merge_requests()]==[mr["id"]]
        temp=sdk.milestones.create({"title":"Temporary"})
        sdk.issues.get(marker["iid"]).manager.update(marker["iid"],{"milestone_id":temp.id})
        sdk.mergerequests.update(mr["iid"],{"milestone_id":temp.id})
        temp.delete()
        assert call(issue_path)["milestone"] is None and call(review_path)["milestone"] is None
        call(issue_path,reader,"PUT",{"milestone_id":mid})
        call(review_path,reader,"PUT",{"milestone_id":mid})
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        edit=pool.submit(call,path,owner,"PUT",{"description":"Ready for packaging"})
        close=pool.submit(call,path,reader,"PUT",{"state_event":"close"})
        assert edit.result()["id"]==close.result()["id"]==mid
    assert call(catalog+"?state=closed&search=packaging")[0]["title"]=="Winter release"
    assert call(issue_path)["milestone"]["state"]=="closed"
    call(path,owner,"PUT",{"state_event":"activate"})
    # The next SDK scenario opens its own merge request for this branch pair.
    assert call(review_path,reader,"PUT",{"state_event":"close"})["state"]=="closed"
    print("PASS: milestone dates, project scope, SDK lists, issue and MR assignments, deletion and independent concurrent edits")
    return path,issue_path,review_path


def restored(base, saved, who, api):
    path,issues,reviews=saved
    item=json.loads(api(base,path,who)[1])
    assert item["description"]=="Ready for packaging" and item["state"]=="active"
    for child in [issues,reviews]:
        assert json.loads(api(base,child,who)[1])["milestone"]==item
