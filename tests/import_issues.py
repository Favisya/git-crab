"""Migrate issues and visible discussions by source identity into a real project."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import gitlab
import smoke


def write_rows(path, rows):
    path.write_text("".join(json.dumps(row)+"\n" for row in rows))


def exercise(root, env, upstream):
    normal=root/"source";normal.mkdir()
    restored=root/"restored";restored.mkdir()
    identities=root/"users.tsv"
    identities.write_text("1\talice\n20\tbob\n")
    path=root/"issues.ndjson"
    with smoke.cluster(normal,env) as db:
        env=env|{"DATABASE_URL":db}
        tokens={name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip()
                for name in ["alice","bob","other"]}
        cred=smoke.auth("alice",tokens["alice"])
        def command(kind, project, file, source_id=8):
            args=[smoke.BINARY,"import-"+kind,"--owner","alice","--name",project,"--source-project",str(source_id),"--source",file]
            if kind=="issues": args += ["--users",identities]
            return args
        def load(kind, project, file, source_id=8, check=True):
            return smoke.run(*command(kind,project,file,source_id),env=env,check=check)
        def sql(query):
            return smoke.run("psql","-XAtq",db,"-c",query,env=env).stdout.decode().strip()
        with smoke.application(normal,env) as base:
            gl=gitlab.Gitlab(base,private_token=tokens["alice"])
            if upstream:
                group=upstream/"group/tree/project"
                real=gl.projects.create({"name":"real"})
                for kind in ["labels","milestones","issues"]:
                    result=load(kind,"real",group/(kind+".ndjson"))
                assert b"3 issues imported" in result.stdout,result.stdout
                assert real.issues.get(1).milestone["iid"]==1
                assert real.issues.get(2).state=="closed" and real.issues.get(2).closed_at is None
                assert real.issues.get(3).milestone is None
                # The sample includes an EE multi-assignee issue. Check complete-file rollback,
                # then migrate the unmodified single-assignee issue lines from the same export.
                sample=upstream/"sample_data/tree/project/issues.ndjson"
                records=list(map(json.loads,sample.read_text().splitlines()))
                ids={r["author_id"] for r in records}
                ids |= {n["author_id"] for r in records for n in r.get("notes",[]) if not n.get("system")}
                ids |= {a["user_id"] for r in records for a in r.get("issue_assignees",[])}
                samplemap={}
                for uid in sorted(ids):
                    name="source-"+str(uid)
                    smoke.run(smoke.BINARY,"create-user",name,env=env)
                    samplemap[uid]=name
                identities.write_text("".join(f"{i}\t{n}\n" for i,n in samplemap.items()))
                project=gl.projects.create({"name":"sample"})
                assert b"multiple assignees" in load("issues","sample",sample,5,False).stderr
                assert project.issues.list()==[]
                selected=[r for r in records if not r.get("issue_assignees") and not r.get("assignee_id")]
                write_rows(path,selected)
                out=load("issues","sample",path,5)
                imported=project.issues.list(get_all=True)
                assert len(imported)==len(selected)>0,out.stdout
                source_by_iid={r["iid"]:r for r in selected}
                total=0
                for copied in imported:
                    original=source_by_iid[copied.iid]
                    assert copied.author["username"]==samplemap[original["author_id"]]
                    assert copied.state==original["state"] and copied.due_date==original.get("due_date")
                    expected=[(n["note"],samplemap[n["author_id"]]) for n in original["notes"]
                              if not n.get("system") and n.get("type") in (None,"Note","DiscussionNote")]
                    actual=[(n.body,n.author["username"]) for n in copied.notes.list(get_all=True)]
                    assert sorted(expected)==sorted(actual)
                    total+=len(actual)
                assert total>0
                print(f"PASS: complete three-issue GitLab CE group fixture, {len(imported)} unmodified sample issues and {total} original user comments")
                identities.write_text("1\talice\n20\tbob\n")
            project=gl.projects.create({"name":"history","initialize_with_readme":True})
            assert smoke.api(base,"/api/projects/alice/history/members/bob",cred,"PUT",{"role":"reader"})[0]==204
            label_file=root/"labels.ndjson";milestone_file=root/"milestones.ndjson"
            time0="2020-01-02T03:04:05Z"
            write_rows(label_file,[dict(id=17,project_id=8,title="source-label",type="ProjectLabel",color="#ffccaa")])
            write_rows(milestone_file,[dict(id=55,iid=3,project_id=8,title="Release",state="active",created_at=time0,updated_at=time0)])
            def row(id,iid,**kw):
                return dict(id=id,iid=iid,project_id=8,author_id=1,title=f"issue-{iid}",description="text",confidential=False,
                            state="opened",created_at=time0,updated_at=time0)|kw
            note=dict(id=71,project_id=8,noteable_type="Issue",noteable_id=70,note="<ordinary text>",note_html="<em>cache</em>",
                      system=False,author_id=20,created_at=time0,updated_at=time0)
            ticket=row(70,18,assignee_id=20,due_date="2027-01-15",milestone={"id":55,"project_id":8},
                       label_links=[{"target_type":"Issue","target_id":70,"label":{"id":17,"project_id":8}}],
                       notes=[note,note|{"id":72,"note":"Internal fixture","internal":True},note|{"id":73,"system":True},
                              note|{"id":74,"note":"Legacy internal fixture","confidential":True},
                              note|{"id":75,"noteable_id":888},note|{"id":76,"project_id":9}])
            closed=row(77,21,state="closed",closed_at=time0,closed_by_id=20)
            restricted={"iid":40,"project_id":8,"confidential":True}
            records=[ticket,closed,restricted,{"project_id":10},{"iid":39,"project_id":8,"confidential":False,"discussion_locked":True}]
            write_rows(path,records)
            assert b"import the project milestones first" in load("issues","history",path,check=False).stderr
            load("milestones","history",milestone_file)
            assert b"import the project labels first" in load("issues","history",path,check=False).stderr
            load("labels","history",label_file)
            assert project.issues.list()==[]
            identities.write_text("1\talice\n")
            assert b"source user 20" in load("issues","history",path,check=False).stderr
            identities.write_text("1\talice\n20\tother\n")
            assert b"not a target project member" in load("issues","history",path,check=False).stderr
            assert project.issues.list()==[]
            identities.write_text("1\talice\n20\tbob\n")
            previous=ticket|{"notes":[n for n in ticket["notes"] if not n.get("internal") and not n.get("confidential")]}
            write_rows(path,[previous,*records[1:]])
            with ThreadPoolExecutor(2) as pool:
                logs=list(pool.map(lambda _:load("issues","history",path).stdout,range(2)))
            assert any(b"2 issues imported, 0 previously imported, 1 notes imported" in log for log in logs),logs
            assert any(b"0 issues imported, 2 previously imported" in log for log in logs)
            assert any(b"1 foreign issues, 2 restricted or unsupported issues, 3 notes" in log for log in logs)
            write_rows(path,records)
            assert b"0 issues imported, 2 previously imported, 2 notes imported" in load("issues","history",path).stdout
            assert b"0 issues imported, 2 previously imported, 0 notes imported" in load("issues","history",path).stdout
            one=project.issues.get(18);two=project.issues.get(21)
            assert (one.title,one.due_date,one.milestone["iid"],one.labels,one.assignee["username"])==(
                "issue-18","2027-01-15",3,["source-label"],"bob")
            assert two.attributes["closed_by"]["username"]=="bob" and two.closed_at.startswith("2020-01-02")
            expected_internal={"Internal fixture","Legacy internal fixture"}
            notes=one.notes.list(get_all=True)
            assert {n.body for n in notes if n.internal}==expected_internal
            comment=next(n for n in notes if not n.internal)
            assert comment.body==note["note"] and comment.author["username"]=="bob"
            assert comment.created_at.startswith("2020-01-02T03:04:05")
            assert project.issues.create({"title":"after private gap"}).iid==41
            assert smoke.api(base,f"/api/v4/projects/{project.id}/issues/18",smoke.auth("other",tokens["other"]))[0]==404
            one.title="local change";one.save()
            comment.delete()
            assert b"0 issues imported" in load("issues","history",path).stdout
            assert project.issues.get(18).title=="local change"
            assert {n.body for n in project.issues.get(18).notes.list(get_all=True)}==expected_internal
            write_rows(path,[ticket|{"confidential":True}])
            assert b"review its visibility" in load("issues","history",path,check=False).stderr
            write_rows(path,[row(10,75),ticket|{"notes":[note|{"note":"edited upstream"}]}])
            assert b"changed since import" in load("issues","history",path,check=False).stderr
            assert {r.iid for r in project.issues.list()}=={18,21,41}
            write_rows(path,[row(1,18)])
            assert b"already exists" in load("issues","history",path,check=False).stderr
            assert project.issues.create({"title":"no counter leak"}).iid==42
            crashnote=note|{"id":81,"noteable_id":80}
            write_rows(path,[row(79,43),row(80,44,notes=[crashnote])])
            sql("""CREATE FUNCTION pause_issue_import() RETURNS trigger LANGUAGE plpgsql AS $$
                BEGIN IF NEW.body='<ordinary text>' THEN PERFORM pg_advisory_xact_lock(8216951); END IF; RETURN NEW; END; $$;
                CREATE TRIGGER pause_issue_import AFTER INSERT ON issue_notes FOR EACH ROW EXECUTE FUNCTION pause_issue_import();""")
            with subprocess.Popen(["psql","-XAtq",db],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as lock:
                lock.stdin.write("SELECT pg_advisory_lock(8216951);\n\\echo READY\n");lock.stdin.flush()
                while lock.stdout.readline().strip()!="READY": assert lock.poll() is None
                child=subprocess.Popen(command("issues","history",path),env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                try:
                    for _ in range(180):
                        if sql("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND objid=8216951 AND NOT granted")=="1": break
                        time.sleep(.025)
                    else: raise AssertionError("import did not reach the note transaction")
                    child.kill();child.wait(timeout=5)
                    assert {r.iid for r in project.issues.list()}=={18,21,41,42}
                finally:
                    if child.poll() is None: child.kill();child.wait()
                    lock.stdin.close()
            assert b"2 issues imported" in load("issues","history",path).stdout
            assert project.issues.get(44).notes.list()[0].body==note["note"]
            smoke.git(env,"clone",project.http_url_to_repo,str(root/"clone"),credentials=cred)
            tip=smoke.git(env,"rev-parse","HEAD",cwd=root/"clone").stdout.strip()
            smoke.git(env,"fsck","--full",cwd=root/"clone")
        smoke.run(smoke.BINARY,"backup","--repos",normal/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as db2:
        env=env|{"DATABASE_URL":db2}
        smoke.run(smoke.BINARY,"restore","--source",root/"backup","--repos",restored/"repos",env=env)
        with smoke.application(restored,env) as base:
            project=gitlab.Gitlab(base,private_token=tokens["alice"]).projects.get("alice/history")
            assert project.issues.get(18).title=="local change"
            assert {n.body for n in project.issues.get(18).notes.list(get_all=True)}==expected_internal
            assert project.issues.get(44).notes.list()[0].author["username"]=="bob"
            assert project.issues.get(18).milestone["iid"]==3 and project.issues.get(18).labels==["source-label"]
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=cred).stdout.split()[0]==tip
            assert b"0 issues imported, 2 previously imported" in load("issues","history",path).stdout
    print("PASS: user mapping, project-only relations, preserved numbering and closure history, privacy, local edits/deletions, rollback, simultaneous retry, SIGKILL, ordinary Git and offline restore")


if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--upstream-dir",type=Path)
    args=p.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-import-issues-") as tmp:
        exercise(Path(tmp),os.environ.copy(),args.upstream_dir)
