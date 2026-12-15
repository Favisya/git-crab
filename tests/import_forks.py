"""Import and replay a private GitLab fork network from API-shaped rows."""
import json
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root):
    env=os.environ.copy()
    live,restored=root/"live",root/"restored"
    live.mkdir()
    restored.mkdir()
    source,mapping=root/"projects.ndjson",root/"mapping.tsv"
    records=[{"id":30,"forked_from_project":{"id":20}},{"id":10},{"id":20,"forked_from_project":{"id":10}}]
    def write(rows):
        source.write_text("".join(json.dumps(row)+"\n" for row in rows))
    def load(*extra,actor="lead",ok=True):
        return smoke.run(smoke.BINARY,"import-forks","--source",source,"--projects",mapping,"--actor",actor,*extra,env=env,check=ok)
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("lead","reader")}
        auth=smoke.auth("lead",tokens["lead"])
        with smoke.application(live,env) as base:
            lead,reader=(gitlab.Gitlab(base,private_token=tokens[u]) for u in ("lead","reader"))
            reader.auth()
            group=lead.groups.create({"name":"new-space","path":"new-space"})
            group.members.create({"user_id":reader.user.id,"access_level":20})
            top,mid,leaf=[lead.projects.create({"name":n,"namespace_id":group.id,"initialize_with_readme":True}) for n in ("renamed","child","tip")]
            mapping.write_text("10\tnew-space/renamed\n20\tnew-space/child\n30\tnew-space/tip\n")
            def parent(p):
                return (lead.projects.get(p.id).attributes.get("forked_from_project") or {}).get("id")
            def refs():
                return [smoke.git(env,"ls-remote",p.http_url_to_repo,credentials=auth).stdout for p in (top,mid,leaf)]
            before=refs()
            write(records)
            assert b"2 new links" in load("--dry-run").stdout and parent(mid) is None and parent(leaf) is None
            group.project_creation_level="noone"
            group.save()
            assert load(ok=False).returncode and parent(leaf) is None
            group.project_creation_level="developer"
            group.save()
            assert load(actor="reader",ok=False).returncode
            write(records+[{"id":40,"forked_from_project":{"id":50}}])
            with ThreadPoolExecutor(max_workers=2) as pool:
                results=list(pool.map(lambda _:load().stdout,range(2)))
            assert any(b"2 new links" in r for r in results) and any(b"2 existing links" in r for r in results)
            assert all(b"1 unmapped edges" in r for r in results)
            assert (parent(mid),parent(leaf))==(top.id,mid.id) and refs()==before
            write([{"id":20}])
            assert b"without a visible parent" in load().stdout and parent(mid)==top.id
            write([{"id":10,"forked_from_project":{"id":30}}])
            assert load(ok=False).returncode and parent(top) is None
            write([{"id":30,"forked_from_project":{"id":10}}])
            assert load(ok=False).returncode and parent(leaf)==mid.id
            # A new edge in the same batch rolls back when a later row conflicts.
            extra=lead.projects.create({"name":"extra","namespace_id":group.id})
            with mapping.open("a") as out:out.write("1\tnew-space/extra\n")
            write([{"id":1,"forked_from_project":{"id":10}},{"id":30,"forked_from_project":{"id":10}}])
            assert load(ok=False).returncode and parent(extra) is None
            moved=lead.groups.create({"name":"elsewhere","path":"elsewhere"})
            mid.transfer(moved.id)
            write(records)
            assert load(ok=False).returncode
            mapping.write_text(mapping.read_text().replace("new-space/child","elsewhere/child"))
            assert b"2 existing links" in load().stdout
            leaf.delete_fork_relation()
            assert b"1 later local changes preserved" in load().stdout and parent(leaf) is None
            assert refs()==before
            # Duplicate local destinations and source rows are rejected.
            original=mapping.read_text()
            mapping.write_text(original+"91\telsewhere/child\n")
            assert load(ok=False).returncode
            mapping.write_text(original)
            write(records+[records[0]])
            assert load(ok=False).returncode
            write(records)
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--source",root/"backup","--repos",restored/"repos",env=env)
        assert b"1 later local changes preserved" in load().stdout
        with smoke.application(restored,env) as base:
            lead=gitlab.Gitlab(base,private_token=tokens["lead"])
            assert lead.projects.get(mid.id).forked_from_project["id"]==top.id
            assert not lead.projects.get(leaf.id).attributes.get("forked_from_project")
    print("PASS: fork edge import, dry run, ACL, concurrent repeat, cycles and atomic rollback, partial source visibility, transfer, local unlink, unchanged Git refs and restored receipts")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-fork-import-") as tmp:
        exercise(Path(tmp))
