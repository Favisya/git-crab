"""Compare confidential issue visibility and votes on Forge and GitLab CE 19.6.2."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib import request
import uuid

from run import server, smoke


def check(root, env, base, user, token, local):
    reader = smoke.run(smoke.BINARY,"create-user","reader",env=env).stdout.decode().strip() if local else env["QA_READER_TOKEN"]
    def call(path, actor=None, method="GET", payload=None, expected=200):
        status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+actor if actor else None,method,payload)
        assert status==expected,(path,method,status,expected)
        return json.loads(raw) if raw else None
    name = "qa-issue-vis-"+uuid.uuid4().hex[:10]
    project = call("/projects",token,"POST",{"name":name,"visibility":"public"},201)
    scope = "/projects/"+str(project["id"])
    issues = scope+"/issues"
    ordinary = call(issues,token,"POST",{"title":"Ordinary"},201)
    private = call(issues,token,"POST",{"title":"Confidential","confidential":True},201)
    public_path = issues+"/"+str(ordinary["iid"])
    private_path = issues+"/"+str(private["iid"])
    def visible(actor, suffix=""):
        return [i["iid"] for i in call(issues+suffix,actor)]
    for actor in (None,reader):
        assert visible(actor)==[ordinary["iid"]]
        assert visible(actor,"?confidential=true")==[]
        assert visible(actor,"?search=Confidential")==[]
        call(private_path,actor,expected=404)
        call(private_path+"/award_emoji",actor,expected=404)
    assert visible(token,"?confidential=true")==[private["iid"]]
    # Pagination headers must count the records visible to this viewer.
    with request.urlopen(base+"/api/v4"+issues+"?per_page=1") as response:
        assert response.headers["X-Total"]=="1"
    for actor in (token,reader):
        up=call(public_path+"/award_emoji",actor,"POST",{"name":"+1"},201)
        assert up["name"]=="thumbsup" and up["awardable_id"]==ordinary["id"]
        call(public_path+"/award_emoji",actor,"POST",{"name":"thumbsup"},404)
    down=call(public_path+"/award_emoji",reader,"POST",{"name":"thumbsdown"},201)
    assert call(public_path)["upvotes"]==2 and call(public_path)["downvotes"]==1
    assert len(call(public_path+"/award_emoji"))==3
    who=call("/user",reader)["id"]
    call(scope+"/members",token,"POST",{"user_id":who,"access_level":20},201)
    assert call(private_path,reader)["confidential"]
    assert call(public_path,reader,"PUT",{"confidential":True})["confidential"]
    call(public_path,None,expected=404)
    assert not call(public_path,reader,"PUT",{"confidential":False})["confidential"]
    award=call(private_path+"/award_emoji",reader,"POST",{"name":"thumbsup"},201)
    assert call(private_path,token)["upvotes"]==1
    call(private_path+"/award_emoji/"+str(award["id"]),None,expected=404)
    call(scope+"/members/"+str(who),token,"DELETE",expected=204)
    call(private_path,reader,expected=404)
    call(private_path+"/award_emoji/"+str(award["id"]),reader,expected=404)
    call(public_path+"/award_emoji/"+str(down["id"]),reader,"DELETE",expected=204)
    assert call(public_path)["downvotes"]==0
    assert call(private_path,token,"PUT",{"confidential":False})["confidential"] is False
    assert call(private_path)["iid"]==private["iid"]
    updated=call(public_path,token,"PUT",{"confidential":True})
    assert updated["confidential"] is True
    assert visible(None)==[private["iid"]]
    call(public_path,reader,expected=404)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",help="Disposable CE. Set QA_USERNAME, QA_TOKEN and QA_READER_TOKEN for a second ordinary user.")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="issue-vis-") as directory:
        root,env=Path(directory),os.environ.copy()
        with server(root,env,args.base) as target:
            check(root,env,*target,not args.base)
    print("PASS: public and confidential issues, scoped filters and pagination, Reporter access and revocation, real votes and counts")
