"""Measure a private wiki edit, its immutable page read and the Git fetch on a warm checkout."""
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


def run(args,root):
    api=performance.api_client(args.base.rstrip("/"),os.environ["BENCH_TOKEN"])
    credentials=smoke.auth(os.environ["BENCH_USER"],os.environ["BENCH_TOKEN"])
    project=api("POST","/projects",{"name":"wiki-bench-"+uuid4().hex[:10],"visibility":"private","initialize_with_readme":True})
    assert project["visibility"]=="private"
    wiki="/projects/"+str(project["id"])+"/wikis"
    page=api("POST",wiki,{"title":"Home","content":"warmup\n"})
    assert page["slug"]=="Home"
    ident=page["wiki_page_meta_id"]
    wiki+="/Home"
    url=project["http_url_to_repo"][:-4]+".wiki.git"
    checkout=root/"wiki"
    env=os.environ|{"GIT_CONFIG_NOSYSTEM":"1","GIT_CONFIG_GLOBAL":"/dev/null","GIT_TERMINAL_PROMPT":"0"}
    def git(*argv,cwd=checkout):
        return smoke.git(env,*argv,cwd=cwd,credentials=credentials).stdout
    git("clone","--quiet",url,checkout,cwd=root)
    results=[]
    for i in range(args.warmup+args.samples):
        data=hashlib.shake_256(f"wiki edit {i}".encode()).hexdigest(2048)
        before=time.perf_counter_ns()
        changed=api("PUT",wiki,{"content":data,"message":f"edition {i}"})
        edited=time.perf_counter_ns()
        assert changed["wiki_page_meta_id"]==ident and changed["content"]==data
        git("fetch","--quiet","origin","main")
        fetched=time.perf_counter_ns()
        head=git("rev-parse","FETCH_HEAD").decode().strip()
        assert git("show",head+":Home.md")==data.encode()
        start_read=time.perf_counter_ns()
        version=api("GET",wiki+"?version="+head)
        end_read=time.perf_counter_ns()
        assert version["content"]==data and version["wiki_page_meta_id"]==ident
        if i>=args.warmup:
            results.append({"api_edit_ms":(edited-before)/1e6,"git_fetch_ms":(fetched-edited)/1e6,
                            "edit_and_fetch_ms":(fetched-before)/1e6,"immutable_read_ms":(end_read-start_read)/1e6})
    return {"label":args.label,"warmup":args.warmup,"payload_bytes":4096,"clients":1,"samples":results,
            "distribution":{k:performance.distribution([row[k] for row in results]) for k in results[0]},
            "git":git("--version").decode().strip()}


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True)
    parser.add_argument("--label",required=True)
    parser.add_argument("--samples",type=int,default=12)
    parser.add_argument("--warmup",type=int,default=2)
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    if args.samples<1 or args.warmup<0:parser.error("positive sample count and nonnegative warmup required")
    with tempfile.TemporaryDirectory(prefix="forge-wiki-bench-") as tmp:
        result=run(args,Path(tmp))
    args.output.write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps(result["distribution"]))
