"""Compare real commit comments, positions, ACLs and the original CE response schema."""
import argparse
import json
import os
import subprocess
from pathlib import Path
import tempfile
from uuid import uuid4

import requests

from run import HERE, PIN, git, server, smoke


def exercise(base, token, visitor_token, upstream):
    url = base + "/api/v4/projects"
    owner = {"PRIVATE-TOKEN": token}
    visitor = {"PRIVATE-TOKEN": visitor_token}
    project = requests.post(url, headers=owner, json={"name":"qa-commit-comments-" + uuid4().hex[:10],
                            "visibility":"public", "initialize_with_readme":True}, timeout=30)
    project.raise_for_status()
    scope = url + "/" + str(project.json()["id"])
    cases, captured = [], []

    def check(name, response, expected):
        assert response.status_code == expected, (name, response.status_code, response.text[:150])
        cases.append(name)
        return response

    try:
        file_url = scope + "/repository/files/example.txt"
        for method, text in [("POST", "first\nsecond\nlast\n"), ("PUT", "first\nnew line\nlast\n")]:
            requests.request(method,file_url,headers=owner,json={
                "branch":"main","commit_message":"Comment fixture","content":text,
            },timeout=30).raise_for_status()
        sha = requests.get(scope + "/repository/commits/main",headers=owner,timeout=10).json()["id"]
        endpoint = scope + "/repository/commits/" + sha + "/comments"
        check("anonymous public write",requests.post(endpoint,json={"note":"anonymous"},timeout=10),401)
        for name, actor, fields, point, ref in [
            ("general", owner, {}, (None,None,None), sha),
            ("visitor", visitor, {}, (None,None,None), sha),
            ("new", owner, {"path":"example.txt","line":2,"line_type":"new"}, ("example.txt",2,"new"), sha),
            ("old", owner, {"path":"example.txt","line":2,"line_type":"old"}, ("example.txt",2,"old"), sha),
            ("context", owner, {"path":"example.txt","line":1,"line_type":"new"}, (None,None,None), sha),
            ("absent path", owner, {"path":"absent","line":2,"line_type":"new"}, (None,None,None), sha),
            ("zero line", owner, {"path":"example.txt","line":0,"line_type":"old"}, (None,None,None), sha),
            ("branch", owner, {"path":"example.txt","line":2,"line_type":"new"}, ("example.txt",2,"new"), "main"),
            ("short SHA", owner, {"path":"example.txt","line":2,"line_type":"old"}, ("example.txt",2,"old"), sha[:8]),
        ]:
            # Exercise Rack-compatible URL-encoded form input and JSON.
            payload = {"note":name, **fields}
            encoded = {"data":payload} if ref == "main" else {"json":payload}
            response = check(name, requests.post(endpoint.replace(sha,ref),headers=actor,timeout=10,**encoded), 201)
            note = response.json()
            assert (note["path"],note["line"],note["line_type"]) == point and note["note"] == name
            captured.append(note)
        for name, fields in [
            ("missing note",{}), ("blank note",{"note":" \n"}),
            ("missing line",{"note":"bad","path":"example.txt","line_type":"new"}),
            ("missing line_type",{"note":"bad","path":"example.txt","line":1}),
            ("invalid line_type",{"note":"bad","path":"example.txt","line":1,"line_type":"context"}),
        ]:
            check(name,requests.post(endpoint,headers=owner,json=fields,timeout=10),400)
        check("missing commit",requests.get(endpoint.replace(sha,"f"*40),timeout=10),404)
        response = check("public notes",requests.get(endpoint,timeout=10),200)
        assert response.json() == captured
        for number in [1,2,3]:
            response = check("page " + str(number),requests.get(endpoint,params={"page":number,"per_page":4},timeout=10),200)
            assert response.json() == captured[4 * (number-1):4*number]
        schema_root = upstream / "spec/fixtures/api/schemas"
        assert not git(upstream,"status","--porcelain","--untracked-files=no","--","spec/fixtures/api/schemas")
        entries = [{"schema":"public_api/v4/commit_note.json","http":200,"body":item} for item in captured]
        validation = subprocess.run([os.environ.get("RUBY","ruby"), HERE/"schemas.rb", schema_root],
                                    input=json.dumps(entries), text=True, capture_output=True, check=True)
        schema_results = json.loads(validation.stdout)
        assert all(not row["errors"] for row in schema_results), schema_results
        # A private project with the same actor owning it must mask all comment data.
        requests.put(scope,headers=owner,json={"visibility":"private"},timeout=30).raise_for_status()
        for name, actor in [("guest",{}),("outsider",visitor)]:
            check("private " + name + " read",requests.get(endpoint,headers=actor,timeout=10),404)
            check("private " + name + " write",requests.post(endpoint,headers=actor,json={"note":"hidden"},timeout=10),404)
        check("private owner",requests.get(endpoint,headers=owner,timeout=10),200)
        return {"cases":cases,"rows_validated_against_original_commit_note_schema":len(schema_results),"upstream":PIN}
    finally:
        response = requests.delete(scope,headers=owner,timeout=30)
        assert response.status_code in (200,202,204), response.status_code


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream",type=Path)
    parser.add_argument("--base")
    parser.add_argument("--output",type=Path)
    args = parser.parse_args()
    assert git(args.upstream,"rev-parse","HEAD") == PIN
    with tempfile.TemporaryDirectory(prefix="forge-commit-comments-") as tmp:
        env = os.environ.copy()
        with server(Path(tmp),env,args.base) as (base,user,token):
            visitor = (env["QA_VISITOR_TOKEN"] if args.base else
                       smoke.run(smoke.BINARY,"create-user","visitor",env=env).stdout.decode().strip())
            result = exercise(base,token,visitor,args.upstream)
    print(json.dumps(result,ensure_ascii=False))
    if args.output:
        args.output.write_text(json.dumps(result,indent=2,ensure_ascii=False)+"\n")
