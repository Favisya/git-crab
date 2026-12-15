"""Measure a private Git push opening an MR, the visible MR, and the checked fast-forward acceptance."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time
from uuid import uuid4

import performance
import smoke


def run(args, root):
    base=args.base.rstrip("/")
    api=performance.api_client(base,os.environ["BENCH_TOKEN"])
    credentials=smoke.auth(os.environ["BENCH_USER"],os.environ["BENCH_TOKEN"])
    project=api("POST","/projects",{"name":"mr-bench-"+uuid4().hex[:12],"visibility":"private","merge_method":"ff"})
    assert project["visibility"]=="private"
    scope="/projects/"+str(project["id"])
    assert api("PUT",scope,{"merge_method":"ff"})["merge_method"]=="ff"
    remote=base+"/"+project["path_with_namespace"]+".git"
    work=root/"repo"
    env=os.environ|{"GIT_CONFIG_GLOBAL":"/dev/null","GIT_CONFIG_NOSYSTEM":"1","GIT_TERMINAL_PROMPT":"0",
                    "GIT_AUTHOR_NAME":"Benchmark","GIT_AUTHOR_EMAIL":"bench@example.invalid",
                    "GIT_COMMITTER_NAME":"Benchmark","GIT_COMMITTER_EMAIL":"bench@example.invalid",
                    "GIT_AUTHOR_DATE":"2026-01-01T00:00:00Z","GIT_COMMITTER_DATE":"2026-01-01T00:00:00Z"}
    def git(*args):
        return smoke.git(env,*args,cwd=work,credentials=credentials).stdout.decode().strip()
    work.mkdir()
    git("init","-b","main")
    git("commit","--allow-empty","-m","Base")
    git("push",remote,"HEAD:refs/heads/main")
    samples=[]
    def until(check):
        deadline=time.monotonic()+90
        while time.monotonic()<deadline:
            result=check()
            if result:
                return result
            time.sleep(args.poll_ms/1000)
        raise TimeoutError("merge request did not reach the expected state")
    for i in range(args.warmup+args.samples):
        source="proposal-"+str(i)
        payload=hashlib.shake_256(("merge-push-"+str(i)).encode()).digest(8192)
        (work/"payload.bin").write_bytes(payload)
        git("add","payload.bin")
        git("commit","-m","Proposal "+str(i))
        sha=git("rev-parse","HEAD")
        started=time.perf_counter_ns()
        git("push","-o","merge_request.create","-o","merge_request.target=main",
            "-o","merge_request.title="+source,remote,"HEAD:refs/heads/"+source)
        pushed=time.perf_counter_ns()
        query=scope+"/merge_requests?state=opened&source_branch="+source
        visible=until(lambda:api("GET",query))
        seen=time.perf_counter_ns()
        assert len(visible)==1 and visible[0]["sha"]==sha and visible[0]["title"]==source
        mr=scope+"/merge_requests/"+str(visible[0]["iid"])
        until(lambda:api("GET",mr)["detailed_merge_status"]=="mergeable")
        merge_start=time.perf_counter_ns()
        accepted=api("PUT",mr+"/merge",{"sha":sha,"should_remove_source_branch":False})
        assert accepted["state"] in ("opened","merged")
        until(lambda:api("GET",mr)["state"]=="merged")
        verified=time.perf_counter_ns()
        assert git("ls-remote",remote,"refs/heads/main").split()[0]==sha
        if i>=args.warmup:
            samples.append({"push_ms":(pushed-started)/1e6,"push_to_visible_ms":(seen-started)/1e6,
                            "merge_to_visible_ms":(verified-merge_start)/1e6,"round_trip_ms":(verified-started)/1e6})
    return {"label":args.label,"poll_ms":args.poll_ms,"warmup":args.warmup,"payload_bytes":8192,
            "client_count":1,"samples":samples,"distribution":{k:performance.distribution([row[k] for row in samples]) for k in samples[0]},
            "git":git("--version")}


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True)
    parser.add_argument("--label",required=True)
    parser.add_argument("--samples",type=int,default=12)
    parser.add_argument("--warmup",type=int,default=2)
    parser.add_argument("--poll-ms",type=int,default=75)
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    if args.samples<=0 or args.warmup<0 or args.poll_ms<=0:
        parser.error("Supply positive samples and poll interval and a nonnegative warmup count")
    with tempfile.TemporaryDirectory(prefix="forge-mr-bench-") as tmp:
        report=run(args,Path(tmp))
    args.output.write_text(json.dumps(report,indent=2)+"\n")
    print(json.dumps(report["distribution"]))
