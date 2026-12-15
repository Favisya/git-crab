"""Read historical and open cross-project GitLab MRs through real Git and python-gitlab."""
import argparse
import json
import os
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root,fixture):
    live,restored=root/"live",root/"restored"
    live.mkdir()
    restored.mkdir()
    env=os.environ|{"GIT_AUTHOR_NAME":"Submitter","GIT_AUTHOR_EMAIL":"a@local.invalid",
                    "GIT_COMMITTER_NAME":"Submitter","GIT_COMMITTER_EMAIL":"a@local.invalid"}
    mapping,users,reviews,graph=(root/n for n in ("projects.tsv","users.tsv","reviews.ndjson","network.ndjson"))
    users.write_text("44\tauthor\n")
    mapping.write_text("5\tlead/upstream\n4\tauthor/proposed\n")
    graph.write_text('{"id":4,"forked_from_project":{"id":5}}\n')
    def rows(*data):
        reviews.write_text("".join(json.dumps(v)+"\n" for v in data))
    def load(*extra,actor="lead",ok=True):
        return smoke.run(smoke.BINARY,"import-merge-requests","--source-project","5","--owner","lead","--name","upstream",
                         "--source",reviews,"--users",users,"--repos",storage,"--projects",mapping,"--actor",actor,*extra,env=env,check=ok)
    def archive_backup():
        smoke.run(smoke.BINARY,"backup","--repos",storage,"--destination",root/"backup",env=env)
    with smoke.cluster(live,env) as db:
        storage=live/"repos"
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("lead","author","viewer")}
        auth={u:smoke.auth(u,t) for u,t in tokens.items()}
        with smoke.application(live,env) as base:
            lead,author,viewer=[gitlab.Gitlab(base,private_token=tokens[u]) for u in ("lead","author","viewer")]
            for api in (lead,author,viewer):api.auth()
            target=lead.projects.create({"name":"upstream","initialize_with_readme":True,"merge_method":"ff"})
            source=author.projects.create({"name":"proposed"})
            for user in (author,viewer):
                target.members.create({"user_id":user.user.id,"access_level":20})
            work=root/"checkout"
            smoke.git(env,"clone",target.http_url_to_repo,work,credentials=auth["lead"])
            def git(*args,who="author"):
                return smoke.git(env,*args,cwd=work,credentials=auth[who]).stdout.decode().strip()
            base_sha=git("rev-parse","HEAD")
            git("remote","add","fork",source.http_url_to_repo)
            (work/"proposal.txt").write_text("from the source repository\n")
            git("add",".");git("commit","-m","Proposal");git("push","fork","main")
            head=git("rev-parse","HEAD")
            git("switch","-c","archived")
            (work/"archived.txt").write_text("available only after an extra history fetch\n")
            git("add",".");git("commit","-m","Historical commit")
            old_head=git("rev-parse","HEAD")
            git("switch","main")
            time="2025-02-03T04:05:06Z"
            standard={"title":"Private imported proposal","author_id":44,"created_at":time,"updated_at":time,
                      "source_project_id":4,"target_project_id":5,"source_branch":"main","target_branch":"main",
                      "merge_request_diff":{"base_commit_sha":base_sha,"head_commit_sha":head,"start_commit_sha":base_sha}}
            closed=standard|{"id":101,"iid":6,"state":"closed","metrics":{"latest_closed_at":time}}
            missing=standard|{"id":102,"iid":7,"state":"merged","merge_commit_sha":head,"metrics":{"merged_at":time},
                              "merge_request_diff":{"base_commit_sha":base_sha,"head_commit_sha":old_head,"start_commit_sha":base_sha}}
            # GitLab's actual fixture has an open fork MR with no recoverable SHA and another with an unmapped source.
            upstream=[json.loads(line) for line in fixture.read_text().splitlines()]
            incomplete=next(r for r in upstream if r.get("source_project_id")==4 and r["iid"]==8)
            unmapped=next(r for r in upstream if r.get("source_project_id")==2147483547 and r["iid"]==9)
            opened=standard|{"id":105,"iid":10,"state":"opened","diff_head_sha":head,
                             "merge_params":{"force_remove_source_branch":"1"},
                             "notes":[{"id":701,"project_id":5,"noteable_id":105,"noteable_type":"MergeRequest","system":False,
                                       "author_id":44,"note":"Original discussion","created_at":time,"updated_at":time}]}
            rows(closed,missing,incomplete,unmapped,opened)
            assert load(ok=False).returncode
            source.members.create({"user_id":lead.user.id,"access_level":20})
            assert load(ok=False).returncode
            smoke.run(smoke.BINARY,"import-forks","--projects",mapping,"--source",graph,"--actor","author",env=env)
            assert load(actor="author",ok=False).returncode
            rows(closed,opened|{"target_branch_sha":head})
            assert load(ok=False).returncode and target.mergerequests.list()==[]
            rows(closed,missing,incomplete,unmapped,opened)
            dry=load("--dry-run").stdout
            assert b"dry run: 3 merge requests" in dry and target.mergerequests.list()==[]
            assert not list((storage/".forge-fork-staging").glob("pending-review-*"))
            report=load().stdout
            assert b"3 merge requests imported" in report and b"2 unsupported" in report and b"1 historical requests with unavailable" in report,report
            assert b"3 previously imported" in load().stdout
            assert git("ls-remote","origin","refs/heads/main",who="lead").split()[0]==base_sha
            assert git("ls-remote","fork","refs/heads/main").split()[0]==head
            path=f"/api/v4/projects/{target.id}/merge_requests"
            reader_project=viewer.projects.get(target.id)
            assert {r.iid for r in reader_project.mergerequests.list()}=={6,7,10}
            for n,state in [(6,"closed"),(7,"merged"),(10,"opened")]:
                mr=reader_project.mergerequests.get(n)
                assert (mr.source_project_id,mr.target_project_id,mr.source_branch,mr.state)==(source.id,target.id,"main",state)
            assert reader_project.mergerequests.get(6).closed_at.startswith("2025-02-03")
            for n in (6,10):
                mr=reader_project.mergerequests.get(n)
                assert mr.changes()["changes"][0]["new_path"]=="proposal.txt" and [c.id for c in mr.commits()]==[head]
            assert smoke.api(base,path+"/7/changes",auth["viewer"])[0]==409
            git("push","fork","archived")
            assert b"0 historical snapshots supplemented" in load().stdout
            assert b"1 historical snapshots supplemented" in load("--refresh-history","--dry-run").stdout
            assert smoke.api(base,path+"/7/changes",auth["viewer"])[0]==409
            assert b"1 historical snapshots supplemented" in load("--refresh-history").stdout
            assert b"0 historical snapshots supplemented" in load("--refresh-history").stdout
            assert reader_project.mergerequests.get(7).changes()["changes"][0]["new_path"]=="archived.txt"
            git("push","fork","--delete","archived")
            assert next(iter(reader_project.mergerequests.get(7).commits())).id==old_head
            assert reader_project.mergerequests.get(10).notes.list()[0].body=="Original discussion"
            assert reader_project.mergerequests.get(10).force_remove_source_branch is False
            assert smoke.api(base,f"/api/v4/projects/{source.id}",auth["viewer"])[0]==404
            lead.projects.create({"name":"different","initialize_with_readme":True})
            original=mapping.read_text()
            mapping.write_text(original.replace("author/proposed","lead/different"))
            assert load(ok=False).returncode
            mapping.write_text(original)
            target.protectedbranches.get("main").delete()
            target.protectedbranches.create({"name":"main","push_access_level":0,"merge_access_level":40})
            target.mergerequests.get(10).merge(sha=head)
            assert git("ls-remote","origin","main",who="lead").split()[0]==head
            assert git("ls-remote","fork","main").split()[0]==head
            assert target.mergerequests.get(10).state=="merged"
            source.delete_fork_relation()
            assert b"3 previously imported" in load().stdout and target.mergerequests.get(6).state=="closed"
            target_id=target.id
        archive_backup()
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        storage=restored/"repos"
        smoke.run(smoke.BINARY,"restore","--repos",storage,"--source",root/"backup",env=env)
        assert b"3 previously imported" in load().stdout
        with smoke.application(restored,env) as base:
            project=gitlab.Gitlab(base,private_token=tokens["viewer"]).projects.get(target_id)
            assert project.mergerequests.get(6).changes()["changes"][0]["new_path"]=="proposal.txt"
            assert project.mergerequests.get(10).merge_commit_sha==head
            assert smoke.git(env,"ls-remote",project.http_url_to_repo,"main",credentials=auth["viewer"]).stdout.split()[0].decode()==head
    print("PASS: original GitLab fixture omissions, independent project mapping and ACL, transactional stale SHA rejection, historical diffs across separate object databases, live protected merge, notes, replay, detach and backup restore")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--upstream-fixture",type=Path,required=True)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-cross-mr-import-") as name:
        exercise(Path(name),args.upstream_fixture)
