"""Exercise simple project fields against a disposable Forge or GitLab CE instance."""
import argparse
from datetime import datetime
import json
import time
from urllib import request
from uuid import uuid4

from run import disposable_server, smoke


def exercise(env, base, token, local):
    def call(path,method="GET",data=None,expected=200):
        status,raw=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
        assert status==expected,(method,path,status,expected)
        return json.loads(raw) if raw else None
    name="qa-summary-"+uuid4().hex[:10]
    project=call("/projects","POST",{"name":name,"visibility":"public","topics":["Build Tools","git","git"]},201)
    scope="/projects/"+str(project["id"])
    def row(options=""):
        result=call("/projects?simple=true&search="+name+options)
        assert len(result)==1
        return result[0]
    fields=set("avatar_url created_at default_branch description forks_count http_url_to_repo id last_activity_at name name_with_namespace namespace path path_with_namespace readme_url ssh_url_to_repo star_count tag_list topics visibility web_url".split())
    empty=row()
    assert set(empty)==fields and empty["readme_url"] is None and empty["forks_count"]==0
    assert empty["topics"]==empty["tag_list"]==["Build Tools","git"]
    for field in ("last_activity_at","created_at"):
        assert datetime.fromisoformat(empty[field]).tzinfo is not None
    assert call(scope+"/star","POST",expected=201)["star_count"]==1
    call(scope+"/star","POST",expected=304)
    assert row("&starred=true")["star_count"]==1
    assert call(scope+"/unstar","POST",expected=201)["star_count"]==0
    call(scope+"/unstar","POST",expected=304)
    assert call("/projects?simple=true&starred=true&search="+name)==[]
    updated=call(scope,"PUT",{"topics":["zeta","alpha","alpha"]})
    assert updated["topics"]==["alpha","zeta"]
    assert row("&topic=alpha")["id"]==project["id"]
    assert call("/projects?simple=true&search="+name+"&topic=missing")==[]
    def readme(expected):
        deadline=time.monotonic()+60
        while True:
            url=row()["readme_url"]
            if url and expected in url: return url
            if time.monotonic()>=deadline: raise AssertionError(("README did not refresh",expected,url))
            time.sleep(.5)
    def write(path,body):
        return call(scope+"/repository/files/"+path,"POST",{"branch":"main","content":body,"commit_message":"Add project README"},201)
    write("readme.txt","plain edition")
    readme("readme.txt")
    write("README.md","# Seen by readers\n\n<script>window.untrusted_readme=true</script>")
    link=readme("README.md")
    with request.urlopen(link,timeout=20) as response:
        assert response.status==200
        page=response.read().decode()
        if local:
            assert "Seen by readers" in page and "&lt;script&gt;" in page and "<script>" not in page
    call(scope+"/repository/files/README.md","DELETE",{"branch":"main","commit_message":"Keep plain README"},204)
    readme("readme.txt")
    if local:
        # Forge publishes the activity timestamp when its durable push event is drained.
        deadline=time.monotonic()+5
        while time.monotonic()<deadline and row()["last_activity_at"]<=empty["last_activity_at"]:
            time.sleep(.1)
        assert row()["last_activity_at"]>empty["last_activity_at"]


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",help="Disposable CE server, set QA_USERNAME and QA_TOKEN.")
    args=parser.parse_args()
    with disposable_server(args.base, prefix='project-summary-') as (root, env, base, user, token):
        exercise(env,base,token,not args.base)
    print("PASS: actual simple project fields, empty and edited repository README, stars, topics, visibility and filters")
