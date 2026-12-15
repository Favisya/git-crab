"""Validate a seeded project wiki search with the original GitLab v4 wiki_blobs schema."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.parse import urlencode
from uuid import uuid4

from run import HERE,PIN,api,git,server,smoke


def exercise(root,env,base,token,upstream):
    status,project=api(base,token,"/projects","POST",{"name":"search-"+uuid4().hex[:10],"visibility":"public","initialize_with_readme":True})
    assert status==201
    resource="/projects/"+str(project["id"])
    docs={"Focus Doc":"plain content\n","Guide/Notes":"one\ntwo\nthree\nFOCUS\nfive\nsix\nseven\n","Distant":"focus one\n"+"row\n"*15+"focus two\n"}
    for name,body in docs.items():
        assert api(base,token,resource+"/wikis","POST",{"title":name,"content":body})[0]==201
    route=resource+"/search?"+urlencode({"scope":"wiki_blobs","search":"fOcUs"})
    status,matches=api(base,token,route)
    assert status==200
    assert [m["path"] for m in matches]==["Focus-Doc.md","Distant.md","Distant.md","Guide/Notes.md"]
    assert [m["startline"] for m in matches]==[1,1,15,2]
    assert matches[0]["id"]==hashlib.sha1(b"blob 14\0plain content\n").hexdigest()
    assert matches[1]["data"]=="focus one\nrow\nrow\n" and matches[2]["data"]=="row\nrow\nfocus two\n"
    assert matches[3]["data"]=="two\nthree\nFOCUS\nfive\nsix\n"
    assert all(m["id"] is None for m in matches[1:])
    assert all(m["ref"]=="main" and m["project_id"]==project["id"] for m in matches)
    schema="public_api/v4/wiki_blobs.json"
    upstream=upstream.resolve()
    folder=upstream/"spec/fixtures/api/schemas"
    assert git(upstream,"rev-parse","HEAD")==PIN and not git(upstream,"diff","HEAD","--",folder)
    entries=[{"route":"/projects/:id/search?scope=wiki_blobs","schema":schema,"http":200,"body":matches}]
    result=subprocess.run([env.get("RUBY","ruby"),str(HERE/"schemas.rb"),str(folder)],input=json.dumps(entries),
                          text=True,capture_output=True,check=True,env=env)
    checked=json.loads(result.stdout)
    assert checked[0]["errors"]==[],checked
    assert api(base,token,route.replace("/search?","/-/search?"))==(200,matches)
    assert api(base,token,route+"&page=2&per_page=2")[1]==matches[2:]
    assert api(base,token,route+"&ref=absent")[1]==[]
    assert smoke.api(base,"/api/v4"+route)[0]==401
    assert api(base,token,resource,"PUT",{"wiki_access_level":"disabled"})[0]==200
    assert api(base,token,route)==(200,[])
    print("PASS: seeded filename SHA and two disjoint case-insensitive text hits, two lines of context, pagination, unknown ref, authenticated search and disabled wiki")
    return checked


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream",type=Path)
    parser.add_argument("--base")
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-wiki-search-") as tmp:
        root=Path(tmp);env=os.environ.copy()
        with server(root,env,args.base) as (base,_,token):
            checks=exercise(root,env,base,token,args.upstream)
        args.output.write_text(json.dumps({"upstream":PIN,"checks":checks},indent=2)+"\n")
