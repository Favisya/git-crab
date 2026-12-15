"""Upload a binary image through the CE wiki API, read it from Git and its project URL."""
import argparse
import base64
import json
import os
from pathlib import Path
import tempfile
from uuid import uuid4

from run import api,server,smoke


def exercise(root,env,base,user,token):
    status,project=api(base,token,"/projects","POST",{"name":"wiki-upload-"+uuid4().hex[:10],"visibility":"private","initialize_with_readme":True})
    assert status==201
    wiki="/projects/"+str(project["id"])+"/wikis"
    image=base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/p9sAAAAASUVORK5CYII=")
    status,_=api(base,token,wiki,"POST",{"title":"Home","content":"Image library"})
    assert status==201
    upload=root/"testfile.png"
    upload.write_bytes(image)
    def attach():
        # A temporary curl config keeps credentials out of command arguments.
        config=root/"auth"
        config.write_text('header = "PRIVATE-TOKEN: '+token+'"\n')
        response=smoke.run("curl","--silent","--show-error","--config",config,"--form","file=@"+str(upload),
                           "--form","branch=main","--write-out","\n%{http_code}",base+"/api/v4"+wiki+"/attachments",env=env)
        data,code=response.stdout.rsplit(b"\n",1)
        assert code==b"201",code
        return json.loads(data)
    doc=attach()
    path=doc["file_path"]
    assert doc["branch"]=="main" and doc["file_name"]=="testfile.png"
    assert path.startswith("uploads/") and path.endswith("/testfile.png")
    assert doc["link"]=={"url":path,"markdown":"![testfile]("+path+")"}
    assert api(base,token,wiki+"/Home","PUT",{"content":"# Image\n"+doc["link"]["markdown"]})[0]==200
    checkout=root/"wiki"
    smoke.git(env,"clone",project["http_url_to_repo"][:-4]+".wiki.git",checkout,credentials=smoke.auth(user,token))
    assert (checkout/path).read_bytes()==image
    assert path in (checkout/"Home.md").read_text()
    assert [p["slug"] for p in api(base,token,wiki)[1]]==["Home"]
    print("PASS: multipart PNG attachment, CE response and Markdown, exact image bytes in a private wiki clone and page content")
    return project,path,image


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("--base");args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-wiki-attachment-") as tmp:
        root=Path(tmp);env=os.environ.copy()
        with server(root,env,args.base) as (base,user,token):
            project,path,image=exercise(root,env,base,user,token)
            if not args.base:
                from urllib import request
                url=base+"/"+project["path_with_namespace"]+"/-/wikis/"+path
                with request.urlopen(request.Request(url,headers={"PRIVATE-TOKEN":token}),timeout=10) as response:
                    assert response.status==200 and response.read()==image
                    assert response.headers["Content-Type"]=="image/png" and response.headers["X-Content-Type-Options"]=="nosniff"
                assert smoke.api(base,url[len(base):])[0] in (401,404)
                assert api(base,token,"/projects/"+str(project["id"]),"PUT",{"wiki_access_level":"disabled"})[0]==200
                assert smoke.api(base,url[len(base):],smoke.auth(user,token))[0]==403
                print("PASS: authenticated inline PNG bytes, private anonymous denial and revoked wiki access")
