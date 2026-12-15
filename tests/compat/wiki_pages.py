"""Exercise the project wiki API and the independent wiki Git repository on CE and Forge."""
import argparse
from urllib.parse import quote
from uuid import uuid4
from run import api, disposable_server, smoke


def exercise(root,env,base,user,token):
    def call(path,method="GET",data=None,status=200):
        code,result=api(base,token,path,method,data)
        assert code==status,(method,path,code,status)
        return result
    project=call("/projects","POST",{"name":"handbook-"+uuid4().hex[:12],"visibility":"private","initialize_with_readme":True},201)
    prefix="/projects/"+str(project["id"])
    wiki=prefix+"/wikis"
    git_url=project["http_url_to_repo"][:-4]+".wiki.git"
    credentials=smoke.auth(user,token)
    def remote(url,ref="main"):
        result=smoke.git(env,"ls-remote",url,"refs/heads/"+ref,credentials=credentials)
        return result.stdout.decode().split()[0]
    project_head=remote(project["http_url_to_repo"])
    assert call(wiki)==[]
    assert smoke.api(base,"/api/v4"+wiki)[0]==404
    p=call(wiki,"POST",{"title":"Docs/Getting Started","content":"# Getting started\nWelcome!\n","message":"Create handbook"},201)
    assert p["slug"]=="Docs/Getting-Started" and p["title"]=="Getting Started" and p["format"]=="markdown"
    assert p["encoding"]=="UTF-8" and p["front_matter"]=={} and isinstance(p["wiki_page_meta_id"],int)
    original=remote(git_url)
    address=wiki+"/"+quote(p["slug"],safe="")
    assert call(address)==p
    assert call(wiki+"?with_content=true")==[p]
    assert call(wiki)==[{k:p[k] for k in ("format","title","slug","wiki_page_meta_id")}]
    call(wiki,"POST",{"title":"Docs/Getting Started","content":"duplicate"},400)
    destination="Guide/Install"
    changed=call(address,"PUT",{"title":destination,"content":"# Install\nstep two\n","message":"Move handbook"})
    assert changed["wiki_page_meta_id"]==p["wiki_page_meta_id"] and changed["slug"]==destination
    call(address,status=404)
    final=remote(git_url)
    assert original!=final
    moved=wiki+"/"+quote(destination,safe="")
    assert call(moved)==changed
    assert call(address+"?version="+original)["content"]==p["content"]
    checkout=root/"wiki"
    smoke.git(env,"clone",git_url,checkout,credentials=credentials)
    def git(*args):return smoke.git(env,*args,cwd=checkout).stdout
    assert git("show",original+":Docs/Getting-Started.md")==p["content"].encode()
    assert git("show","HEAD:Guide/Install.md")==changed["content"].encode()
    assert git("log","-1","--format=%s").decode().strip()=="Move handbook"
    assert git("merge-base","--is-ancestor",original,final)==b""
    assert remote(project["http_url_to_repo"])==project_head
    call(moved,"DELETE",status=204)
    assert call(wiki)==[] and call(moved+"?version="+final)["content"]==changed["content"]
    # The same Git history is visible to the REST API after an ordinary push.
    smoke.git(env,"pull","--ff-only",cwd=checkout,credentials=credentials)
    git("config","user.name","Wiki author")
    git("config","user.email","wiki@example.invalid")
    old_file=checkout/"Guide"/"Start.md"
    old_file.parent.mkdir(exist_ok=True)
    old_file.write_text("First from Git\n")
    git("add","Guide/Start.md")
    git("commit","-m","Add guide from Git")
    added=git("rev-parse","HEAD").decode().strip()
    old_file.write_text("Revised from Git\n")
    git("commit","-am","Revise guide from Git")
    smoke.git(env,"push","origin","HEAD:main",cwd=checkout,credentials=credentials)
    added_path=wiki+"/Guide%2FStart"
    revised=call(added_path)
    assert revised["content"]=="Revised from Git\n"
    assert call(added_path+"?version="+added)["content"]=="First from Git\n"
    git("mv","Guide/Start.md","Guide/Finish.md")
    git("commit","-m","Rename guide from Git")
    smoke.git(env,"push","origin","HEAD:main",cwd=checkout,credentials=credentials)
    assert call(wiki+"/Guide%2FFinish")["content"]==revised["content"]
    call(added_path,status=404)
    assert remote(project["http_url_to_repo"])==project_head
    home=call(wiki,"POST",{"title":"Home","content":"Welcome"} ,201)
    assert home["slug"]=="Home" and call(wiki+"/Home")==home
    smoke.git(env,"pull","--ff-only",cwd=checkout,credentials=credentials)
    assert git("show","HEAD:Home.md")==b"Welcome"
    for visibility in ("private","public"):
        access_project=call("/projects","POST",{"name":"wiki-visibility-"+uuid4().hex[:8],"visibility":visibility},201)
        resource="/projects/"+str(access_project["id"])
        for level in ("disabled","private","enabled"):
            state=call(resource,"PUT",{"wiki_access_level":level})
            assert state["wiki_enabled"]==(level!="disabled") and state["wiki_access_level"]==level
            expected=404 if visibility=="private" else 200 if level=="enabled" else 403
            assert smoke.api(base,"/api/v4"+resource+"/wikis")[0]==expected
            call(resource+"/wikis",status=403 if level=="disabled" else 200)
    print("PASS: private wiki lifecycle, nested paths, stable page ID on rename, historical content, independent wiki clone, multi-commit Git push, rename and historical API content, three access modes on private and public projects")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--base");args=parser.parse_args()
    with disposable_server(args.base, prefix='forge-wiki-') as (root, env, base, user, token):
        exercise(root,env,base,user,token)
