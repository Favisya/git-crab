"""Interrupt a multi-release import after all Git pins are published and start serve during the import."""
import json
import os
from pathlib import Path
import tempfile
import time
import gitlab
import smoke


def exercise(root):
    env=os.environ.copy()
    with smoke.cluster(root,env) as dsn:
        env["DATABASE_URL"]=dsn
        def sql(stmt):return smoke.run("psql",dsn,"-XAtq","-v","ON_ERROR_STOP=1","-c",stmt,env=env).stdout.decode().strip()
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        with smoke.application(root,env) as base:
            p=gitlab.Gitlab(base,private_token=token).projects.create({"name":"export","initialize_with_readme":True})
            sha=p.branches.get("main").commit["id"]
            p.releases.create({"tag_name":"existing","ref":"main"})
        file=root/"source";users=root/"users";users.write_text("24\towner\n")
        row={"project_id":31,"author_id":24,"sha":sha,"created_at":"2021-01-01T00:00:00Z","updated_at":"2021-01-01T00:00:00Z"}
        file.write_text("".join(json.dumps(row|{"tag":tag})+"\n" for tag in ["first","next"]))
        cli=[smoke.BINARY,"import-releases","--owner","owner","--name","export","--source-project","31","--source",file,"--users",users,"--repos",root/"repos"]
        def pins():
            repo=next((root/"repos").glob("*.git"))
            return smoke.git(env,"--git-dir",repo,"for-each-ref","--format=%(refname)","refs/forge/releases/").stdout.splitlines()
        original=pins()
        sql("""CREATE FUNCTION delay_import() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(90); RETURN NEW; END; $$;
        CREATE CONSTRAINT TRIGGER import_gate AFTER INSERT ON gitlab_release_imports DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION delay_import();""")
        log=root/"import.log"
        with smoke.process(cli,env,log) as importer:
            for _ in range(160):
                waiting=sql("SELECT pid FROM pg_stat_activity WHERE query='COMMIT' AND wait_event='PgSleep'")
                if waiting and len(pins())==3:break
                if importer.poll() is not None:raise AssertionError(log.read_text())
                time.sleep(.03)
            else:raise AssertionError("did not reach the committed Git transaction")
            app_log=root/"concurrent-server.log"
            serve=[smoke.BINARY,"serve","--listen","127.0.0.1:0","--repos",root/"repos"]
            with smoke.process(serve,env,app_log) as server:
                # When the old DB transaction is still active, the importer owns the shared staging lock.
                time.sleep(.25)
                assert server.poll() is None and "Listening on" not in app_log.read_text()
                assert sql("SELECT count(*) FROM release_pin_journal")=="2" and pins()!=original
                importer.kill();importer.wait(5)
                assert sql(f"SELECT pg_terminate_backend({int(waiting)},5000)")=="t"
                sql("DROP TRIGGER import_gate ON gitlab_release_imports; DROP FUNCTION delay_import()")
                smoke.wait_for(lambda:"Listening on" in app_log.read_text(),server,app_log)
                assert sql("SELECT count(*) FROM release_pin_journal")=="0" and pins()==original
                assert sql("SELECT count(*) FROM gitlab_release_imports")=="0"
        assert b"2 releases imported" in smoke.run(*cli,env=env).stdout
        with smoke.application(root,env) as base:
            p=gitlab.Gitlab(base,private_token=token).projects.get("owner/export")
            assert {r.tag_name for r in p.releases.list(get_all=True)}=={"existing","first","next"}
            assert len(pins())==3
    print("PASS: GitLab release batch interruption after Git publication, two orphan pins retired on concurrent server start, local release preserved, and complete offline retry")

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-release-import-crash-") as d:exercise(Path(d))
