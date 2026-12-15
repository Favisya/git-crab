"""Verify wiki history, durable Git publication and a clean PostgreSQL and repository restore."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time

import smoke


def exercise(root, restore_binary=None):
    env=os.environ.copy()
    live, restored, backup=root/"live",root/"restored",root/"backup"
    live.mkdir()
    restored.mkdir()
    def cli(*args):
        return smoke.run(smoke.BINARY,*args,env=env)
    def call(base,path,method="GET",data=None,status=200):
        actual,body=smoke.api(base,"/api/v4"+path,owner,method,data)
        assert actual==status,(method,path,actual,status)
        return json.loads(body) if body else None
    def head(url):
        return smoke.git(env,"ls-remote",url,"refs/heads/main",credentials=owner).stdout.decode().split()[0]
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        token=cli("create-user","owner").stdout.decode().strip()
        owner=smoke.auth("owner",token)
        outsider=smoke.auth("visitor",cli("create-user","visitor").stdout.decode().strip())
        with smoke.application(live,env) as base:
            project=call(base,"/projects","POST",{"name":"handbook","visibility":"private","initialize_with_readme":True},201)
            resource="/projects/"+str(project["id"])
            wiki=resource+"/wikis"
            url=base+"/owner/handbook.wiki.git"
            page=call(base,wiki,"POST",{"title":"home","content":"original\n"},201)
            initial=head(url)
            checkout=live/"client"
            smoke.git(env,"clone",url,checkout,credentials=owner)
            def git(*args,check=True):
                return smoke.git(env,*args,cwd=checkout,credentials=owner,check=check)
            git("config","user.name","Handbook editor")
            git("config","user.email","editor@example.invalid")
            (checkout/"home.md").write_text("updated\n")
            git("commit","-am","Publish wiki")
            git("push","origin","HEAD:main")
            final=head(url)
            assert final!=initial
            assert call(base,wiki+"/home")["wiki_page_meta_id"]==page["wiki_page_meta_id"]
            assert call(base,wiki+"/home?version="+initial)["content"]=="original\n"
            assert smoke.git(env,"ls-remote",url,credentials=outsider,check=False).returncode
            assert smoke.api(base,"/api/v4"+wiki,outsider)[0]==404
            # A later edit cannot be folded silently into an earlier Git checkout.
            call(base,wiki+"/home","PUT",{"content":"current head\n"})
            durable=head(url)
            (checkout/"home.md").write_text("competing change\n")
            git("commit","-am","Stale checkout")
            assert git("push","origin","HEAD:main",check=False).returncode
            assert head(url)==durable
            canonical=next((live/"repos").glob("*.git/forge-wiki.git"))
            def local(*args):
                return smoke.git(env,"--git-dir",canonical,*args).stdout
            local("update-ref","refs/forge/wiki-prepared",durable)
            local("update-ref","refs/heads/main",final,durable)
            assert head(url)==durable
            assert local("for-each-ref","refs/forge/wiki-prepared")==b""
            call(base,resource+"/archive","POST",status=201)
            git("fetch","origin")
            git("reset","--hard","origin/main")
            (checkout/"archive.md").write_text("archived project")
            git("add","archive.md")
            git("commit","-m","Archived project change")
            assert git("push","origin","HEAD:main",check=False).returncode
            assert head(url)==durable
            call(base,resource+"/unarchive","POST",status=201)
            call(base,resource+"/repository_size","POST",status=201)
            for _ in range(100):
                stats=call(base,resource+"?statistics=true")["statistics"]
                if stats["wiki_size"]>0: break
                time.sleep(.10)
            assert stats["wiki_size"]>0 and stats["storage_size"]>=stats["repository_size"]+stats["wiki_size"]
        cli("backup","--repos",live/"repos","--destination",backup)
        assert json.loads(cli("verify-backup","--source",backup,"--git-fsck").stdout)["git_fsck"]
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(restore_binary or smoke.BINARY,"restore","--source",backup,"--repos",restored/"repos",env=env)
        with smoke.application(restored,env,binary=restore_binary) as base:
            assert head(base+"/owner/handbook.wiki.git")==durable
            assert call(base,wiki+"/home")["wiki_page_meta_id"]==page["wiki_page_meta_id"]
            assert call(base,wiki+"/home")["content"]=="current head\n"
            assert call(base,wiki+"/home?version="+final)["content"]=="updated\n"
            assert call(base,wiki+"/home?version="+initial)["content"]=="original\n"
            assert smoke.api(base,"/api/v4"+wiki,outsider)[0]==404
    print("PASS: protected private wiki, stale push, archive freeze, Git ref recovery from the committed DB tip, wiki size, fsck and clean restore of three versions and stable page ID")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--restore-binary",type=Path,help="Forge binary for the restore and restored server")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-wiki-recovery-") as tmp:
        exercise(Path(tmp),args.restore_binary.resolve() if args.restore_binary else None)
