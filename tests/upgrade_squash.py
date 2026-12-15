"""Upgrade pre-squash live data and its backup without invalidating historic import receipts."""
import argparse
import json
import os
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root,old):
    env=os.environ|{"GIT_AUTHOR_NAME":"A","GIT_COMMITTER_NAME":"A","GIT_AUTHOR_EMAIL":"a@test.invalid",
                    "GIT_COMMITTER_EMAIL":"a@test.invalid"}
    live,restored=root/"live",root/"restore"
    live.mkdir()
    restored.mkdir()
    source=root/"mrs.ndjson"
    users=root/"users.tsv"
    users.write_text("7\towner\n")
    new=smoke.BINARY
    def importer(binary,dest):
        return smoke.run(binary,"import-merge-requests","--owner","owner","--name","old","--source",source,
                         "--source-project","31","--users",users,"--repos",dest/"repos",env=env).stdout
    def exercise_new(dest,base):
        gl=gitlab.Gitlab(base,private_token=token)
        project=gl.projects.get(pid)
        assert project.squash_option=="default_off"
        historical=project.mergerequests.get(12)
        assert historical.squash_commit_sha==head and historical.squash
        assert not project.mergerequests.get(11).squash
        assert project.mergerequests.get(11).title=="Local edit"
        assert b"2 previously imported" in importer(new,dest)
        project.squash_option="always"
        project.save()
        mr=project.mergerequests.get(11)
        assert mr.squash_on_merge and not mr.squash
        mr.merge(sha=head)
        result=project.mergerequests.get(11)
        assert result.squash_commit_sha and project.commits.get(result.squash_commit_sha).parent_ids==[first]
        assert project.branches.get("main").commit["id"]==result.squash_commit_sha
        assert b"2 previously imported" in importer(new,dest)
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        smoke.BINARY=str(old)
        token=smoke.run(old,"create-user","owner",env=env).stdout.decode().strip()
        auth=smoke.auth("owner",token)
        with smoke.application(live,env) as base:
            gl=gitlab.Gitlab(base,private_token=token)
            project=gl.projects.create({"name":"old","initialize_with_readme":True})
            pid=project.id
            work=root/"clone"
            smoke.git(env,"clone",project.http_url_to_repo,work,credentials=auth)
            first=smoke.git(env,"rev-parse","HEAD",cwd=work).stdout.decode().strip()
            smoke.git(env,"commit","--allow-empty","-m","Candidate",cwd=work)
            head=smoke.git(env,"rev-parse","HEAD",cwd=work).stdout.decode().strip()
            smoke.git(env,"push","origin","HEAD:topic",cwd=work,credentials=auth)
            stamp="2023-06-10T09:00:00Z"
            row={"id":31,"iid":11,"source_project_id":31,"target_project_id":31,"title":"Earlier import",
                 "description":"Original","author_id":7,"created_at":stamp,"updated_at":stamp,"source_branch":"topic",
                 "target_branch":"main","state":"opened","source_branch_sha":head,"target_branch_sha":first,
                 "merge_request_diff":{"base_commit_sha":first,"head_commit_sha":head,"start_commit_sha":first}}
            archived=row|{"id":32,"iid":12,"state":"merged","squash":True,"squash_commit_sha":head,"merge_commit_sha":head,
                          "metrics":{"merged_at":stamp}}
            source.write_text(json.dumps(row)+"\n"+json.dumps(archived)+"\n")
            assert b"2 merge requests imported" in importer(old,live)
            mr=project.mergerequests.get(11)
            mr.title="Local edit"
            mr.save()
        smoke.run(old,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
        smoke.BINARY=new
        with smoke.application(live,env) as base:
            exercise_new(live,base)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(new,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:
            exercise_new(restored,base)
    print("PASS: live upgrade and restore from v42 preserve historical squash SHA, both old import receipts and local title; one-parent merge uses the newly configured project rule")


if __name__=="__main__":
    args=argparse.ArgumentParser()
    args.add_argument("--old",type=Path,required=True)
    with tempfile.TemporaryDirectory(prefix="forge-upgrade-squash-") as temp:
        exercise(Path(temp),args.parse_args().old)
