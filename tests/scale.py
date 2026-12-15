"""Reproducible timings for a local Git history and a real PostgreSQL instance."""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

import smoke
import v4


def seed(root, env, count, branches, tags):
    repo=root/"fixture.git"
    smoke.git(env,"init","--bare","--initial-branch=main",str(repo))
    stream=root/"history.fi"
    with stream.open("wb") as data:
        for i in range(1,count+1):
            message=f"Revision {i}\n".encode()
            content=f"{i}\n".encode()
            data.write(f"commit refs/heads/main\nmark :{i}\ncommitter Scale <scale@example.invalid> {1500000000+i} +0000\ndata {len(message)}\n".encode()+message)
            if i>1: data.write(f"from :{i-1}\n".encode())
            data.write(f"M 100644 inline history.txt\ndata {len(content)}\n".encode()+content+b"\n")
        for prefix,total in [("heads",branches),("tags",tags)]:
            for i in range(total):
                mark=1+(i*37)%count
                data.write(f"reset refs/{prefix}/sample-{i:06d}\nfrom :{mark}\n\n".encode())
        data.write(b"done\n")
    with stream.open("rb") as data:
        subprocess.run(["git","--git-dir",str(repo),"fast-import","--quiet"],stdin=data,env=env,check=True,timeout=180)
    return repo


def exercise(root, env, options):
    repo=seed(root,env,options.commits,options.branches,options.tags)
    with smoke.cluster(root,env) as dsn:
        native=env|{"DATABASE_URL":dsn}
        owner=smoke.auth("scale",smoke.run(smoke.BINARY,"create-user","scale",env=native).stdout.decode().strip())
        with smoke.application(root,native) as base:
            started=time.monotonic()
            smoke.run(smoke.BINARY,"import-repository","--owner","scale","--name","sized","--source",repo,"--repos",root/"repos",env=native)
            imported=time.monotonic()-started
            prefix=base+"/api/v4/projects/scale%2Fsized/repository/"
            print(f"Fixture: {options.commits} commits, {options.branches+1} branches, {options.tags} tags. Import {imported:.3f} s.")
            for endpoint,total in [("branches",options.branches+1),("tags",options.tags),("commits",options.commits)]:
                timings=[]
                for i in range(options.samples):
                    page=[1,max(1,(total+19)//20)][i%2]
                    started=time.monotonic()
                    status,headers,data=v4.request(prefix+endpoint+"?page="+str(page)+"&per_page=20",owner)
                    timings.append((time.monotonic()-started)*1000)
                    assert status==200 and int(headers["X-Total"])==total, (endpoint,status,headers)
                    assert len(json.loads(data))==min(20,total-(page-1)*20)
                p95=sorted(timings)[(95*len(timings)+99)//100-1]
                print(f"{endpoint}, {len(timings)} alternating first/last pages: median {statistics.median(timings):.1f} ms, p95 {p95:.1f} ms.")
            clone=root/"clone"
            smoke.git(native,"clone","--single-branch",base+"/scale/sized.git",str(clone),credentials=owner)
            assert (clone/"history.txt").read_text()==str(options.commits)+"\n"
            assert int(smoke.git(native,"rev-list","--count","HEAD",cwd=clone).stdout)==options.commits
            smoke.git(native,"fsck","--full",cwd=clone)
            print("PASS: ordinary Git clone, full history and fsck")


if __name__=="__main__":
    cli=argparse.ArgumentParser()
    for option,default in [("commits",3000),("branches",2000),("tags",500),("samples",10)]:
        cli.add_argument("--"+option,type=int,default=default)
    opts=cli.parse_args()
    if min(opts.commits,opts.branches,opts.tags,opts.samples)<=0:
        cli.error("positive integer arguments required")
    with tempfile.TemporaryDirectory(prefix="forge-scale-") as tmp:
        exercise(Path(tmp),os.environ.copy(),opts)
