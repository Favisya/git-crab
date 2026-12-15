"""Upgrade a v39 live service and restore its backup with the current binary."""
import argparse,os,tempfile
from pathlib import Path
import gitlab
import smoke

args=argparse.ArgumentParser()
args.add_argument("--old",required=True)
old=args.parse_args().old
new=smoke.BINARY
env=os.environ.copy()
with tempfile.TemporaryDirectory(prefix="forge-upgrade-membership-expiration-") as name:
    root=Path(name)
    live,restored=root/"live",root/"restore"
    live.mkdir();restored.mkdir()
    def verify(base,db):
        owner=gitlab.Gitlab(base,private_token=tokens["owner"])
        pro,grp=owner.projects.get(pid),owner.groups.get(gid)
        days=smoke.run("psql","-XAtq",db,"-c","SELECT (statement_timestamp() AT TIME ZONE 'UTC')::date+2",env=env).stdout.decode().strip()
        assert pro.members.get(uid).expires_at is None and grp.members.get(uid).expires_at is None
        assert pro.members_all.get(uid).access_level==30
        legacy_receipt=smoke.run("psql","-XAtq",db,"-c","SELECT expires_at IS NULL FROM gitlab_member_imports WHERE source_member=182",env=env)
        assert legacy_receipt.stdout.strip()==b"t"
        pro.members.update(uid,{"access_level":30,"expires_at":days})
        assert pro.members_all.get(uid).expires_at==days
        assert smoke.git(env,"ls-remote",pro.http_url_to_repo,"main",credentials=smoke.auth("member",tokens["member"])).stdout.split()[0]==tip
        assert int(smoke.run("psql","-XAtq",db,"-c","SELECT max(version) FROM _sqlx_migrations",env=env).stdout)>=42
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        smoke.BINARY=old
        tokens={u:smoke.run(old,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","member")}
        with smoke.application(live,env) as base:
            owner,member=(gitlab.Gitlab(base,private_token=tokens[u]) for u in ("owner","member"))
            member.auth();uid=member.user.id
            group=owner.groups.create({"name":"team","path":"team"});gid=group.id
            pro=owner.projects.create({"name":"source","namespace_id":gid,"initialize_with_readme":True});pid=pro.id
            group.members.create({"user_id":uid,"access_level":20});pro.members.create({"user_id":uid,"access_level":30})
            smoke.run("psql","-XAtq","-v","ON_ERROR_STOP=1",db,"-c",
                      f"INSERT INTO gitlab_member_imports(project_id,source_container,source_member,source_user,username,access_level) SELECT id,4,182,230,'member',30 FROM projects WHERE api_id={pid}",env=env)
            tip=smoke.git(env,"ls-remote",pro.http_url_to_repo,"main",credentials=smoke.auth("member",tokens["member"])).stdout.split()[0]
            assert int(smoke.run("psql","-XAtq",db,"-c","SELECT max(version) FROM _sqlx_migrations",env=env).stdout)==39
        smoke.run(old,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
        smoke.BINARY=new
        with smoke.application(live,env) as base:verify(base,db)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(new,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:verify(base,db)
print("PASS: live upgrade from v39 and v39 backup restore; old direct and inherited roles are indefinite, new expiration round-trips, original token still clones the same ref")
