"""Import a scoped GitLab project-label export, preserve user changes, exercise interrupted transactions."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import tempfile

import gitlab
import smoke


def exercise(root, env, fixture):
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        token=smoke.run(smoke.BINARY,"create-user","alice",env=env).stdout.decode().strip()
        auth=smoke.auth("alice",token)
        with smoke.application(root,env) as base:
            client=gitlab.Gitlab(base,private_token=token)
            project=client.projects.create({"name":"Labels","initialize_with_readme":True})
            source=root/"labels.ndjson"
            def row(id,title,project_id=8,**kwargs):
                return {"project_id":project_id,"type":"ProjectLabel","id":id,"title":title,"color":"#246abc",
                        "description":"Imported from project","priorities":[]} | kwargs
            def file(rows):
                source.write_text("".join(json.dumps(r)+"\n" for r in rows))
            def cmd(name="labels"):
                return [smoke.BINARY,"import-labels","--owner","alice","--name",name,
                        "--source-project","8","--source",source]
            if fixture:
                assert fixture.is_file()
                source.write_bytes(fixture.read_bytes())
                output=smoke.run(*cmd(),env=env).stdout
                assert b"1 labels imported, 0 previously imported, 1 outside" in output
                assert project.labels.get("test2").color=="#428bca"
                print("PASS: real labels.ndjson from pinned GitLab CE sample_data, with project label imported and group label excluded")
            rows=[row(201,"archive",archived=True),row(203,"primary",priorities=[{"project_id":8,"priority":2},{"project_id":88,"priority":7}]),
                  row(204,"foreign",project_id=9),row(205,"group",project_id=None,type="GroupLabel",group_id=15)]
            file(rows)
            with ThreadPoolExecutor(2) as pool:
                reports=list(pool.map(lambda _:smoke.run(*cmd(),env=env).stdout,range(2)))
            assert any(b"2 labels imported" in report for report in reports)
            assert any(b"0 labels imported, 2 previously imported" in report for report in reports)
            saved=project.labels.get("primary")
            assert saved.priority==2 and saved.description=="Imported from project"
            saved.new_name="local-rename";saved.save()
            project.labels.get("archive").delete()
            assert b"0 labels imported" in smoke.run(*cmd(),env=env).stdout
            names={r.name for r in project.labels.list(get_all=True)}
            assert "local-rename" in names and not names & {"primary","archive","group","foreign"}
            file([row(200,"must-roll-back"),row(203,"conflicting-new-name")])
            bad=smoke.run(*cmd(),env=env,check=False)
            assert bad.returncode and b"changed since import" in bad.stderr
            assert "must-roll-back" not in {v.name for v in project.labels.list()}
            file([row(3001,"collision"),row(3002,"local-rename")])
            assert b"already exists" in smoke.run(*cmd(),env=env,check=False).stderr
            assert "collision" not in {v.name for v in project.labels.list()}
            file([row(1,"duplicate"),row(2,"duplicate")])
            assert b"duplicate project label" in smoke.run(*cmd(),env=env,check=False).stderr
            # Wait after an INSERT in the still-open transaction, then kill the importer.
            sql="""CREATE FUNCTION test_pause() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN IF NEW.name='pause' THEN PERFORM pg_advisory_xact_lock(89702365); END IF; RETURN NEW; END; $$;
            CREATE TRIGGER pause_import AFTER INSERT ON project_labels FOR EACH ROW EXECUTE FUNCTION test_pause();"""
            smoke.run("psql",db,"-c",sql,env=env)
            lock=subprocess.Popen(["psql","-XAtq",db],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            try:
                lock.stdin.write("SELECT pg_advisory_lock(89702365);\n\\echo READY\n");lock.stdin.flush()
                while lock.stdout.readline().strip()!="READY":
                    assert lock.poll() is None
                file([row(2001,"before-pause"),row(2002,"pause")])
                child=subprocess.Popen(cmd(),env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                try:
                    import time
                    for _ in range(150):
                        waiting=smoke.run("psql","-XAtq",db,"-c","SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND objid=89702365 AND NOT granted",env=env).stdout.strip()
                        if waiting==b"1": break
                        time.sleep(.02)
                    assert waiting==b"1"
                    child.kill();child.wait(timeout=4)
                    assert "before-pause" not in {v.name for v in project.labels.list()}
                finally:
                    if child.poll() is None: child.kill();child.wait()
            finally:
                lock.stdin.close();lock.wait(timeout=6)
                lock.stdout.close(); lock.stderr.close()
            assert b"2 labels imported" in smoke.run(*cmd(),env=env).stdout
            assert {"before-pause","pause"}<={v.name for v in project.labels.list()}
            assert smoke.api(base,"/api/v4/projects/alice%2Flabels/labels?search=local-rename",auth)[0]==200
    print("PASS: scoped CE label import, retry after SIGKILL, concurrent retries, preserved local changes, priority, duplicate and conflicting records roll back atomically")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--upstream-fixture",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-label-export-") as tmp:
        exercise(Path(tmp),os.environ.copy(),args.upstream_fixture)
