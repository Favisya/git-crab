"""Exercise recoverable project removal, read-only access, restoration and path collisions on disposable instances."""
import argparse
import base64
from urllib.parse import quote
from uuid import uuid4

from run import api, disposable_server, smoke


def exercise(root,env,base,user,token):
    slug="lifecycle-"+uuid4().hex[:12]
    title="Lifecycle "+slug
    def call(path,method="GET",data=None,expected=200):
        code,result=api(base,token,path,method,data)
        assert code==expected,(method,path,code,expected)
        return result
    p=call("/projects","POST",{"name":title,"path":slug,"initialize_with_readme":True},201)
    scope="/projects/"+str(p["id"])
    old="/projects/"+quote(p["path_with_namespace"],safe="")
    remote=p["http_url_to_repo"]
    credentials=smoke.auth(user,token)
    checkout=root/"clone"
    smoke.git(env,"clone",remote,checkout,credentials=credentials)
    sha=smoke.git(env,"rev-parse","HEAD",cwd=checkout).stdout.strip()
    def verify(project,*,archived,marked):
        assert project["id"]==p["id"] and project["archived"]==archived
        assert bool(project["marked_for_deletion_on"])==marked
        assert project["marked_for_deletion_at"]==project["marked_for_deletion_on"]
    def readonly():
        content=call(scope+"/repository/files/README.md?ref=main")
        assert base64.b64decode(content["content"])
        call(scope+"/repository/branches","POST",{"branch":"blocked-write","ref":"main"},403)
        call(scope+"/issues","POST",{"title":"blocked-write"},403)
        assert sha in smoke.git(env,"ls-remote",remote,"refs/heads/main",credentials=credentials).stdout
        rejected=smoke.git(env,"push",remote,"HEAD:refs/heads/blocked-write",cwd=checkout,credentials=credentials,check=False)
        assert rejected.returncode!=0
        assert not smoke.git(env,"ls-remote",remote,"refs/heads/blocked-write",credentials=credentials).stdout
    verify(call(scope),archived=False,marked=False)
    call(scope+"/restore","POST",expected=400)
    verify(call(scope+"/archive","POST",expected=201),archived=True,marked=False)
    readonly()
    verify(call(scope+"/unarchive","POST",expected=201),archived=False,marked=False)
    assert call(scope,"DELETE",expected=202)=={"message":"202 Accepted"}
    marked=call(scope)
    verify(marked,archived=False,marked=True)
    assert marked["path"]==slug+"-deletion_scheduled-"+str(p["id"])
    assert call(old)["id"]==p["id"]
    call(scope,"DELETE",expected=400)
    readonly()
    restored=call(scope+"/restore","POST",expected=201)
    assert restored["path"]==slug and restored["name"]==title
    assert smoke.git(env,"push",remote,"HEAD:refs/heads/restored",cwd=checkout,credentials=credentials).returncode==0
    call(scope,"DELETE",expected=202)
    replacement=call("/projects","POST",{"path":slug,"name":title},201)
    assert replacement["id"]!=p["id"] and call(old)["id"]==replacement["id"]
    restored=call(scope+"/restore","POST",expected=201)
    assert restored["path"].startswith(slug+"-") and len(restored["path"])==len(slug)+6
    assert restored["name"].startswith(title+"-") and call(old)["id"]==replacement["id"]
    assert sha in smoke.git(env,"ls-remote",restored["http_url_to_repo"],"refs/heads/restored",credentials=credentials).stdout
    print("PASS: project archive, owner restoration, Git and issue writes denied while frozen, stable numeric ID and alias, colliding restore preserves both projects")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--base");args=parser.parse_args()
    with disposable_server(args.base, prefix='project-cycle-') as (root, env, base, user, token):
        exercise(root,env,base,user,token)
