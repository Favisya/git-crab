"""Kill the HTTP process after Git publication, while PostgreSQL is committing the release."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import os
from pathlib import Path
import tempfile
import time
import urllib.error
import gitlab
import smoke


def exercise(root):
    env=os.environ.copy()
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        def sql(statement):
            return smoke.run("psql",db,"-XAtq","-v","ON_ERROR_STOP=1","-c",statement,env=env).stdout.decode().strip()
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(root,env,with_process=True) as (base,proc):
            p=gitlab.Gitlab(base,private_token=token).projects.create({"name":"release","initialize_with_readme":True})
            keeper=p.releases.create({"tag_name":"published","ref":"main"})
            sha=keeper.commit["id"]
            bare=next((root/"repos").glob("*.git"))
            def pins():
                return smoke.git(env,"--git-dir",bare,"for-each-ref","--format=%(refname)","refs/forge/releases/").stdout.splitlines()
            original=pins()
            assert len(original)==1
            sql("""CREATE FUNCTION pause_release() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN PERFORM pg_sleep(90); RETURN NEW; END; $$;
            CREATE CONSTRAINT TRIGGER release_gate AFTER INSERT ON project_releases DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW EXECUTE FUNCTION pause_release();""")
            with ThreadPoolExecutor(1) as pool:
                call=pool.submit(smoke.api,base,f"/api/v4/projects/{p.id}/releases",auth,"POST",
                                 {"tag_name":"interrupted","ref":"main","tag_message":"First creation"})
                for _ in range(170):
                    waiting=sql("SELECT pid FROM pg_stat_activity WHERE query='COMMIT' AND wait_event='PgSleep'")
                    if waiting and len(pins())==2:break
                    if call.done(): raise AssertionError(call.result())
                    time.sleep(.035)
                else:raise AssertionError("release did not reach its commit boundary")
                proc.kill()
                proc.wait(5)
                # Stop the pending database transaction as in a simultaneous DB interruption.
                assert sql("SELECT pg_terminate_backend("+str(int(waiting))+",5000)")=="t"
                try: call.result(timeout=5)
                except (http.client.RemoteDisconnected,ConnectionResetError,urllib.error.URLError): pass
                else:raise AssertionError("interrupted HTTP request unexpectedly returned")
            sql("DROP TRIGGER release_gate ON project_releases; DROP FUNCTION pause_release()")
            assert sql("SELECT count(*) FROM release_pin_journal")=="1"
            assert len(pins())==2
        with smoke.application(root,env) as base:
            p=gitlab.Gitlab(base,private_token=token).projects.get("owner/release")
            assert [r.tag_name for r in p.releases.list(get_all=True)]==["published"]
            assert pins()==original and p.tags.get("interrupted").commit["id"]==sha
            assert sql("SELECT count(*) FROM release_pin_journal")=="0"
            assert p.releases.create({"tag_name":"interrupted"}).commit["id"]==sha
            p.releases.delete("published")
        with smoke.application(root,env) as base:
            p=gitlab.Gitlab(base,private_token=token).projects.get("owner/release")
            assert len(pins())==1 and p.releases.get("interrupted").commit["id"]==sha
            assert p.tags.get("published").name=="published"
    print("PASS: process and PostgreSQL interruption after Git publication, persisted release journal, exact orphan cleanup, visible tags survive, safe retry and second restart")

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-release-recovery-") as d:
        exercise(Path(d))
