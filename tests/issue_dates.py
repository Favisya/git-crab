"""Issue deadlines and historical closed states that lack a date or actor."""
import os
from pathlib import Path
import tempfile
import gitlab
import smoke


def exercise(root, env):
    with smoke.cluster(root,env) as db:
        env=env|{"DATABASE_URL":db}
        token=smoke.run(smoke.BINARY,"create-user","alice",env=env).stdout.decode().strip()
        def sql(query):
            return smoke.run("psql","-XAtq",db,"-c",query,env=env).stdout.decode().strip()
        with smoke.application(root,env) as base:
            project=gitlab.Gitlab(base,private_token=token).projects.create({"name":"history"})
            issue=project.issues.create({"title":"release","start_date":"2028-02-28",
                                         "due_date":"2028-02-29","labels":"urgent"})
            assert (issue.start_date,issue.due_date)==("2028-02-28","2028-02-29")
            iid=issue.iid
            api=f"/api/v4/projects/{project.id}/issues/{iid}"
            cred=smoke.auth("alice",token)
            for field in ("start_date","due_date"):
                for invalid in ["2025-02-29","not-a-date"]:
                    assert smoke.api(base,api,cred,"PUT",{field:invalid})[0]==400
            for reversed_dates in [{"start_date":"2028-03-01"},{"due_date":"2028-02-27"}]:
                assert smoke.api(base,api,cred,"PUT",reversed_dates)[0]==400
            saved=project.issues.get(iid)
            assert (saved.start_date,saved.due_date)==("2028-02-28","2028-02-29")
            for clear in [None,""]:
                paired={"start_date":"2026-11-30","due_date":"2026-12-01"}
                assert smoke.api(base,api,cred,"PUT",paired)[0]==200
                assert project.issues.get(iid).due_date=="2026-12-01"
                assert smoke.api(base,api,cred,"PUT",{"due_date":clear})[0]==200
                saved=project.issues.get(iid)
                assert saved.start_date=="2026-11-30" and saved.due_date is None
                assert smoke.api(base,api,cred,"PUT",{"start_date":clear})[0]==200
                assert project.issues.get(iid).start_date is None
            sql("UPDATE issues SET is_closed=true")
            issue=project.issues.get(iid)
            assert (issue.state,issue.closed_at,issue.attributes["closed_by"])==("closed",None,None),issue.attributes
            assert project.issues.list(state="opened")==[]
            assert [x.iid for x in project.issues.list(state="closed")]==[iid]
            label=project.labels.get("urgent",with_counts=True)
            assert (label.closed_issues_count,label.open_issues_count)==(1,0)
            assert smoke.api(base,api,cred,"PUT",{"state_event":"close","title":"edited"})[0]==200
            issue=project.issues.get(iid)
            assert issue.closed_at is None and issue.attributes["closed_by"] is None
            issue.state_event="reopen";issue.save()
            assert (issue.state,issue.closed_at,issue.attributes["closed_by"])==("opened",None,None)
            assert sql("SELECT state_version FROM issues")=="2"
            issue.state_event="close";issue.save()
            assert issue.state=="closed" and issue.closed_at and issue.attributes["closed_by"]["username"]=="alice"
            assert sql("SELECT state_version FROM issues")=="3"
    print("PASS: issue date ranges, leap days, clearing, closed records with unknown time and actor, state filters, label counts, reopen and generation tracking")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-issue-dates-") as d:
        exercise(Path(d),os.environ.copy())
