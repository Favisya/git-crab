"""Issue lifecycle, repository membership and project-local numbering over HTTP."""
import concurrent.futures
from datetime import datetime
import json
import v4

def check(base, owner, reader, stranger, api, client):
    path="/api/v4/projects/alice%2Fdemo/issues"
    def create(key):
        status,body=api(base,path,reader,"POST",{"title":"Find issue "+str(key),"description":"Initial details"})
        assert status==201,(status,body)
        return json.loads(body)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        items=sorted(pool.map(create,range(4)),key=lambda i:i["iid"])
    assert [i["iid"] for i in items]==[1,2,3,4]
    assert all(i["author"]["username"]=="reader" and i["state"]=="opened" for i in items)
    primary=items[0]
    one=path+"/"+str(primary["iid"])
    assert api(base,one,stranger)[0]==404
    assert api(base,path,stranger,"POST",{"title":"Foreign"})[0]==404
    assert api(base,path,reader,"POST",{"title":"  "})[0]==400
    other="/api/v4/projects/alice%2Farchived/issues"
    status,data=api(base,other,owner,"POST",{"title":"First archived issue"})
    assert status==201 and json.loads(data)["iid"]==1 and json.loads(data)["id"]!=primary["id"]
    status,data=api(base,path,owner,"POST",{"title":"Owner only"})
    owned=json.loads(data)
    assert status==201 and owned["iid"]==5
    status,data=api(base,path+"/5",reader,"PUT",{"title":"Reader edit"})
    assert status==200 and json.loads(data)["title"]=="Reader edit"
    assert json.loads(api(base,path+"/5",owner)[1])["title"]=="Reader edit"
    assert api(base,one,reader,"PUT",{"title":"Customer report","description":"Details from user"})[0]==200
    # Concurrent independent edits preserve both fields.
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        title=pool.submit(api,base,one,owner,"PUT",{"title":"Support request"})
        issue_state=pool.submit(api,base,one,reader,"PUT",{"state_event":"close"})
        assert title.result()[0]==issue_state.result()[0]==200
    updated=json.loads(api(base,one,reader)[1])
    assert updated["title"]=="Support request" and updated["state"]=="closed" and updated["closed_by"]["username"]=="reader"
    assert json.loads(api(base,one,owner,"PUT",{"state_event":"close"})[1])["closed_at"]==updated["closed_at"]
    assert [i["iid"] for i in json.loads(api(base,path+"?state=closed&search=support",reader)[1])]==[primary["iid"]]
    assert api(base,one,reader,"PUT",{"state_event":"reopen"})[0]==200
    comments=one+"/notes"
    status,data=api(base,comments,owner,"POST",{"body":"Maintainer note"})
    note=json.loads(data); assert status==201 and note["noteable_id"]==primary["id"]
    one_note=comments+"/"+str(note["id"])
    assert api(base,one_note,reader,"PUT",{"body":"Change others"})[0]==403
    assert api(base,one_note,reader,"DELETE")[0]==403
    assert api(base,one_note,owner,"PUT",{"body":"Updated note"})[0]==200
    assert api(base,other+"/1/notes/"+str(note["id"]),owner)[0]==404
    status,data=api(base,comments,reader,"POST",{"body":"My correction"})
    assert status==201
    assert api(base,comments+"/"+str(json.loads(data)["id"]),reader,"DELETE")[0]==204
    assert json.loads(api(base,one,reader)[1])["user_notes_count"]==1
    status,headers,data=v4.request(base+path+"?per_page=1&sort=asc",reader)
    # Transaction timestamps reflect request start order. Contending creators can acquire the counter lock in another order.
    oldest=min(items+[owned],key=lambda item:(datetime.fromisoformat(item["created_at"]),item["iid"]))
    assert status==200 and headers["X-Total"]=="5" and json.loads(data)[0]["iid"]==oldest["iid"]
    if client:
        import gitlab
        project=gitlab.Gitlab(base,private_token=v4.token(reader)).projects.get("alice/demo")
        issue=project.issues.create({"title":"SDK issue"})
        assert issue.iid==6 and issue.state=="opened"
        issue.description="Updated through python-gitlab"; issue.save()
        sdk_note=issue.notes.create({"body":"Client note"})
        assert issue.notes.get(sdk_note.id).body=="Client note"
        issue.state_event="close"; issue.save()
        assert project.issues.get(issue.iid).state=="closed"
        assert [i.iid for i in project.issues.list(state="closed",iterator=True)]==[6]
    return one,one_note

