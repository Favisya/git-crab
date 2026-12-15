#!/usr/bin/env python3
"""Interrupt a real merge after Git commits and before PostgreSQL can close issues."""
import concurrent.futures
import contextlib
import http.client
import json
import os
from pathlib import Path
import subprocess
import tempfile

import smoke
import v4


@contextlib.contextmanager
def server(root, env):
    log = root / "closure-server.log"
    with smoke.process([smoke.BINARY, "serve", "--listen", "127.0.0.1:0", "--repos", root/"repos"], env, log) as proc:
        smoke.wait_for(lambda: "Listening on " in log.read_text(), proc, log)
        yield proc, "http://" + log.read_text().split("Listening on ")[1].splitlines()[0]


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn, "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null",
                     "GIT_AUTHOR_NAME": "Review", "GIT_AUTHOR_EMAIL": "review@example.invalid",
                     "GIT_COMMITTER_NAME": "Review", "GIT_COMMITTER_EMAIL": "review@example.invalid"}
        owner = smoke.auth("alice", smoke.run(smoke.BINARY, "create-user", "alice", env=env).stdout.decode().strip())
        issues = "/api/v4/projects/alice%2Fdemo/issues"
        mrs = "/api/v4/projects/alice%2Fdemo/merge_requests"

        def sql(statement):
            return smoke.run("psql", "-XAtq", "-v", "ON_ERROR_STOP=1", dsn, "-c", statement, env=env).stdout.decode().strip()

        def req(base, path, method="GET", obj=None, want=200):
            status, data = smoke.api(base, path, owner, method, obj)
            assert status == want, (path, status, data[:200])
            return json.loads(data) if data else None

        with server(root, env) as (proc, base):
            req(base, "/api/projects", "POST", {"name": "demo"}, 201)
            bare, = (root / "repos").glob("*.git")
            for n in range(1, 7):
                assert req(base, issues, "POST", {"title": "Issue " + str(n)}, 201)["iid"] == n
            copy = root / "copy"
            remote = base + "/alice/demo.git"
            smoke.git(env, "init", "-b", "main", str(copy))
            smoke.git(env, "commit", "--allow-empty", "-m", "Base", cwd=copy)
            smoke.git(env, "push", remote, "main", "HEAD:refs/heads/staging", cwd=copy, credentials=owner)
            smoke.git(env, "commit", "--allow-empty", "-m", "Changes", "-m", "Implements issue #5", cwd=copy)
            head = smoke.git(env, "rev-parse", "HEAD", cwd=copy).stdout.decode().strip()
            smoke.git(env, "push", remote, "HEAD:refs/heads/feature", cwd=copy, credentials=owner)
            data = {"title":"Resolves #6", "source_branch":"feature", "target_branch":"staging",
                    "description":"Fixes issues #1, #2 and #3. See #4 and other/project#4."}
            side = req(base, mrs, "POST", data, 201)
            assert req(base, mrs+"/"+str(side["iid"])+"/closes_issues") == []
            req(base, mrs+"/"+str(side["iid"])+"/merge", "PUT", {"sha":head})
            assert req(base, issues+"/1")["state"] == "opened"
            main = req(base, mrs, "POST", data | {"target_branch":"main"}, 201)
            path = mrs + "/" + str(main["iid"])
            assert [i["iid"] for i in req(base, path+"/closes_issues")] == [1,2,3,5,6]
            status, headers, body = v4.request(base+path+"/closes_issues?per_page=2&page=2", owner)
            assert status == 200 and headers["X-Total"] == "5" and [i["iid"] for i in json.loads(body)] == [3,5]
            req(base, path+"/merge", "PUT", {"sha":"0"*40}, 409)
            assert sql("SELECT count(*) FROM merge_issue_jobs") == "0"

            review_uuid = sql("SELECT id FROM reviews WHERE api_id=" + str(main["id"]))
            # A SHARE table lock allows the snapshot of open issues and blocks
            # the subsequent UPDATE. Wait for the real Git receipt before killing.
            locker = subprocess.Popen(["psql", "-XAtq", "-v", "ON_ERROR_STOP=1", dsn], env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                locker.stdin.write("BEGIN; LOCK TABLE issues IN SHARE MODE; SELECT 'ready';\n")
                locker.stdin.flush()
                assert locker.stdout.readline().strip() == "ready"
                with concurrent.futures.ThreadPoolExecutor(1) as pool:
                    request = pool.submit(smoke.api, base, path+"/merge", owner, "PUT", {"sha":head})
                    smoke.wait_for(lambda: bool(smoke.git(env, "--git-dir", str(bare), "for-each-ref",
                                   "--format=%(refname)", f"refs/forge/merged/{review_uuid}/issues-*").stdout), proc, root/"closure-server.log")
                    assert sql("SELECT count(*) FROM merge_issue_jobs") == "1"
                    assert req(base, issues+"/1")["state"] == "opened"
                    proc.kill()
                    proc.wait(timeout=8)
                    try:
                        request.result(timeout=5)
                        raise AssertionError("merge request should have lost its HTTP connection")
                    except (http.client.RemoteDisconnected, ConnectionResetError):
                        pass
            finally:
                locker.stdin.close()
                locker.wait(timeout=8)
        # An operator resolved and reopened issue 2 before reconciliation.
        # Exercise the catalog transition guard directly while the HTTP process is down.
        sql("UPDATE issues SET closed_at=now(),closed_by='alice' WHERE iid=2")
        sql("UPDATE issues SET closed_at=NULL,closed_by=NULL WHERE iid=2")
        assert sql("SELECT state_version FROM issues WHERE iid=2") == "2"
        with server(root, env) as (proc, base):
            smoke.wait_for(lambda: req(base, issues+"/1")["state"] == "closed", proc, root/"closure-server.log")
            assert req(base, issues+"/1")["closed_by"]["username"] == "alice"
            assert [req(base, issues+"/"+str(i))["state"] for i in (2,3,4)] == ["opened","closed","opened"]
            assert sql("SELECT count(*) FROM merge_issue_jobs") == "0"
            assert [i["iid"] for i in req(base, path+"/closes_issues")] == [1,2,3,5,6]
            assert all(req(base, issues+"/"+str(n))["state"] == "closed" for n in (5,6))
            closing_review, = req(base, issues+"/5/related_merge_requests")
            assert closing_review["iid"] == main["iid"] and closing_review["state"] == "merged"

            req(base, issues+"/1", "PUT", {"state_event":"reopen"})
            req(base, path+"/merge", "PUT", {"sha":head})
            assert req(base, issues+"/1")["state"] == "opened"
            assert v4.request(base + path, owner)[0] == 200
            merge_events = req(base, mrs.rsplit("/",1)[0]+"/events?action=merged&target_type=merge_request")
            event = [e for e in merge_events if e["target_iid"]==main["iid"]]
            assert len(event)==1 and event[0]["author_username"]=="alice" and event[0]["action_name"]=="accepted"
            assert event[0]["target_title"]==main["title"] and "push_data" not in event[0]
            print("PASS: crash after Git commit, startup closes matched issues once, manual reopen and secondary branch preserved")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-closure-") as tmp:
        exercise(Path(tmp), os.environ.copy())
