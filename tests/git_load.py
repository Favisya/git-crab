"""Measure full private clones and concurrent Git pushes to independent branches of one project."""
import argparse
import concurrent.futures
import json
import math
import os
from pathlib import Path
import random
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
from uuid import uuid4

import smoke


def distribution(latencies):
    values = sorted(latencies)
    return {"completed": len(values), "p50_ms": round(statistics.median(values), 2) if values else None,
            "p95_ms": round(values[math.ceil(.95*len(values))-1], 2) if values else None}


def fixture(path, env, mib, nrefs):
    smoke.git(env, "init", "--bare", "-q", "-b", "main", str(path))
    generator = random.Random(1962)
    # Single invocation, fixed dates and bytes: the same fixture SHA on every target.
    refs = []
    with subprocess.Popen(["git", "-C", path, "fast-import", "--quiet"], stdin=subprocess.PIPE, env=env) as proc:
        for i in range(mib * 8):
            blob = generator.randbytes(128*1024)
            header = (f"commit refs/heads/main\nmark :{i+1}\ncommitter Load Test <bench@example.invalid> "
                      f"{1700000000+i} +0000\ndata 12\nwrite object\nM 100644 inline file-{i:04}.bin\n"
                      f"data {len(blob)}\n").encode()
            proc.stdin.write(header + blob + b"\n")
        proc.stdin.close()
        assert proc.wait() == 0
    def g(*args):
        return smoke.git(env, *args, cwd=path).stdout.decode().strip()
    history = g("rev-list", "main").splitlines()
    for i in range(nrefs-1):
        name = f"refs/heads/feature-{i:04}"
        refs.append(f"create {name} {history[i % len(history)]}\n")
    subprocess.run(["git", "-C", path, "update-ref", "--stdin"], input="".join(refs).encode(),env=env,check=True)
    return history[0]


