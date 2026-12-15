"""Rehearse a CE project.wiki.bundle import, idempotent retry, policy and verified restore."""
import argparse
import json
import os
from pathlib import Path
import tarfile
import tempfile
from urllib.parse import quote

import smoke


def rehearse(root,archive,versions):
    env=os.environ.copy()
    with tarfile.open(archive,"r:gz") as tar:
        for name,local in [("./project.wiki.bundle","source.bundle"),("./tree/project/project_feature.ndjson","feature.ndjson")]:
            member=tar.getmember(name)
            assert member.isfile() and member.size<=128*1024*1024
            (root/local).write_bytes(tar.extractfile(member).read())
    source=root/"source.bundle"
    feature=root/"feature.ndjson"
    history=json.loads(versions.read_text())
    assert len(history)>=3 and history[-1]["sha"]!=history[0]["sha"]
    expected=history[-1]["sha"]
    live,restored=root/"live",root/"restored"
    live.mkdir()
    restored.mkdir()
    def cli(*args,check=True):
        return smoke.run(smoke.BINARY,*args,env=env,check=check)
    def restore(repo,settings=feature,check=True):
        return cli("import-wiki","--owner","owner","--name","manual","--repos",repo,
                   "--source",source,"--feature",settings,check=check)
    def verify(base):
        for revision in history:
            page=revision["page"]
            path=prefix+"/wikis/"+quote(page["slug"],safe="")
            actual,data=smoke.api(base,path+"?version="+revision["sha"],owner)
            assert actual==200,(path,actual)
            data=json.loads(data)
            assert all(data[k]==v for k,v in page.items() if k!="wiki_page_meta_id")
            seen=page_ids.setdefault(page["wiki_page_meta_id"],data["wiki_page_meta_id"])
            assert seen==data["wiki_page_meta_id"]
        assert smoke.api(base,prefix+"/wikis",visitor)[0]==403
        assert smoke.api(base,prefix+"/wikis")[0]==403
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        owner=smoke.auth("owner",cli("create-user","owner").stdout.decode().strip())
        visitor=smoke.auth("reader",cli("create-user","reader").stdout.decode().strip())
        with smoke.application(live,env) as base:
            status,project=smoke.api(base,"/api/v4/projects",owner,"POST",{"name":"manual","visibility":"public","initialize_with_readme":True})
            assert status==201
            prefix="/api/v4/projects/"+str(json.loads(project)["id"])
            regular=base+"/owner/manual.git"
            transport=base+"/owner/manual.wiki.git"
            def head(url):
                return smoke.git(env,"ls-remote",url,"HEAD",credentials=owner).stdout.decode().split()[0]
            before=head(regular)
            imported=json.loads(restore(live/"repos").stdout)
            assert imported["status"]=="imported" and imported["source_sha"]==expected and imported["wiki_access_level"]=="private"
            assert head(transport)==expected and head(regular)==before
            page_ids={}
            verify(base)
            assert json.loads(restore(live/"repos").stdout)["status"]=="matched"
            changed=root/"different.ndjson"
            changed.write_text(json.dumps(json.loads(feature.read_text())|{"wiki_access_level":0})+"\n")
            assert restore(live/"repos",changed,False).returncode
            assert smoke.api(base,prefix+"/wikis/Home",owner,"PUT",{"content":"local edit"})[0]==200
            local=head(transport)
            again=json.loads(restore(live/"repos").stdout)
            assert again["status"]=="locally_changed" and again["target_sha"]==local and head(transport)==local
        cli("backup","--repos",live/"repos","--destination",root/"snapshot")
        cli("verify-backup","--source",root/"snapshot","--git-fsck")
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        cli("restore","--repos",restored/"repos","--source",root/"snapshot")
        assert json.loads(restore(restored/"repos").stdout)["status"]=="locally_changed"
        with smoke.application(restored,env) as base:
            verify(base)
            assert json.loads(smoke.api(base,prefix+"/wikis/Home",owner)[1])["content"]=="local edit"
            refs=smoke.git(env,"ls-remote",base+"/owner/manual.wiki.git","HEAD",credentials=owner).stdout
            assert refs.decode().split()[0]==local
    print("PASS: real CE wiki export, three historical Git SHAs, page ID across rewritten rename, original content and project wiki visibility, safe retries and clean restore")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive",type=Path)
    parser.add_argument("versions",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-portable-wiki-") as tmp:
        rehearse(Path(tmp),args.archive,args.versions)