def check_merge_requests(base,owner,writer,stranger,work,env,first,api,git,client):
    path="/api/v4/projects/alice%2Fdemo"
    mrs=path+"/merge_requests"
    related=path+"/issues/1/related_merge_requests"
    remote=base+"/alice/demo.git"
    tip=git(env,"rev-parse","HEAD",cwd=work).stdout.decode().strip()
    git(env,"push",remote,first+":refs/heads/external-base","HEAD:refs/heads/external-feature",cwd=work,credentials=owner)
    data={"source_branch":"external-feature","target_branch":"external-base","title":"Fix packaging","description":"Details for #1, alongside #10"}
    status,raw=api(base,mrs,writer,"POST",data)
    assert status==201,(status,raw)
    mr=json.loads(raw); number=mr["iid"]
    url=mrs+"/"+str(number)
    assert mr["state"]=="opened" and mr["sha"]==tip
    assert url.endswith(str(number)) and api(base,url,stranger)[0]==404
    assert json.loads(api(base,related,writer)[1])[0]["id"]==mr["id"]
    assert api(base,url,writer,"PUT",{"state_event":"close"})[0]==200
    assert json.loads(api(base,mrs+"?state=closed&search=packaging",owner)[1])[0]["iid"]==number
    assert json.loads(api(base,url,writer,"PUT",{"state_event":"reopen"})[1])["state"]=="opened"
    member="/api/projects/alice/demo/members/reader"
    assert api(base,member,owner,"PUT",{"role":"reader"})[0]==204
    assert api(base,url+"/merge",writer,"PUT",{"sha":tip})[0]==401
    assert api(base,member,owner,"PUT",{"role":"writer"})[0]==204
    assert api(base,url+"/merge",writer,"PUT",{"sha":first})[0]==409
    assert api(base,url+"/merge",owner,"PUT",{"sha":first})[0]==409
    assert api(base,url+"/merge",owner,"PUT",{"sha":tip,"base_sha":tip})[0]==409
    assert api(base,url+"/merge",owner,"PUT",{"sha":tip,"squash":True,"strategy":"merge_commit"})[0]==400
    if client:
        import gitlab
        project=gitlab.Gitlab(base,private_token=v4.token(owner)).projects.get("alice/demo")
        model=project.mergerequests.get(number)
        assert model.title=="Fix packaging"
        merged=model.merge(sha=tip)
        assert merged["state"]=="merged",merged
    else:
        assert api(base,url+"/merge",owner,"PUT",{"sha":tip})[0]==200
    done=json.loads(api(base,url,owner)[1])
    assert done["state"]=="merged" and done["merge_commit_sha"]==tip
    assert json.loads(api(base,mrs+"?state=merged&search=packaging",writer)[1])[0]["id"]==mr["id"]
    assert json.loads(api(base,related,writer)[1])[0]["state"]=="merged"
    assert git(env,"ls-remote",remote,"refs/heads/external-base",credentials=owner).stdout.decode().split()[0]==tip
    no_link=data|{"title":"Other change","description":"linked to #10 only"}
    status,raw=api(base,mrs,owner,"POST",no_link)
    assert status==201
    second=json.loads(raw)
    assert [m["iid"] for m in json.loads(api(base,related,owner)[1])]==[number]
    status,note=api(base,path+"/issues/1/notes",writer,"POST",{"body":"Also see !"+str(second["iid"])})
    assert status==201
    assert [m["iid"] for m in json.loads(api(base,related,writer)[1])]==[second["iid"],number]
    assert api(base,path+"/issues/1/notes/"+str(json.loads(note)["id"]),writer,"DELETE")[0]==204
    assert [m["iid"] for m in json.loads(api(base,related,writer)[1])]==[number]
    git(env,"push",remote,"--delete","external-feature",cwd=work,credentials=owner)
    assert json.loads(api(base,url+"/merge",owner,"PUT",{"sha":tip})[1])["sha"]==tip
    return number
