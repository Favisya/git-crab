"""Reconcile project export relations against actual import receipts and surviving targets."""
import argparse
import json
import os
from pathlib import Path
import tarfile
import tempfile

import smoke


def extract_relations(root, archive):
    relations=root/"relations"
    relations.mkdir()
    with tarfile.open(archive) as tar:
        for entry in tar:
            parts=Path(entry.name).parts
            if parts==("project.bundle",):
                dst=root/"source.bundle"
            elif len(parts)==3 and parts[:2]==("tree","project") and parts[2].endswith(".ndjson") and not parts[2].startswith("."):
                dst=relations/parts[2]
            else: continue
            assert entry.isfile() and entry.size<=32*1024*1024
            with tar.extractfile(entry) as data:
                dst.write_bytes(data.read())
    return relations


def run(root, archive, source_project, legacy, output):
    relations = extract_relations(root, archive)
    env=os.environ.copy()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        def cli(*args,check=True):
            return smoke.run(smoke.BINARY,*args,env=env,check=check)
        token=cli("create-user","owner").stdout.decode().strip()
        common=["--owner","owner","--name","imported","--source-project",str(source_project)]
        cli("import-repository",*common,"--source",root/"source.bundle","--repos",root/"repos","--protected-branches",relations/"protected_branches.ndjson")
        def audit():
            report=json.loads(cli("audit-project-export",*common,"--source",relations).stdout)
            for item in report["relations"].values():
                assert item["records"]==item["imported_present"]+sum(item["reasons"].values())
            return report
        before=audit()
        for name in ("issues","merge_requests","labels","milestones"):
            counter=before["relations"][name]
            reason="no_import_receipt" if legacy else "missing_source_key"
            assert counter["records"]>0 and counter["records"]==counter["reasons"][reason],(name,counter)
        if legacy:
            users=root/"users.tsv"
            users.write_text("1\towner\n")
            for kind in ("labels","milestones","issues","merge_requests"):
                extra=["--users",users] if kind in ("issues","merge_requests") else []
                if kind=="merge_requests":extra+=["--repos",root/"repos"]
                cli("import-"+kind.replace("_","-"),*common,"--source",relations/(kind+".ndjson"),*extra)
            after=audit()
            for kind in ("labels","issues","milestones","merge_requests"):
                assert after["relations"][kind]["imported_present"]==before["relations"][kind]["records"]
            # A new unrelated local issue does not increase receipt coverage, and a deleted target is reported explicitly.
            with smoke.application(root,env) as base:
                auth=smoke.auth("owner",token)
                status,data=smoke.api(base,"/api/v4/projects/owner%2Fimported",auth)
                assert status==200
                scope="/api/v4/projects/"+str(json.loads(data)["id"])
                assert smoke.api(base,scope+"/issues",auth,"POST",{"title":"Created locally"})[0]==201
                code,raw=smoke.api(base,scope+"/labels",auth)
                assert code==200
                assert smoke.api(base,scope+"/labels/"+str(json.loads(raw)[0]["id"]),auth,"DELETE")[0]==204
            end=audit()
            assert end["relations"]["issues"]==after["relations"]["issues"]
            assert end["relations"]["labels"]["reasons"]=={"imported_target_deleted":1}
        else:
            after=before
            assert before["relations"]["issues"]["records"]==2
            assert before["relations"]["user_contributions"]["null_placeholders"]==1
        if output: output.write_text(json.dumps(after,indent=2)+"\n")


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--archive",type=Path,required=True)
    p.add_argument("--source-project",type=int,required=True)
    p.add_argument("--portable",action="store_true",help="Use the fresh two-issue CE export without database IDs.")
    p.add_argument("--output",type=Path)
    args=p.parse_args()
    with tempfile.TemporaryDirectory(prefix="project-inventory-") as tmp:
        run(Path(tmp),args.archive,args.source_project,not args.portable,args.output)
    print("PASS: export row accounting and target receipts", "(portable ID gaps)" if args.portable else "(post-import, unrelated local data and deletion)")
