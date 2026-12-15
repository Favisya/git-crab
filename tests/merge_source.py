"""Check GitLab's source branch option, durable receipts, protected refs and reviewed SHAs."""
import json
import os
from pathlib import Path
import tempfile

import gitlab
import smoke


def exercise(root, env):
    env=env|{"GIT_AUTHOR_NAME":"Review","GIT_AUTHOR_EMAIL":"r@example.invalid","GIT_COMMITTER_NAME":"Review",
             "GIT_COMMITTER_EMAIL":"r@example.invalid","GIT_CONFIG_GLOBAL":"/dev/null"}
    with smoke.cluster(root,env) as dsn:
        env=env|{"DATABASE_URL":dsn}
        token=smoke.run(smoke.BINARY,"create-user","alice",env=env).stdout.decode().strip()
        owner=smoke.auth("alice",token)
        with smoke.application(root,env) as base:
            assert smoke.api(base,"/api/projects",owner,"POST",{"name":"demo"})[0]==201
            project=gitlab.Gitlab(base,private_token=token).projects.get("alice/demo")
            local=root/"local"
            remote=base+"/alice/demo.git"
            smoke.git(env,"init","-b","main",str(local))
            def git(*args):
                return smoke.git(env,*args,cwd=local,credentials=owner).stdout.decode().strip()
            git("commit","--allow-empty","-m","Base")
            original=git("rev-parse","HEAD")
            git("commit","--allow-empty","-m","Feature")
            tip=git("rev-parse","HEAD")
            git("push",remote,"main")
            def make(source,target,**kwargs):
                git("push",remote,original+":refs/heads/"+target)
                if source!="main":
                    git("push",remote,tip+":refs/heads/"+source)
                return project.mergerequests.create({"title":"Review","source_branch":source,"target_branch":target}|kwargs)
            def native(iid):
                row=smoke.run("psql","-XAtq",dsn,"-c","SELECT id FROM reviews WHERE iid="+str(iid),env=env).stdout.decode().strip()
                return json.loads(smoke.api(base,"/api/projects/alice/demo/reviews/"+row,owner)[1])
            def ref(name):
                output=git("ls-remote",remote,"refs/heads/"+name)
                return output.split()[0] if output else None
            def accept(iid,options):
                return smoke.api(base,f"/api/v4/projects/{project.id}/merge_requests/{iid}/merge",owner,"PUT",options)[0]

            mr=make("feature/first","base/first",remove_source_branch=True)
            assert mr.force_remove_source_branch
            mr.merge(sha=tip)
            assert native(mr.iid)["source_removed"] and ref("feature/first") is None and ref("base/first")==tip
            assert project.mergerequests.get(mr.iid).should_remove_source_branch
            # The same name, even at the identical SHA, now belongs to a new branch.
            git("push",remote,tip+":refs/heads/feature/first")
            for opts,expected in [({},200),({"should_remove_source_branch":True},200),({"should_remove_source_branch":False},409)]:
                assert accept(mr.iid,opts)==expected
                assert ref("feature/first")==tip
            saved=make("feature/override","base/override")
            saved.remove_source_branch=True
            saved.save()
            assert project.mergerequests.get(saved.iid).force_remove_source_branch
            saved.merge(should_remove_source_branch=False)
            assert native(saved.iid)["source_removed"] is None and ref("feature/override")==tip
            assert accept(saved.iid,{})==200 and ref("feature/override")==tip

            protected=make("release/protected","base/protected")
            assert smoke.api(base,"/api/projects/alice/demo/protected-branches",owner,"PUT",{"pattern":"release/*"})[0]==204
            protected.merge(should_remove_source_branch=True)
            assert native(protected.iid)["source_removed"] is False
            assert ref("base/protected")==ref("release/protected")==tip
            default=make("main","base/default")
            default.merge(should_remove_source_branch=True)
            assert native(default.iid)["source_removed"] is False and ref("main")==ref("base/default")==tip

            stale=make("feature/moved","base/stale",remove_source_branch=True)
            git("commit","--allow-empty","-m","Concurrent update")
            new=git("rev-parse","HEAD")
            git("push",remote,"HEAD:refs/heads/feature/moved")
            assert accept(stale.iid,{"sha":tip})==409
            assert ref("feature/moved")==new and ref("base/stale")==original
            stale.merge(sha=new,strategy="merge_commit")
            result=project.mergerequests.get(stale.iid)
            assert result.merge_commit_sha==ref("base/stale") and ref("feature/moved") is None
            git("fetch",remote,"base/stale")
            assert git("show","-s","--format=%P",result.merge_commit_sha)==original+" "+new
            git("fsck","--full")
    print("PASS: source removal in atomic fast-forward and two-parent merges, create/edit preference, explicit override, protected/default refs, stale SHA, same-SHA branch recreation and repeat")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-source-") as tmp:
        exercise(Path(tmp),os.environ.copy())
