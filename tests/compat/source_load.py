"""Push and clone a long-history fixture containing the pinned CE source tree on a local test instance."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from uuid import uuid4

from run import PIN, smoke

HISTORY=8192
REFS=64


def make_fixture(root, upstream, env):
    def git(directory,*args,payload=None):
        return subprocess.check_output(["git","-C",directory,*args],input=payload,env=env,timeout=300)
    assert git(upstream,"rev-parse","HEAD").decode().strip()==PIN
    repo=root/"source.git"
    subprocess.run(["git","init","--bare","-q","-b","main",repo],check=True,env=env)
    objects=git(upstream,"rev-parse","--path-format=absolute","--git-path","objects").decode().strip()
    (repo/"objects"/"info"/"alternates").write_text(objects+"\n")
    source_entries=git(upstream,"ls-tree","-z",PIN).split(b"\0")
    tree=git(repo,"mktree","-z",payload=b"\0".join(r for r in source_entries if not r.endswith(b"\t.gitlab-ci.yml"))).decode().strip()
    first=git(repo,"commit-tree",tree,"-m","Source snapshot of "+PIN).decode().strip()
    with subprocess.Popen(["git","-C",repo,"fast-import","--quiet"],stdin=subprocess.PIPE,env=env) as proc:
        for i in range(1,HISTORY+1):
            content=f"{i}\n".encode()
            msg=f"History step {i}".encode()
            parent=("from "+first+"\n").encode() if i==1 else b""
            header=f"commit refs/heads/main\ncommitter Fixture <qa@example.invalid> {1700000000+i} +0000\ndata {len(msg)}\n".encode()
            proc.stdin.write(header+msg+b"\n"+parent+f"M 100644 inline .bench-sequence\ndata {len(content)}\n".encode()+content+b"\n")
        proc.stdin.close()
        assert proc.wait(timeout=180)==0
    history=git(repo,"rev-list","main").splitlines()
    assert len(history)==HISTORY+1
    updates=b"".join(f"create refs/heads/slice-{i:02} ".encode()+history[i*100]+b"\n" for i in range(1,REFS))
    git(repo,"update-ref","--stdin",payload=updates)
    objects_reachable=git(repo,"rev-list","--objects","main").count(b"\n")
    # Size and number of objects in the root release snapshot, including the small test marker.
    sizes=git(repo,"ls-tree","-lr","-z","main").split(b"\0")
    blobs=[int(row.split(b"\t",1)[0].split()[-1]) for row in sizes if row and row.split()[1]==b"blob"]
    return repo,{"upstream":PIN,"upstream_tree":git(upstream,"rev-parse",PIN+"^{tree}").decode().strip(),
                 "head":history[0].decode(),"tree":git(repo,"rev-parse","main^{tree}").decode().strip(),
                 "commits":len(history),"heads":REFS,"file_paths":len(blobs),"working_tree_blob_bytes":sum(blobs),
                 "reachable_objects":objects_reachable}


def exercise(args,root):
    env=os.environ|{"GIT_TERMINAL_PROMPT":"0","GIT_NO_LAZY_FETCH":"1","GIT_CONFIG_GLOBAL":"/dev/null",
                    "GIT_AUTHOR_NAME":"Fixture","GIT_COMMITTER_NAME":"Fixture","GIT_AUTHOR_EMAIL":"qa@example.invalid",
                    "GIT_COMMITTER_EMAIL":"qa@example.invalid","GIT_AUTHOR_DATE":"2026-01-01T00:00:00Z","GIT_COMMITTER_DATE":"2026-01-01T00:00:00Z"}
    repo,meta=make_fixture(root,args.upstream.resolve(),env)
    if args.fixture_only:
        print(json.dumps(meta,indent=2));return
    base=args.base.rstrip("/")
    if urlsplit(base).hostname not in ("localhost","127.0.0.1","::1"):
        raise ValueError("Use this reference-data benchmark on a disposable loopback instance.")
    user,token=env["BENCH_USER"],env["BENCH_TOKEN"]
    auth=smoke.auth(user,token)
    project=smoke.api(base,"/api/v4/projects","Bearer "+token,"POST",{"name":"ce-source-bench-"+uuid4().hex[:10],"initialize_with_readme":False})
    assert project[0]==201,project[0]
    project=json.loads(project[1])
    remote=base+"/"+project["path_with_namespace"]+".git"
    gengit=env|{"GIT_CONFIG_COUNT":"1","GIT_CONFIG_KEY_0":"http.extraHeader","GIT_CONFIG_VALUE_0":"Authorization: "+auth}
    def git(path,*args):
        # The initial import packs the complete source tree. A longer deadline also covers server-side hooks.
        res=subprocess.run(["git","-C",path,*args],env=gengit,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=600)
        if res.returncode:raise RuntimeError((args[0],res.returncode,res.stderr.decode(errors="replace")[-1000:]))
        return res.stdout
    start=time.monotonic()
    git(repo,"-c","http.postBuffer=8388608","push","--atomic","--all",remote)
    upload=time.monotonic()-start
    actual=git(repo,"ls-remote","--heads",remote).splitlines()
    assert len(actual)==REFS and (meta["head"]+"\trefs/heads/main").encode() in actual
    timings=[]
    packed_sizes=[]
    for index in range(args.clones+1):
        dest=root/"clone"
        start=time.monotonic()
        git(root,"clone","--no-checkout","--quiet",remote,str(dest))
        duration=(time.monotonic()-start)*1000
        assert git(dest,"rev-parse","HEAD").decode().strip()==meta["head"]
        assert git(dest,"rev-parse","HEAD^{tree}").decode().strip()==meta["tree"]
        assert int(git(dest,"rev-list","--count","HEAD"))==meta["commits"]
        if index==0:
            git(dest,"fsck","--strict","--no-dangling")
        else:
            timings.append(round(duration,3))
            packed_sizes.append(sum(f.stat().st_size for f in (dest/".git/objects/pack").glob("*.pack")))
        shutil.rmtree(dest)
    ordered=sorted(timings)
    print(json.dumps({"label":args.label,"project_id":project["id"],"fixture":meta,"atomic_initial_push_s":round(upload,3),
                      "clone_c1":{"samples_ms":timings,"p50_ms":statistics.median(timings),"p95_ms":ordered[math.ceil(.95*len(ordered))-1],
                                  "warmup":1,"pack_bytes":packed_sizes},"completed_fsck":True},indent=2))


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--upstream",type=Path,required=True);p.add_argument("--base");p.add_argument("--label");p.add_argument("--fixture-only",action="store_true")
    p.add_argument("--clones",type=int,default=20)
    a=p.parse_args()
    if a.clones<1 or not a.fixture_only and (not a.base or not a.label):p.error("Specify a local instance, a label, and a positive clone count.")
    with tempfile.TemporaryDirectory(prefix="forge-source-load-") as tmp:exercise(a,Path(tmp))
