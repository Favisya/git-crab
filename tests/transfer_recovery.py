"""Interrupt PostgreSQL route updates in a real transfer and repeat after server restart."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import os
from pathlib import Path
import subprocess
import tempfile
import time
import urllib.error

import gitlab
import smoke


def exercise(root,env):
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        def sql(query):
            return smoke.run("psql","-XAtq",db,"-v","ON_ERROR_STOP=1","-c",query,env=env).stdout.strip()
        users={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","reader")}
        creds={u:smoke.auth(u,t) for u,t in users.items()}
        with smoke.application(root,env,with_process=True) as (base,service):
            owner=gitlab.Gitlab(base,private_token=users["owner"])
            group=owner.groups.create({"name":"Destination","path":"dest"})
            group.members.create({"username":"reader","access_level":20})
            project=owner.projects.create({"name":"code","initialize_with_readme":True})
            head=smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=creds["owner"]).stdout
            sql("""CREATE FUNCTION hold_project_move() RETURNS trigger LANGUAGE plpgsql AS $$
                    BEGIN IF NEW.full_path='dest/code' THEN PERFORM pg_advisory_xact_lock(25486152);
                    END IF; RETURN NEW; END $$;
                    CREATE TRIGGER zz_hold_move AFTER UPDATE ON namespace_routes FOR EACH ROW EXECUTE FUNCTION hold_project_move()""")
            with subprocess.Popen(["psql","-XAtq",db],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as gate:
                gate.stdin.write("SELECT pg_advisory_lock(25486152);\n\\echo READY\n");gate.stdin.flush()
                while gate.stdout.readline().strip()!="READY":assert gate.poll() is None
                with ThreadPoolExecutor(1) as pool:
                    request=pool.submit(smoke.api,base,f"/api/v4/projects/{project.id}/transfer",creds["owner"],"PUT",{"namespace":group.id})
                    try:
                        for _ in range(180):
                            if sql("SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND objid=25486152 AND NOT granted")==b"1":break
                            time.sleep(.025)
                        else:raise AssertionError("transfer did not reach route update")
                        assert owner.projects.get(project.id).path_with_namespace=="owner/code"
                        assert smoke.api(base,f"/api/v4/projects/{project.id}",creds["reader"])[0]==404
                        assert smoke.git(env,"ls-remote",project.http_url_to_repo,"HEAD",credentials=creds["owner"]).stdout==head
                        service.kill();service.wait(timeout=5)
                    finally:
                        gate.stdin.close()
                    try:request.result()
                    except (http.client.RemoteDisconnected,ConnectionError,urllib.error.URLError):pass
                    else:raise AssertionError("terminated server unexpectedly returned an HTTP response")
        sql("DROP TRIGGER zz_hold_move ON namespace_routes; DROP FUNCTION hold_project_move()")
        assert sql("SELECT count(*) FROM project_redirects")==b"0"
        with smoke.application(root,env) as base:
            owner=gitlab.Gitlab(base,private_token=users["owner"])
            old=owner.projects.get(project.id)
            assert old.path_with_namespace=="owner/code"
            assert smoke.git(env,"ls-remote",base+"/dest/code.git",credentials=creds["owner"],check=False).returncode
            old.transfer("dest")
            assert owner.projects.get("owner/code").path_with_namespace=="dest/code"
            assert smoke.git(env,"ls-remote",base+"/dest/code.git","HEAD",credentials=creds["reader"]).stdout==head
            assert sql("SELECT count(*) FROM project_redirects WHERE full_path='owner/code'")==b"1"
    print("PASS: server killed mid-transfer, readers observe only the committed URL and ACL; restart and SDK retry preserve project ID and Git history")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-transfer-restart-") as directory:
        exercise(Path(directory),os.environ.copy())