def run(args, root):
    env = os.environ | {"GIT_CONFIG_GLOBAL":"/dev/null","GIT_TERMINAL_PROMPT":"0",
                        "GIT_AUTHOR_NAME":"Load Test","GIT_COMMITTER_NAME":"Load Test",
                        "GIT_AUTHOR_EMAIL":"bench@example.invalid","GIT_COMMITTER_EMAIL":"bench@example.invalid",
                        "GIT_AUTHOR_DATE":"2026-01-01T00:00:00Z","GIT_COMMITTER_DATE":"2026-01-01T00:00:00Z"}
    user, token = env["BENCH_USER"], env["BENCH_TOKEN"]
    base = args.base.rstrip("/")
    credentials = smoke.auth(user,token)
    def api(path,method="GET",body=None,code=200):
        status, data = smoke.api(base,"/api/v4"+path,"Bearer "+token,method,body)
        assert status==code,(method,path,status)
        return json.loads(data)
    source=root/"source.git"
    head = fixture(source,env,args.mib,args.refs)
    if args.project_id:
        project=api("/projects/"+str(args.project_id))
    else:
        project=api("/projects","POST",{"name":"disk-load-"+uuid4().hex[:10],"initialize_with_readme":False},201)
    remote=base+"/"+project["path_with_namespace"]+".git"
    def git(*argv, **kw):
        return smoke.git(env,*argv,cwd=source,credentials=credentials,**kw)
    if not args.project_id:
        git("push","--all",remote)
    known=git("ls-remote","--heads",remote).stdout.decode().splitlines()
    assert any(row==head+"\trefs/heads/main" for row in known)
    assert len(known)>=args.refs
    results={}
    def series(name,workers,n,action):
        errors=[]
        start=time.perf_counter()
        def timed(i):
            t=time.perf_counter()
            try:
                action(i)
            except (AssertionError,subprocess.CalledProcessError,RuntimeError,OSError) as ex:
                # Only non-secret exception types in reports.
                errors.append(type(ex).__name__)
                return None
            return (time.perf_counter()-t)*1000
        with concurrent.futures.ThreadPoolExecutor(workers) as pool:
            samples=list(pool.map(timed,range(n)))
        duration=time.perf_counter()-start
        results[name]=distribution([x for x in samples if x is not None])|{"attempted":n,"errors":len(errors),
                "error_types":sorted(set(errors)),"wall_s":round(duration,3),"operations_s":round((n-len(errors))/duration,3)}
    def clone(i):
        dest=root/f"clone-{i}"
        try:
            smoke.git(env,"clone","-q","--no-checkout",remote,str(dest),credentials=credentials)
            assert smoke.git(env,"rev-parse","HEAD",cwd=dest).stdout.decode().strip()==head
        finally:
            if dest.exists(): shutil.rmtree(dest)
    clone(-1)
    series("clone_c1",1,args.clones,clone)
    series("clone_c4",4,args.clones,clone)
    base_tree=git("ls-tree","-z","main").stdout
    data_generator=random.Random(1962+args.round)
    def git_input(args, payload):
        return subprocess.check_output(["git","-C",source,*args],input=payload,env=env).decode().strip()

    for clients in (1,4):
        refs=[f"refs/heads/load-{args.round}-{clients}-{j}" for j in range(clients)]
        git("push",remote,*[head+":"+r for r in refs])
        # Each actor publishes one private branch serially. Distinct actors push concurrently.
        ids=[]
        for j,ref in enumerate(refs):
            prev=head
            commits=[]
            for k in range(args.pushes//clients):
                blob=git_input(["hash-object","-w","--stdin"],data_generator.randbytes(args.push_kib*1024))
                tree=git_input(["mktree","-z"],base_tree+f"100644 blob {blob}\tload.bin\0".encode())
                prev=git("commit-tree",tree,"-p",prev,"-m",f"round {args.round} clients {clients} actor {j} push {k}").stdout.decode().strip()
                commits.append(prev)
            ids.append(commits)
        barrier=threading.Barrier(clients)
        def actor(j):
            times=[]
            barrier.wait(timeout=30)
            for oid in ids[j]:
                start=time.perf_counter()
                res=git("push","--porcelain",remote,oid+":"+refs[j],check=False)
                elapsed=(time.perf_counter()-start)*1000
                times.append(elapsed if res.returncode==0 else None)
            return times
        started=time.perf_counter()
        with concurrent.futures.ThreadPoolExecutor(clients) as pool:
            times=[t for samples in pool.map(actor,range(clients)) for t in samples]
        seconds=time.perf_counter()-started
        published={name:oid for oid,name in (r.split("\t") for r in git("ls-remote","--heads",remote,*refs).stdout.decode().splitlines())}
        matches=sum(published.get(ref)==ids[j][-1] for j,ref in enumerate(refs))
        git("push",remote,"--delete",*[ref.removeprefix("refs/heads/") for ref in refs])
        successes=[t for t in times if t is not None]
        results[f"push_c{clients}"]=distribution(successes)|{"attempted":len(times),"errors":len(times)-len(successes),
                          "wall_s":round(seconds,3),"operations_s":round(len(successes)/seconds,3),"verified_final_refs":matches}
    project_id=project["id"]
    out={"server":args.label,"project_id":project_id,"round":args.round,"head":head,"payload_mib":args.mib,
         "commits":args.mib*8,"initial_refs":args.refs,"clone_warmups":1,"client_git":subprocess.check_output(["git","--version"],text=True).strip(),
         "push_kib":args.push_kib,"push_fixture":"one new deterministic binary blob and commit per push. Test branches are removed after final tip verification.","measurements":results}
    print(json.dumps(out,indent=2))
    if any(s["errors"] for s in results.values()) or any(results[f"push_c{n}"]["verified_final_refs"]!=n for n in (1,4)):
        raise SystemExit(1)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True);parser.add_argument("--label",required=True)
    parser.add_argument("--round",type=int,required=True)
    parser.add_argument("--mib",type=int,default=32);parser.add_argument("--refs",type=int,default=96)
    parser.add_argument("--clones",type=int,default=24);parser.add_argument("--pushes",type=int,default=32)
    parser.add_argument("--push-kib",type=int,default=64)
    parser.add_argument("--project-id",type=int,help="Reuse the seeded project for later rounds.")
    args=parser.parse_args()
    if args.push_kib<1 or args.mib<1 or args.refs<2 or args.clones<4 or args.pushes<4 or args.pushes%4 or args.round<1:
        parser.error("Positive counts and a multiple of four pushes are required.")
    with tempfile.TemporaryDirectory(prefix="forge-git-load-") as temp:run(args,Path(temp))
