"""Exercise competing Git writers and concurrent duplicate page creation against the same wiki."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile
from threading import Barrier

import smoke


def exercise(root):
    env=os.environ.copy()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(root,env) as base:
            status,project=smoke.api(base,"/api/v4/projects",auth,"POST",{"name":"manual","visibility":"private","initialize_with_readme":True})
            assert status==201
            wiki="/api/v4/projects/"+str(json.loads(project)["id"])+"/wikis"
            gate=Barrier(6)
            def create(i):
                gate.wait()
                code,body=smoke.api(base,wiki,auth,"POST",{"title":"Home","content":f"edition {i}\n"})
                return i,code,body
            with ThreadPoolExecutor(max_workers=6) as pool:
                created=list(pool.map(create,range(6)))
            assert sorted(row[1] for row in created)==[201]+[400]*5
            first=next(json.loads(body) for _,code,body in created if code==201)
            public=smoke.run("ssh-keygen","-y","-f",root/"repos"/".forge-ssh-host-key",env=env).stdout
            (root/"known-hosts").write_bytes(b"forge-test "+public)
            key,_=smoke.register_key(root,env,base,"owner",auth)
            http=base+"/owner/manual.wiki.git"
            ssh=smoke.ssh_url(root).replace("/alice/demo.git","/owner/manual.wiki.git")
            clients=[]
            for name,url,settings,credentials in (("http",http,env,auth),("ssh",ssh,smoke.ssh_context(root,env,key),None)):
                path=root/name
                smoke.git(settings,"clone",url,path,credentials=credentials)
                (path/"Home.md").write_text("from "+name+"\n")
                smoke.git(settings,"-c","user.name=Editor","-c","user.email=editor@example.invalid","commit","-am","Edit over "+name,cwd=path)
                clients.append((name,path,settings,credentials))
            gate=Barrier(2)
            def push(client):
                name,path,settings,credentials=client
                gate.wait()
                result=smoke.git(settings,"push","origin","HEAD:main",cwd=path,credentials=credentials,check=False)
                return name,path,result.returncode
            with ThreadPoolExecutor(max_workers=2) as pool:
                attempted=list(pool.map(push,clients))
            assert sum(code==0 for _,_,code in attempted)==1
            winner,path,_=next(row for row in attempted if row[2]==0)
            winner_sha=smoke.git(env,"rev-parse","HEAD",cwd=path).stdout.decode().strip()
            for query in ("","?version="+winner_sha):
                code,data=smoke.api(base,wiki+"/Home"+query,auth)
                assert code==200
                final=json.loads(data)
                assert final["wiki_page_meta_id"]==first["wiki_page_meta_id"] and final["content"]=="from "+winner+"\n"
            canonical=next((root/"repos").glob("*.git/forge-wiki.git"))
            assert smoke.git(env,"--git-dir",canonical,"rev-list","--count","main").stdout.strip()==b"2"
            assert smoke.git(env,"--git-dir",canonical,"show","main:Home.md").stdout.decode()==final["content"]
            smoke.git(env,"--git-dir",canonical,"fsck","--full","--no-dangling")
    print("PASS: six concurrent creates record one page, concurrent HTTP and SSH pushes select one head, Git and REST agree on SHA, history and bytes")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-wiki-concurrent-") as tmp:
        exercise(Path(tmp))
