"""Verify real CE export membership IDs, expiry, effective Git access and audit after restoration."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit

import gitlab
import smoke
from export_inventory import extract_relations


def run(root,fixture):
    meta=json.loads((fixture/"fixture.json").read_text())
    project=meta["source_project"]
    manifest=fixture/"identities.ndjson"
    source=extract_relations(root,fixture/"source.tar.gz")
    prepared=root/"prepared"
    prepared.mkdir()
    member_file=prepared/"project_members.ndjson"
    env=os.environ.copy()
    def cli(*args,check=True):return smoke.run(smoke.BINARY,*args,env=env,check=check)
    def prepare(out,ids):
        return cli("prepare-export-relation","--identities",ids,"--source-project",str(project),"--source",source/"project_members.ndjson","--output",out,check=False)
    assert prepare(member_file,manifest).returncode==0
    records=[json.loads(line) for line in member_file.read_text().splitlines()]
    assert sorted(r["access_level"] for r in records)==[20,30,50]
    assert all(r.get("source_id")==project and r["id"]>0 for r in records)
    raw=[json.loads(line) for line in manifest.read_text().splitlines()]
    assert len([m for m in raw if m["kind"]=="project_members"])==3
    test_file=root/"invalid.ndjson"
    def changed(change):
        test_file.write_text("".join(json.dumps(change(r) if r.get("user")==meta["developer"] and r["kind"]=="project_members" else r)+"\n" for r in raw))
    changed(lambda r:r|{"level":20})
    rejected=root/"refused.ndjson"
    assert prepare(rejected,test_file).returncode and not rejected.exists()
    changed(lambda r:r|{"restricted":True})
    restricted=root/"restricted.ndjson"
    assert prepare(restricted,test_file).returncode==0
    assert any(json.loads(l).get("forge_import_restricted") for l in restricted.read_text().splitlines())
    scoped=["--name","imported","--source-project",str(project)]
    common=["--owner","owner",*scoped]
    accounts={meta["developer"]:"developer",meta["reporter"]:"reporter",meta["author"]:"owner"}
    def users_file(filename, users):
        path=root/filename
        path.write_text("".join(f"{i}\t{n}\n" for i,n in users.items()))
        return path
    mapping=users_file("users.tsv", accounts)
    missing=users_file("missing-owner.tsv", {i:n for i,n in accounts.items() if n!="owner"})
    wrong_owner=users_file("wrong-owner.tsv", accounts|{meta["author"]:"another-owner"})
    snapshot=root/"snapshot"
    def load(path):
        return cli("import-project-members",*common,"--source",path,"--users",mapping)
    def audit(users=None, *, namespace="owner", database=None):
        args=["--users", users] if users else []
        data=smoke.run(smoke.BINARY,"audit-project-export","--owner",namespace,*scoped,"--source",prepared,*args,
                       env=env|{"DATABASE_URL":database} if database else env).stdout
        return json.loads(data)["relations"]["project_members"]
    def owner_checks(before):
        assert audit(mapping)==before|{"imported_present":3,"reasons":{}}
        assert audit(missing)==before|{"reasons":{"project_owner_unmapped":1}}
        assert audit(wrong_owner)==before|{"reasons":{"project_owner_target_differs":1}}
        assert audit()==before

    def unsupported_owners(before):
        owner_row=next(r for r in records if r["access_level"]==50)
        members=[r for r in records if r["access_level"]!=50]
        original=member_file.read_bytes()
        try:
            for owners in ([owner_row|{"forge_import_restricted":True}],
                           [owner_row|{"expires_at":meta["expires_at"]}],
                           [owner_row,owner_row|{"id":max(r["id"] for r in records)+1}]):
                member_file.write_text("".join(json.dumps(r)+"\n" for r in members+owners))
                assert audit(mapping)==before|{"records":2+len(owners),
                    "reasons":{"project_owner_requires_separate_verification":len(owners)}}
        finally:
            member_file.write_bytes(original)

    def legacy_read_only_check(before):
        database=env["DATABASE_URL"]
        tables="projects, members, gitlab_member_imports, gitlab_project_policy_imports"
        def manage(sql):
            smoke.run("psql",database,"-X","-v","ON_ERROR_STOP=1","-c",sql,env=env)
        manage(f"CREATE ROLE audit_reader LOGIN; GRANT SELECT ON {tables} TO audit_reader")
        try:
            parts=urlsplit(database)
            audit_database=parts._replace(netloc=f"audit_reader@{parts.hostname}").geturl()
            assert audit(database=audit_database)==before
        finally:
            manage(f"REVOKE SELECT ON {tables} FROM audit_reader; DROP ROLE audit_reader")

    def check(tree,tokens,restored=False):
        with smoke.application(tree,env) as base:
            owner=gitlab.Gitlab(base,private_token=tokens["owner"])
            p=owner.projects.get("owner/imported")
            members={m.username:m for m in p.members.list(get_all=True)}
            for name,level in (("developer",30),("reporter",20)):
                assert members[name].access_level==level and members[name].expires_at==meta["expires_at"]
            clone=tree/"clone"
            def vcs(actor,*args,check=True):
                return smoke.git(env,*args,credentials=smoke.auth(actor,tokens[actor]),cwd=clone,check=check)
            smoke.git(env,"clone",p.http_url_to_repo,clone,credentials=smoke.auth("reporter",tokens["reporter"]))
            assert vcs("reporter","push","origin","HEAD:refs/heads/reporter-work",check=False).returncode
            assert not vcs("developer","push","origin","HEAD:refs/heads/dev-work").returncode
            assert smoke.git(env,"ls-remote",p.http_url_to_repo,check=False).returncode
            before=audit()
            assert before["records"]==3 and before["imported_present"]==2
            assert before["reasons"]=={"project_owner_requires_separate_verification":1},before
            owner_checks(before)
            if restored:
                raw_copy=member_file.read_bytes()
                earlier=[r|{"expires_at":"2000-01-01"} if r["user_id"]==meta["developer"] else r for r in records]
                member_file.write_text("".join(json.dumps(r)+"\n" for r in earlier))
                try:
                    assert audit()["reasons"]["expired_source_still_grants_access"]==1
                finally:
                    member_file.write_bytes(raw_copy)
                p.members.update(members["developer"].id,{"access_level":20,"expires_at":meta["expires_at"]})
                p.members.delete(members["reporter"].id)
                load(member_file)
                assert audit()["reasons"]=={"project_owner_requires_separate_verification":1,"target_access_differs":1,"imported_target_deleted":1}
                assert audit(mapping)["reasons"]=={"target_access_differs":1,"imported_target_deleted":1}
                assert vcs("developer","push","origin","HEAD:refs/heads/after-change",check=False).returncode
            else:
                legacy_read_only_check(before)
                unsupported_owners(before)
                group=owner.groups.create({"name":"Audit group","path":"audit-group","visibility":"private"})
                owner.projects.create({"name":"imported","namespace_id":group.id,"initialize_with_readme":True})
                assert audit(mapping,namespace="audit-group")["reasons"]=={
                    "no_import_receipt":2,"project_owner_requires_separate_verification":1}
            return before
    live=root/"live"; live.mkdir()
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        tokens={n:cli("create-user",n).stdout.decode().strip() for n in (*accounts.values(),"another-owner")}
        cli("import-repository",*common,"--source",root/"source.bundle","--repos",live/"repos","--protected-branches",source/"protected_branches.ndjson")
        load(restricted)
        assert audit()["imported_present"]==1
        load(member_file);load(member_file)
        before=check(live,tokens)
        cli("backup","--repos",live/"repos","--destination",snapshot)
    recovered=root/"recovered";recovered.mkdir()
    with smoke.cluster(recovered,env) as db:
        env["DATABASE_URL"]=db
        cli("restore","--source",snapshot,"--repos",recovered/"repos")
        assert check(recovered,tokens,True)==before
    print("PASS: 2 expiring memberships, opt-in personal owner audit, unsafe or ambiguous owner entries left for review, restored access, and preserved local changes")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="portable-members-") as tmp:
        run(Path(tmp),args.fixture)
