"""Check a private project's lifecycle across browser, SSH, forks and an offline restore."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import sync_playwright
import smoke
from work_item_session import password, sign_in


def exercise(root):
    live, restored = root / "live", root / "restored"
    live.mkdir()
    restored.mkdir()
    env = os.environ.copy()
    with smoke.cluster(live, env) as dsn:
        env["DATABASE_URL"] = dsn
        tokens = {u: smoke.run(smoke.BINARY, "create-user", u, env=env).stdout.decode().strip()
                  for u in ("owner", "developer", "outside")}
        auth = {u: smoke.auth(u, t) for u, t in tokens.items()}
        with smoke.application(live, env) as base:
            def api(path, method="GET", data=None, status=200, user="owner"):
                code, raw = smoke.api(base, "/api/v4"+path, auth[user], method, data)
                assert code == status, (path, method, code, status)
                return json.loads(raw) if raw else None
            project = api("/projects", "POST", {"name":"lifecycle", "initialize_with_readme":True}, 201)
            scope = "/projects/"+str(project["id"])
            reader = api("/user", user="developer")
            api(scope+"/members", "POST", {"user_id":reader["id"], "access_level":30}, 201)
            fork = api(scope+"/fork", "POST", {"path":"writable"}, 201, "developer")
            source = "/projects/"+str(fork["id"])
            api(source+"/repository/commits", "POST", {"branch":"main", "commit_message":"change",
                "actions":[{"action":"create", "file_path":"new.txt", "content":"proposal"}]}, 201, "developer")
            key, _ = smoke.register_key(live, env, base, "owner", auth["owner"])
            host = smoke.run("ssh-keygen", "-y", "-f", live/"repos/.forge-ssh-host-key", env=env).stdout
            (live/"known-hosts").write_bytes(b"forge-test "+host)
            ssh = smoke.ssh_context(live, env, key)
            checkout = root/"checkout"
            smoke.git(ssh, "clone", project["ssh_url_to_repo"], checkout)
            api(scope+"/archive", "POST", status=403, user="developer")
            with sync_playwright() as pl:
                chromium = pl.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page = chromium.new_page()
                sign_in(page, base, "owner", password(env, "owner"))
                page.goto(project["web_url"]+"/edit")
                page.get_by_role("button", name="Архивировать проект").click()
                page.get_by_text("Проект в архиве. Доступно только чтение.", exact=True).wait_for()
                page.get_by_role("button", name="Вернуть из архива").wait_for()
                assert smoke.git(ssh,"push","origin","HEAD:refs/heads/blocked",cwd=checkout,check=False).returncode
                assert smoke.git(ssh,"ls-remote","origin","refs/heads/main",cwd=checkout).stdout
                api(source+"/merge_requests","POST",{"target_project_id":project["id"], "title":"Frozen",
                    "source_branch":"main", "target_branch":"main"}, 403, "developer")
                api(scope+"/issues", "POST", {"title":"hidden"}, 404, "outside")
                page.get_by_role("button", name="Вернуть из архива").click()
                page.get_by_role("button", name="Архивировать проект").wait_for()
                smoke.git(ssh,"push","origin","HEAD:refs/heads/writable",cwd=checkout)
                with ThreadPoolExecutor(6) as pool:
                    results=list(pool.map(lambda _:smoke.api(base,"/api/v4"+scope,auth["owner"],"DELETE")[0],range(6)))
                assert results.count(202)==1 and results.count(400)==5,results
                chromium.close()
            assert api(scope)["marked_for_deletion_on"]
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.run(smoke.BINARY,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:
            assert api(scope)["marked_for_deletion_on"]
            api(scope+"/issues","POST",{"title":"blocked after restore"},403)
            reopened=api(scope+"/restore","POST",status=201)
            assert reopened["id"]==project["id"] and reopened["path"]=="lifecycle"
            refs=smoke.git(env,"ls-remote",reopened["http_url_to_repo"],"refs/heads/writable",credentials=auth["owner"]).stdout
            assert refs
            api(scope+"/issues","POST",{"title":"write restored"},201)
    print("PASS: owner archive controls in Chromium, role enforcement, private SSH read-only, frozen fork target, six concurrent deletion requests and recovery from an offline backup")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-lifecycle-") as tmp:
        exercise(Path(tmp))
