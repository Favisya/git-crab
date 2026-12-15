"""Preserve CE milestone IIDs, dates, transaction boundaries and local changes."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root, env, fixture):
    with smoke.cluster(root, env) as db:
        env = env | {"DATABASE_URL": db}
        token = smoke.run(smoke.BINARY, "create-user", "alice", env=env).stdout.decode().strip()
        with smoke.application(root, env) as base:
            project = gitlab.Gitlab(base, private_token=token).projects.create(
                {"name": "milestones", "initialize_with_readme": True})
            file = root / "milestones.ndjson"
            cmd = [smoke.BINARY, "import-milestones", "--owner", "alice", "--name", "milestones",
                   "--source-project", "5", "--source", file]
            def run(check=True):
                return smoke.run(*cmd, env=env, check=check)
            def write(*rows):
                file.write_text("".join(json.dumps(row)+"\n" for row in rows))
            if fixture:
                file.write_bytes(fixture.read_bytes())
                assert b"2 milestones imported, 0 previously imported, 1 outside" in run().stdout
                rows = [r for r in map(json.loads, file.read_text().splitlines()) if r["project_id"]==5]
                actual = {m.iid:m for m in project.milestones.list()}
                assert [(actual[r["iid"]].title,actual[r["iid"]].due_date) for r in rows] == [
                    (r["title"], r["due_date"]) for r in rows]
            row = dict(id=810,iid=30,project_id=5,title="release",description="archived milestone",
                       due_date="2020-04-19",start_date="2020-02-01",state="closed",
                       created_at="2019-01-01T01:02:03Z",updated_at="2020-02-29T10:00:12Z")
            write(row, row|{"id":811,"iid":31,"title":"remove"},
                  {"project_id":99,"title":None},{"group_id":5,"title":None})
            with ThreadPoolExecutor(2) as pool:
                replies = list(pool.map(lambda _:run().stdout, range(2)))
            assert any(b"2 milestones imported" in r for r in replies)
            assert any(b"0 milestones imported, 2 previously imported" in r for r in replies)
            by_iid = {m.iid:m for m in project.milestones.list()}
            old = by_iid[30]
            assert (old.title,old.start_date,old.due_date,old.state)==("release","2020-02-01","2020-04-19","closed")
            assert old.created_at.startswith("2019-01-01T01:02:03")
            old.title="edited";old.save()
            by_iid[31].delete()
            assert b"0 milestones imported" in run().stdout
            assert [m.title for m in project.milestones.list() if m.iid>=30]==["edited"]
            write(row|{"id":809,"iid":32,"title":"rollback"},row|{"title":"changed upstream"})
            assert b"changed since import" in run(False).stderr
            assert "rollback" not in {m.title for m in project.milestones.list()}
            write(row|{"id":900,"iid":30,"title":"collision"})
            assert b"already exists" in run(False).stderr
            assert project.milestones.create({"title":"next"}).iid==32
            smoke.git(env, "clone", project.http_url_to_repo, str(root/"clone"), credentials=smoke.auth("alice",token))
            smoke.git(env, "fsck", "--full", cwd=root/"clone")
    print("PASS: scoped CE milestones, retained IIDs, calendar dates, timestamps, state, counters, simultaneous retry, tombstones, conflicts and Git clone")


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--upstream-fixture",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-milestone-export-") as tmp:
        exercise(Path(tmp),os.environ.copy(),args.upstream_fixture)
