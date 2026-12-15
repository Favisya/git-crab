"""Check multi-file atomic commits over the GitLab API on both Forge and GitLab CE."""
import argparse
import base64
import json
import os
from pathlib import Path
import tempfile
from uuid import uuid4

from run import server,smoke


def exercise(root,env,base,user,token):
    def api(path,method="GET",data=None,status=200):
        code,body=smoke.api(base,"/api/v4"+path,"Bearer "+token,method,data)
        assert code==status,(path,code,status)
        return json.loads(body) if body else None
    project=api("/projects","POST",{"name":"qa-batch-"+uuid4().hex[:10],"initialize_with_readme":True},201)
    url=base+"/"+project["path_with_namespace"]+".git"
    cred=smoke.auth(user,token);client=root/"client"
    smoke.git(env,"clone",url,str(client),credentials=cred)
    def git(*args):
        return smoke.git(env,*args,cwd=client,credentials=cred).stdout
    scope="/projects/"+str(project["id"])+"/repository"
    def batch(actions,branch="main",code=201,**opts):
        return api(scope+"/commits","POST",{"branch":branch,"commit_message":"Atomic change","actions":actions}|opts,code)
    original=git("rev-parse","HEAD").decode().strip()
    binary=b"\x00\x07\xff\x80"
    created=batch([{"action":"create","file_path":"new/code.txt","content":"first\n"},
                   {"action":"create","file_path":"bín.bin","encoding":"base64","content":base64.b64encode(binary).decode()}])
    assert created["parent_ids"]==[original] and created["title"]=="Atomic change"
    git("fetch","origin")
    sha=git("rev-parse","origin/main").decode().strip()
    assert sha==created["id"] and git("show",sha+":bín.bin")==binary and git("show",sha+":new/code.txt")==b"first\n"
    branch="feature"
    edited=batch([{"action":"update","file_path":"new/code.txt","content":"second\n","last_commit_id":sha},
                  {"action":"delete","file_path":"bín.bin"}],branch=branch,start_branch="main")
    git("fetch","origin")
    assert edited["parent_ids"]==[sha] and git("rev-parse","origin/feature").decode().strip()==edited["id"]
    assert git("show","origin/main:new/code.txt")==b"first\n"
    assert git("show","origin/feature:new/code.txt")==b"second\n"
    assert "bín.bin".encode() not in git("-c","core.quotePath=false","ls-tree","-r","--name-only","origin/feature")
    batch([{"action":"create","file_path":"must-not-appear","content":"partial"},
           {"action":"update","file_path":"nonexistent","content":"bad"}],code=400)
    git("fetch","origin")
    assert git("rev-parse","origin/main").decode().strip()==sha
    assert b"must-not-appear" not in git("ls-tree","-r","--name-only","origin/main")
    assert api(scope+"/commits/"+sha)["parent_ids"]==[original]


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--base");args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-batch-") as d:
        root,env=Path(d),os.environ.copy()
        with server(root,env,args.base) as (base,user,token):exercise(root,env,base,user,token)
    print("PASS: atomic text and binary commit, new branch and two actions, failed batch preserved the exact prior tip")
