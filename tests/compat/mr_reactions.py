"""Compare persisted MR emoji contracts, concurrent duplicate votes and the 30-per-user limit."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile
import uuid

from run import server, smoke


def check(base, token, namespace):
    def call(path, method="GET", payload=None, expected=200):
        status, raw = smoke.api(base, "/api/v4"+path, "Bearer "+token, method, payload)
        assert status==expected,(path,method,status,raw[:120])
        return json.loads(raw) if raw else None

    params={"name":"mr-reactions-"+uuid.uuid4().hex[:9],"initialize_with_readme":True,"visibility":"private"}
    if namespace:
        params["namespace_id"]=call("/groups/"+namespace)["id"]
    project=call("/projects","POST",params,201)
    scope="/projects/"+str(project["id"])
    main=project["default_branch"]
    call(scope+"/repository/commits","POST",{
        "branch":"review","start_branch":main,"commit_message":"Test emoji reactions",
        "actions":[{"action":"create","file_path":"notes.md","content":"Review\n"}]},201)
    mr=call(scope+"/merge_requests","POST",{"title":"Review reactions","source_branch":"review","target_branch":main},201)
    path=scope+"/merge_requests/"+str(mr["iid"])+"/award_emoji"
    with ThreadPoolExecutor(max_workers=4) as pool:
        results=list(pool.map(lambda _:smoke.api(base,"/api/v4"+path,"Bearer "+token,"POST",{"name":"heart"}),range(4)))
    assert sorted(status for status,_ in results)==[201,404,404,404],[(s,raw[:70]) for s,raw in results]
    present=call(path)
    assert len(present)==1
    heart=present[0]
    assert heart["name"]=="heart" and heart["awardable_type"]=="MergeRequest" and heart["awardable_id"]==mr["id"]
    assert call(path+"/"+str(heart["id"]))["name"]=="heart"
    aliases=call(path,"POST",{"name":"+1"},201)
    assert aliases["name"]=="thumbsup"
    call(path,"POST",{"name":"thumbsup"},404)
    call(path,"POST",{"name":"not-a-valid-emoji-in-this-release"},404)
    names=list(json.loads((Path(__file__).resolve().parents[2]/"web/review-assets/emoji.json").read_text())["glyphs"])
    for name in names[:28]:
        call(path,"POST",{"name":name},201)
    call(path,"POST",{"name":names[28]},404)
    call(path+"/"+str(heart["id"]),"DELETE",expected=204)
    call(path+"/"+str(heart["id"]),expected=404)
    call(path,"POST",{"name":names[28]},201)
    assert len(call(path+"?per_page=100"))==30
    assert len(call(path+"?per_page=5&page=2"))==5
    print("PASS: real merge request emoji, aliases, persistence, scoped IDs, paginated awards, duplicate race, deletion and enforced cap")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    parser.add_argument("--group",default="")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-mr-awards-") as tmp:
        root=Path(tmp)
        if args.base:
            check(args.base,os.environ["GITLAB_QA_ACCESS_TOKEN"],args.group)
        else:
            env=os.environ.copy()
            with server(root,env,None) as (base,user,token):
                check(base,token,"")
