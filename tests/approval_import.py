"""Backfill real CE approval relations after upgrading without granting unreviewed commits a vote."""
import argparse
import json
import os
from pathlib import Path
import tempfile

import gitlab
from playwright.sync_api import sync_playwright
import smoke


def exercise(root,old,fixture):
    votes=next(row["approvals"] for row in map(json.loads,fixture.read_text().splitlines()) if row.get("approvals"))
    assert len(votes)==4 and len({v["user_id"] for v in votes})==4
    live,restored=root/"old",root/"restored"
    live.mkdir()
    restored.mkdir()
    users=root/"users.tsv"
    source=root/"reviews.ndjson"
    names={vote["user_id"]:"reviewer"+str(vote["user_id"]) for vote in votes}
    def mappings(count):
        users.write_text("410\towner\n"+"".join(f"{i}\t{name}\n" for i,name in list(names.items())[:count]))
    mappings(2)
    env=os.environ|{"GIT_AUTHOR_NAME":"Reviewer","GIT_COMMITTER_NAME":"Reviewer","GIT_AUTHOR_EMAIL":"a@test.invalid","GIT_COMMITTER_EMAIL":"a@test.invalid"}
    new=smoke.BINARY
    def load(binary,dest,*args,check=True):
        return smoke.run(binary,"import-merge-requests","--owner","owner","--name","code","--source-project","140",
                         "--source",source,"--users",users,"--repos",dest/"repos",*args,env=env,check=check)
    def write(*records):
        source.write_text("".join(json.dumps(r)+"\n" for r in records))
    with smoke.cluster(live,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.BINARY=str(old)
        tokens={name:smoke.run(old,"create-user",name,env=env).stdout.decode().strip() for name in ["owner",*names.values()]}
        with smoke.application(live,env) as base:
            project=gitlab.Gitlab(base,private_token=tokens["owner"]).projects.create({"name":"code","initialize_with_readme":True})
            auth=smoke.auth("owner",tokens["owner"])
            clone=root/"clone"
            smoke.git(env,"clone",project.http_url_to_repo,clone,credentials=auth)
            def git(*args):
                return smoke.git(env,*args,cwd=clone,credentials=auth).stdout.decode().strip()
            initial=git("rev-parse","HEAD")
            git("commit","--allow-empty","-m","Proposed change")
            head=git("rev-parse","HEAD")
            git("push","origin","HEAD:feature")
            date="2020-01-08T12:00:00Z"
            common={"source_project_id":140,"target_project_id":140,"author_id":410,"created_at":date,"updated_at":date,
                    "source_branch":"feature","target_branch":"main","source_branch_sha":head,"target_branch_sha":initial,"approvals":votes}
            open_mr=common|{"id":20,"iid":1,"state":"opened","title":"Open"}
            archived=common|{"id":21,"iid":2,"state":"closed","title":"Archived","merge_request_diff":{"base_commit_sha":initial,"start_commit_sha":initial,"head_commit_sha":head}}
            write(open_mr,archived)
            assert b"2 merge requests imported" in load(old,live).stdout
            mr=project.mergerequests.get(1)
            mr.title="Kept locally"
            mr.save()
        smoke.run(old,"backup","--repos",live/"repos","--destination",root/"copy",env=env)
    smoke.BINARY=new
    with smoke.cluster(restored,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.run(new,"restore","--repos",restored/"repos","--source",root/"copy",env=env)
        with smoke.application(restored,env) as base:
            gl=gitlab.Gitlab(base,private_token=tokens["owner"])
            pr=gl.projects.get("owner/code")
            def archive(iid,credentials=auth):
                return smoke.api(base,f"/api/v4/projects/{pr.id}/merge_requests/{iid}/imported_approvals",credentials)
            assert b"4 exported approvals recorded" in load(new,restored,"--dry-run").stdout
            assert json.loads(archive(1)[1])==[]
            assert b"4 unmapped approval identities skipped" in load(new,restored).stdout
            assert len(json.loads(archive(1)[1]))==2
            mappings(4)
            assert b"4 exported approvals recorded" in load(new,restored).stdout
            assert b"0 exported approvals recorded" in load(new,restored).stdout
            live_mr=pr.mergerequests.get(1)
            assert live_mr.title=="Kept locally" and live_mr.has_imported_approvals
            assert not live_mr.approvals.get().approved and len(json.loads(archive(1)[1]))==4
            history=pr.mergerequests.get(2)
            assert history.approvals.get().approved and not history.approvals.get().user_can_approve
            recorded=history.approvals.get().approved_by
            assert {v["user"]["username"] for v in recorded}==set(names.values()) and recorded==json.loads(archive(2)[1])
            assert all(v["approved_at"].startswith("2020-01-07") for v in recorded)
            outsider=next(iter(names.values()))
            assert archive(1,smoke.auth(outsider,tokens[outsider]))[0]==404
            with sync_playwright() as playwright:
                browser=playwright.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page=browser.new_page(http_credentials={"username":"owner","password":tokens["owner"],"origin":base})
                page.goto(live_mr.web_url)
                page.get_by_text("Одобрений пока нет.",exact=True).wait_for()
                page.get_by_text("Одобрения из выгрузки GitLab",exact=True).click()
                page.locator("#review-approvals details p",has_text=outsider+" ·").wait_for()
                browser.close()
            write(open_mr|{"approvals":[votes[0]|{"created_at":date},*votes[1:]]},archived)
            assert b"approval or user mapping changed" in load(new,restored,check=False).stderr
            assert json.loads(archive(2)[1])==recorded
            write(open_mr,archived)
            pr.mergerequests.get(1).approve(sha=head)
            assert b"0 exported approvals recorded" in load(new,restored).stdout
            assert len(pr.mergerequests.get(1).approvals.get().approved_by)==1
    print("PASS: schema 44 backup, real CE export approvals for live and archived reviews, dry-run, supplementary identity mappings, conflicting receipt rollback, independent current votes and Chromium history")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--old",required=True,type=Path)
    parser.add_argument("--upstream-fixture",required=True,type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-approval-import-") as directory:
        exercise(Path(directory),args.old.resolve(),args.upstream_fixture)
