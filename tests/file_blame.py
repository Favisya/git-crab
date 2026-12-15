"""Git blame provenance and raw LFS responses through GitLab clients and the browser."""
import hashlib
import os
from pathlib import Path
import tempfile
from urllib.parse import quote
import gitlab
from playwright.sync_api import expect, sync_playwright
import requests
import smoke
import work_item_session


def exercise(root):
    env=os.environ|{"GIT_AUTHOR_NAME":"First","GIT_AUTHOR_EMAIL":"first@example.invalid","GIT_COMMITTER_NAME":"Committer",
                    "GIT_COMMITTER_EMAIL":"committer@example.invalid","GIT_CONFIG_GLOBAL":"/dev/null"}
    with smoke.cluster(root,env) as db:
        env["DATABASE_URL"]=db
        tokens={name:smoke.run(smoke.BINARY,"create-user",name,env=env).stdout.decode().strip() for name in ["owner","reader","outside"]}
        password=work_item_session.password(env,"reader")
        auth=smoke.auth("owner",tokens["owner"])
        with smoke.application(root,env) as base:
            gl=gitlab.Gitlab(base,private_token=tokens["owner"]);r=gitlab.Gitlab(base,private_token=tokens["reader"])
            p=gl.projects.create({"name":"blame","initialize_with_readme":True})
            r.auth();p.members.create({"user_id":r.user.id,"access_level":20})
            clone=root/"clone";smoke.git(env,"clone",p.http_url_to_repo,clone,credentials=auth)
            def git(*args):return smoke.git(env,*args,cwd=clone,credentials=auth).stdout.decode().strip()
            text=["first","","third","fourth",*["line "+str(n) for n in range(5,112)]]
            (clone/"old").write_bytes(("\n".join(text)).encode())
            (clone/"empty").write_bytes(b"")
            (clone/"many").write_bytes(b"line\n"*50001)
            (clone/"crlf").write_bytes(b"first\r\nlast")
            git("add",".");git("commit","-m","Seed lines")
            first=git("rev-parse","HEAD");git("tag","before")
            path="путь/имя [*].txt";(clone/"путь").mkdir()
            git("mv","old",path)
            text[1]="second"
            (clone/path).write_bytes(("\n".join(text)).encode())
            git("commit","-a","--author","Second <second@example.invalid>","-m","Change a line after rename")
            second=git("rev-parse","HEAD");git("push","--atomic","origin","main","refs/tags/before")
            project=r.projects.get(p.id)
            def api(file,method="GET",actor="reader",**params):
                return requests.request(method,base+f"/api/v4/projects/{p.id}/repository/files/"+quote(file,safe="")+"/blame",
                                        params={"ref":second}|params,headers={"PRIVATE-TOKEN":tokens[actor]},timeout=10)
            groups=project.files.blame(path,"main",get_all=True)
            assert [g["commit"]["id"] for g in groups]==[first,second,first]
            assert [s for g in groups for s in g["lines"]]==text
            assert groups[1]["commit"]["author_name"]=="Second" and groups[1]["commit"]["committer_name"]=="Committer"
            assert groups[1]["commit"]["parent_ids"]==[first]
            assert project.files.blame("old","before",get_all=True)[0]["lines"][1]==""
            query = """
            query($project: ID!, $file: String!) {
              project(fullPath: $project) { repository { blobs(ref: "main", paths: [$file]) { nodes {
                blamePath
                blame(fromLine: 1, toLine: 3) { firstLine groups {
                  lineno span commit { sha authorName }
                  commitData { previousBlamePath }
                } }
              } } } }
            }
            """
            variables = {"project": p.path_with_namespace, "file": path}
            gql = requests.post(base + "/api/graphql", json={"query":query,"variables":variables},
                                headers={"PRIVATE-TOKEN":tokens["reader"]}, timeout=10).json()
            blob = gql["data"]["project"]["repository"]["blobs"]["nodes"][0]
            assert "errors" not in gql and blob["blame"]["firstLine"] == "1"
            rows = blob["blame"]["groups"]
            assert [(row["lineno"],row["span"],row["commit"]["sha"]) for row in rows] == [(1,1,first),(2,1,second),(3,1,first)]
            assert rows[1]["commitData"]["previousBlamePath"].endswith(f"/blob/{first}/old?blame=1")
            native = requests.get(base + blob["blamePath"], headers={"PRIVATE-TOKEN":tokens["reader"]},
                                  allow_redirects=False, timeout=10)
            assert native.status_code == 307 and "/-/blob/main/" in native.headers["Location"] and "blame=1" in native.headers["Location"]
            forbidden = requests.get(base + blob["blamePath"], headers={"PRIVATE-TOKEN":tokens["outside"]}, timeout=10)
            assert forbidden.status_code == 404
            assert api("crlf").json()[0]["lines"]==["first\r","last"]
            response=api(path,**{"range[start]":2,"range[end]":3})
            assert [g["lines"] for g in response.json()]==[["second"],["third"]]
            headers={k.lower():v for k,v in response.headers.items() if k.lower().startswith("x-gitlab-")}
            assert headers["x-gitlab-last-commit-id"]==second and headers["x-gitlab-blob-id"]==git("rev-parse",second+":"+path)
            assert headers["x-gitlab-content-sha256"]==hashlib.sha256((clone/path).read_bytes()).hexdigest()
            head=api(path,"HEAD")
            assert head.ok and not head.content and all(head.headers.get(k)==v for k,v in headers.items())
            assert api(path,**{"range[start]":9}).status_code==400 and api(path,**{"range[start]":4,"range[end]":2}).status_code==400
            assert api(path,**{"range[start]":999,"range[end]":1000}).json()==[]
            assert api("empty").json()==[] and api("many").status_code==413
            assert api("many",**{"range[start]":49999,"range[end]":90000}).json()[0]["lines"]==["line"]*3
            assert api("old").status_code==404 and api(path,actor="outside").status_code==404
            assert api("путь").status_code==404
            with sync_playwright() as pw:
                browser=pw.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page=browser.new_page(locale="ru-RU")
                work_item_session.sign_in(page,base,"reader",password)
                page.goto(p.web_url+"?view=file&path="+quote(path,safe=""))
                page.get_by_role("button",name="Авторы строк").click()
                page.locator("#blame-groups li",has_text="Second").wait_for()
                page.get_by_role("button",name="Следующие строки").click()
                page.locator("#blame-groups pre",has_text="line 111").wait_for()
                page.get_by_role("button",name="Показать файл").click()
                assert page.locator("#source").is_visible()
                commit = project.commits.get(second)
                assert commit.stats == {"additions": 1, "deletions": 1, "total": 2}
                listed = project.commits.list(with_stats=True, per_page=2, get_all=False)
                assert [item.id for item in listed] == [second, first]
                assert listed[0].stats == commit.stats and listed[1].stats["additions"] > 50000
                page.goto(commit.web_url)
                page.locator("#commit-title",has_text="Change a line after rename").wait_for()
                page.locator("#commit-parents a").click()
                page.locator("#commit-title",has_text="Seed lines").wait_for()
                page.goto(project.branches.get("main").web_url)
                page.get_by_test_id("last-commit-history").click()
                expect(page.get_by_test_id("commit-title-link").first).to_have_text("Change a line after rename")
                browser.close()
            data=os.urandom(131073);oid=hashlib.sha256(data).hexdigest()
            batch=requests.post(p.http_url_to_repo+"/info/lfs/objects/batch",headers={"Authorization":auth},
                                json={"operation":"upload","objects":[{"oid":oid,"size":len(data)}]},timeout=5)
            action=batch.json()["objects"][0]["actions"]["upload"]
            requests.put(action["href"],headers={"Authorization":auth},data=data,timeout=5).raise_for_status()
            pointer=f"version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {len(data)}\n".encode()
            (clone/"model").write_bytes(pointer)
            git("add","model");git("commit","-m","LFS model");git("push","origin","main")
            assert project.files.raw("model",ref="main")==pointer
            url=base+f"/api/v4/projects/{p.id}/repository/files/model/raw"
            def raw(actor="reader",extra=None):
                return requests.get(url,params={"ref":"main","lfs":"true"},headers={"PRIVATE-TOKEN":tokens[actor]}|(extra or {}),timeout=5)
            assert raw().content==data
            part=raw(extra={"Range":"bytes=20-30"})
            assert part.status_code==206 and part.content==data[20:31] and part.headers["ETag"]=='"'+oid+'"'
            assert raw(extra={"Range":"bytes=9999999-"}).status_code==416
            assert raw("outside").status_code==404
            assert project.files.raw(path,ref=second,query_parameters={"lfs":"true"})==(clone/path).read_bytes()
    print("PASS: Git blame groups across rename and edits, exact lines and authors, HEAD metadata, ranges and limits, python-gitlab, browser paging, private raw LFS and byte ranges")

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-blame-") as d:exercise(Path(d))
