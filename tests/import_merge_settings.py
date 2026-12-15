"""Replay merge policy fields from official export JSON and GitLab project detail."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tarfile
import tempfile

import gitlab
import smoke


def exercise(root,archive):
    export=root/"project.json"
    with tarfile.open(archive,"r:*") as tar:
        export.write_bytes(tar.extractfile("./tree/project.json").read())
    original=json.loads(export.read_bytes())
    assert original["only_allow_merge_if_all_discussions_are_resolved"] is False
    # Older CE export roots omit the numeric ID and the squash setting.
    assert "id" not in original and "squash_option" not in original
    env=os.environ.copy()
    live,restore=root/"live",root/"restored"
    live.mkdir()
    restore.mkdir()
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        token=smoke.run(smoke.BINARY,"create-user","owner",env=env).stdout.decode().strip()
        with smoke.application(live,env) as base:
            gl=gitlab.Gitlab(base,private_token=token)
            project=gl.projects.create({"name":"policy","initialize_with_readme":True,"squash_option":"always",
                                        "only_allow_merge_if_all_discussions_are_resolved":True})
            def run(repos,file=export,source=16,dry=False,check=True):
                args=[smoke.BINARY,"import-merge-settings","--owner","owner","--name","policy","--repos",repos,
                      "--source-project",str(source),"--source",file]
                if dry:args.append("--dry-run")
                return smoke.run(*args,env=env,check=check)
            def current():
                p=gl.projects.get(project.id)
                return p.squash_option,p.only_allow_merge_if_all_discussions_are_resolved
            data=json.loads(run(live/"repos",dry=True).stdout)
            assert data["after"]["merge_method"]=="merge" and data["before"]["merge_method"] is None
            assert data["dry_run"] and data["before"]["only_allow_merge_if_all_discussions_are_resolved"]
            assert not data["after"]["only_allow_merge_if_all_discussions_are_resolved"]
            assert current()==("always",True)
            run(live/"repos")
            assert current()==("always",False)
            assert gl.projects.get(project.id).merge_method=="merge"
            project.only_allow_merge_if_all_discussions_are_resolved=True
            project.save()
            sdk=root/"api-project.json"
            details=gl.projects.get(project.id).attributes|{"id":16,"squash_option":"never","only_allow_merge_if_all_discussions_are_resolved":False}
            sdk.write_text(json.dumps(details))
            assert run(live/"repos",sdk,source=17,check=False).returncode
            assert current()==("always",True)
            with ThreadPoolExecutor(2) as workers:
                logs=list(workers.map(lambda _:run(live/"repos",sdk).stdout,range(2)))
            assert sum(b"Previously imported" in line for line in logs)==1
            assert current()==("never",True)
            # Preserve an operator edit on replay even through backup and restore.
            project.squash_option="default_on"
            project.save()
            assert b"Previously imported" in run(live/"repos",sdk).stdout
            assert current()==("default_on",True)
            sdk.write_text(json.dumps(details|{"squash_option":"always"}))
            assert run(live/"repos",sdk,check=False).returncode
            assert current()==("default_on",True)
            sdk.write_text(json.dumps(details))
            assert run(live/"repos",export,source=32,check=False).returncode
            alternate=root/"method.json"
            alternate.write_text(json.dumps({"id":16,"merge_method":"ff","merge_requests_ff_only_enabled":False,
                                             "merge_requests_rebase_enabled":False}))
            assert b"inconsistent GitLab merge method" in run(live/"repos",alternate,check=False).stderr
            alternate.write_text(json.dumps({"id":16,"merge_method":"rebase_merge"}))
            assert b"source merge method changed" in run(live/"repos",alternate,check=False).stderr
            project.merge_method="ff"
            project.save()
            assert b"Previously imported" in run(live/"repos",export).stdout
            assert gl.projects.get(project.id).merge_method=="ff"
            tip=smoke.git(env,"ls-remote",project.http_url_to_repo,"main",credentials=smoke.auth("owner",token)).stdout.split()[0]
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restore,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--source",root/"backup","--repos",restore/"repos",env=env)
        assert b"Previously imported" in run(restore/"repos",sdk).stdout
        with smoke.application(restore,env) as base:
            saved=gitlab.Gitlab(base,private_token=token).projects.get(project.id)
            assert saved.merge_method=="ff"
            assert saved.squash_option=="default_on" and saved.only_allow_merge_if_all_discussions_are_resolved
            assert smoke.git(env,"ls-remote",saved.http_url_to_repo,"main",credentials=smoke.auth("owner",token)).stdout.split()[0]==tip
    print("PASS: real CE export with no ID, v4 project JSON, independent field replay, dry run, concurrent import, rejected changed source, preserved local settings and restored Git ref")


if __name__=="__main__":
    args=argparse.ArgumentParser()
    args.add_argument("--upstream-archive",type=Path,required=True)
    with tempfile.TemporaryDirectory(prefix="forge-import-merge-settings-") as tmp:
        exercise(Path(tmp),args.parse_args().upstream_archive)
