"""Measure verified generic-package PUT and GET over persistent HTTP connections."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import json
import os
from pathlib import Path
import random
import threading
import time
from urllib.parse import urlsplit
from uuid import uuid4

import performance


def run(args):
    origin=urlsplit(args.base)
    token=os.environ["BENCH_TOKEN"]
    api=performance.api_client(args.base,token)
    project=api("POST","/projects",{"name":"registry-perf-"+uuid4().hex[:12],"visibility":"private"})
    assert project["visibility"]=="private"
    root=f"/api/v4/projects/{project['id']}/packages/generic/benchmark/1"
    payload=random.Random(1962).randbytes(args.bytes)
    sha=hashlib.sha256(payload).hexdigest()
    local=threading.local()
    def transfer(method,path):
        if not hasattr(local,"connection"):
            client=http.client.HTTPSConnection if origin.scheme=="https" else http.client.HTTPConnection
            local.connection=client(origin.hostname,origin.port,timeout=30)
        headers={"PRIVATE-TOKEN":token}
        if method=="PUT":
            headers["Content-Type"]="application/octet-stream"
        start=time.perf_counter_ns()
        local.connection.request(method,path,body=payload if method=="PUT" else None,headers=headers)
        response=local.connection.getresponse()
        content=response.read()
        elapsed=(time.perf_counter_ns()-start)/1e6
        if method=="PUT":
            assert response.status==201 and json.loads(content)["message"]=="201 Created"
        else:
            assert response.status==200 and content==payload and response.getheader("X-Checksum-Sha256")==sha
        return elapsed

    samples={}
    for concurrency in args.workers:
        with ThreadPoolExecutor(concurrency) as pool:
            # Synchronize the first task on each worker to warm every client connection.
            gate=threading.Barrier(concurrency,timeout=20)
            def warm(worker):
                gate.wait()
                path=f"{root}/warm-{concurrency}-{worker}.bin"
                transfer("PUT",path)
                transfer("GET",path)
            list(pool.map(warm,range(concurrency)))
            files=[f"{root}/file-{concurrency}-{i}.bin" for i in range(args.samples)]
            samples[str(concurrency)]={}
            for method in ("PUT","GET"):
                start=time.perf_counter()
                times=list(pool.map(lambda path:transfer(method,path),files))
                duration=time.perf_counter()-start
                samples[str(concurrency)][method]=dict(performance.distribution(times),samples_ms=[round(t,3) for t in times],
                    elapsed_s=round(duration,4),mib_per_second=round(args.bytes*len(files)/1048576/duration,3))
    expected=sum(args.samples+n for n in args.workers)
    rows=api("GET",f"/projects/{project['id']}/packages?package_name=benchmark")
    assert len(rows)==1
    files=api("GET",f"/projects/{project['id']}/packages/{rows[0]['id']}/package_files?per_page=100")
    assert len(files)==expected and all(f["file_sha256"]==sha and f["size"]==args.bytes for f in files)
    result=dict(label=args.label,bytes=args.bytes,sha256=sha,project_id=project["id"],file_count=expected,
                verified=True,workers=args.workers,per_method_per_concurrency=args.samples,results=samples)
    args.output.write_text(json.dumps(result,indent=2)+"\n")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True)
    parser.add_argument("--label",required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--bytes",type=int,default=262144)
    parser.add_argument("--samples",type=int,default=24)
    parser.add_argument("--workers",nargs="+",type=int,default=[1,4])
    args=parser.parse_args()
    if not (1<=args.bytes<=16777216 and args.samples>0 and all(1<=n<=32 for n in args.workers) and
            len(set(args.workers))==len(args.workers) and sum(args.samples+n for n in args.workers)<=100):
        parser.error("Choose positive file sizes up to 16 MiB and at most 100 files per project.")
    run(args)
