"""Backfill anchored notes into a project migrated before DiffNote support."""
import argparse
import json
import os
from pathlib import Path
import tarfile
import tempfile
import gitlab
import smoke

def exercise(root,env,archive,previous):
    current=smoke.BINARY
    with tarfile.open(archive) as tar:
        for name in ["project.bundle","tree/project/merge_requests.ndjson"]:
            with tar.extractfile("./"+name) as data:(root/Path(name).name).write_bytes(data.read())
    path=root/"merge_requests.ndjson"
    row=json.loads(path.read_text())
    regular,diff=row["notes"]
    assert diff["type"]=="DiffNote"
    reply = regular | {"id":980,"type":"DiscussionNote","discussion_id":diff["discussion_id"],"note":"Reply from export","created_at":diff["created_at"],"updated_at":diff["updated_at"]}
    group = regular | {"id":981,"type":"DiscussionNote","discussion_id":"e"*40,"note":"Standalone thread"}
    notes = [regular,diff,reply,group]
    path.write_text(json.dumps(row|{"notes":notes}))
    ids=root/"users.tsv";ids.write_text("1\talice\n")
    args=["import-merge-requests","--owner","alice","--name","history","--source-project","62",
          "--source",path,"--users",ids,"--repos",root/"repos"]
    def load(check=True):return smoke.run(smoke.BINARY,*args,env=env,check=check)
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        smoke.BINARY=str(previous)
        token=smoke.run(previous,"create-user","alice",env=env).stdout.decode().strip()
        smoke.run(previous,"import-repository","--owner","alice","--name","history","--source",root/"project.bundle","--repos",root/"repos",env=env)
        with smoke.application(root,env) as base:
            assert b"1 merge requests imported" in load().stdout
            mr=gitlab.Gitlab(base,private_token=token).projects.get("alice/history").mergerequests.get(1)
            legacy = mr.notes.list()
            assert {n.body for n in legacy} == {regular["note"],reply["note"],group["note"]}
            next(n for n in legacy if n.body == regular["note"]).delete()
            edit=next(n for n in legacy if n.body==reply["note"])
            edit.body="Reply edited before upgrade";edit.save()
            mr.merge(sha=row["source_branch_sha"])
        smoke.BINARY=current
        with smoke.application(root,env) as base:
            gl=gitlab.Gitlab(base,private_token=token);pr=gl.projects.get("alice/history");mr=pr.mergerequests.get(1)
            assert mr.state=="merged" and len(mr.notes.list())==2
            assert b"0 merge requests imported, 1 previously imported, 1 comments imported" in load().stdout
            discussion=mr.discussions.get(diff["discussion_id"])
            assert {n.body for n in discussion.notes.list()}=={diff["note"],"Reply edited before upgrade"}
            single=mr.discussions.get(group["discussion_id"])
            assert not single.individual_note and single.attributes["notes"][0]["body"]==group["note"]
            single.resolved=True;single.save()
            assert b"0 comments imported" in load().stdout and single.notes.list()[0].resolved
            single.notes.list()[0].delete()
            line=next(n for n in mr.notes.list() if n.body==diff["note"])
            assert line.body==diff["note"] and line.position==diff["position"]
            assert b"0 comments imported" in load().stdout
            line.body="edited locally";line.save()
            assert line.position==diff["position"] and mr.notes.get(line.id).body=="edited locally"
            changed=dict(diff,position=diff["position"]|{"new_line":4})
            path.write_text(json.dumps(row|{"notes":[regular,changed,reply,group]}))
            assert b"changed since import" in load(False).stderr
            line.delete()
            path.write_text(json.dumps(row|{"notes":notes+[diff|{"id":991,"internal":True}]}))
            assert b"0 comments imported" in load().stdout and len(mr.notes.list())==1
            resolved=diff|{"id":992,"discussion_id":"2"*40,"resolved_at":diff["updated_at"],"resolved_by_id":1}
            path.write_text(json.dumps(row|{"notes":notes+[resolved]}))
            assert b"1 comments imported" in load().stdout
            saved=next(n for n in mr.notes.list() if n.resolved)
            assert saved.resolved and saved.resolved_by["username"]=="alice"
            for wrong in [reply|{"discussion_id":"c"*40},reply|{"type":"Note"}]:
                path.write_text(json.dumps(row|{"notes":[regular,diff,wrong,group]}))
                assert b"since import" in load(False).stderr
            smoke.git(env,"clone",pr.http_url_to_repo,root/"clone",credentials=smoke.auth("alice",token))
            smoke.git(env,"fsck","--full",cwd=root/"clone")
    print("PASS: migration 24 backfill after merge and source removal, retained deletion of ordinary note, typed positions, local edits, diff-note tombstone, privacy and resolution attribution")

if __name__=="__main__":
    p=argparse.ArgumentParser();p.add_argument("--upstream-archive",type=Path,required=True);p.add_argument("--previous-bin",type=Path,required=True)
    a=p.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-note-backfill-") as d:exercise(Path(d),os.environ.copy(),a.upstream_archive,a.previous_bin)
