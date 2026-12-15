"""Assert owner-only issue deletion, conditional requests, dependent cleanup and the browser confirmation."""
import argparse
import json
import os
from pathlib import Path
import secrets
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke


def verify(base,owner,maintainer,browser,role_name):
    def call(path,method="GET",payload=None,token=owner,status=200):
        c,data=smoke.api(base,"/api/v4"+path,"Bearer "+token if token else None,method,payload)
        assert c==status,(method,path,c,status)
        return json.loads(data) if data else None
    suffix=secrets.token_hex(5)
    project=call("/projects","POST",{"name":"deletion-"+suffix,"visibility":"private"},status=201)
    path="/projects/"+str(project["id"])
    other=call("/user",token=maintainer)
    call(path+"/members","POST",{"user_id":other["id"],"access_level":40},status=201)
    def issue(title,writer=owner):
        return call(path+"/issues","POST",{"title":title},token=writer,status=201)
    def target(issue):return path+"/issues/"+str(issue["iid"])
    i=issue("Owner issue");j=issue("Survives")
    authored=issue("My own issue",maintainer)
    call(target(authored),"DELETE",token=maintainer,status=204)
    call(target(i)+"/links","POST",{"target_project_id":project["id"],"target_issue_iid":j["iid"]},status=201)
    call(target(i)+"/notes","POST",{"body":"Example"},status=201)
    call(target(i)+"/award_emoji","POST",{"name":"thumbsup"},status=201)
    call(target(i),"DELETE",token=maintainer,status=403)
    from urllib.request import Request,urlopen
    from urllib.error import HTTPError
    def conditional(date, expected):
        req=Request(base+"/api/v4"+target(i),method="DELETE",headers={"PRIVATE-TOKEN":owner,"If-Unmodified-Since":date})
        try:
            with urlopen(req,timeout=10) as res:code=res.status
        except HTTPError as err:code=err.code
        assert code==expected,(code,expected)
    conditional("Sat, 01 Jan 2000 00:00:00 GMT",412)
    assert call(target(i))["id"]==i["id"]
    if browser:
        with sync_playwright() as p:
            chromium=p.chromium.launch(executable_path=os.environ["CHROMIUM"])
            for user,token,can_delete in [(other["username"],maintainer,False),(role_name,owner,True)]:
                sess=chromium.new_context(http_credentials={"username":user,"password":token},locale="en-US")
                page=sess.new_page()
                page.goto(base+"/"+project["path_with_namespace"]+"/-/work_items/"+str(i["iid"]))
                page.get_by_test_id("work-item-actions-dropdown").click()
                if can_delete:
                    page.get_by_test_id("delete-action").click()
                    dlg=page.get_by_test_id("work-item-confirm-delete")
                    expect(dlg).to_be_visible()
                    dlg.get_by_role("button",name="Cancel").click()
                    expect(dlg).not_to_be_visible()
                    assert call(target(i))["id"]==i["id"]
                    page.get_by_test_id("work-item-actions-dropdown").click()
                    page.get_by_test_id("delete-action").click()
                    dlg.get_by_role("button",name="Delete issue").click()
                    page.wait_for_url("**/-/work_items*")
                    expect(page.locator("#issue-list")).not_to_contain_text(i["title"])
                else:expect(page.get_by_test_id("delete-action")).not_to_be_visible()
                sess.close()
            chromium.close()
    else:conditional("Fri, 01 Jan 2100 00:00:00 GMT",204)
    call(target(i),status=404)
    call(target(i),"DELETE",status=404)
    assert call(target(j)+"/links")==[]
    assert issue("Next issue")["iid"]>j["iid"]

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--base")
    p.add_argument("--browser",action="store_true")
    args=p.parse_args()
    if args.base:
        verify(args.base,os.environ["GLOBAL_ISSUES_OWNER_TOKEN"],os.environ["GLOBAL_ISSUES_READER_TOKEN"],False,None)
    else:
        with tempfile.TemporaryDirectory(prefix="forge-deletion-") as d:
            root=Path(d);env=os.environ.copy()
            with smoke.cluster(root,env) as pg:
                env["DATABASE_URL"]=pg
                tokens=[smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ("owner","maintainer")]
                with smoke.application(root,env) as base:verify(base,*tokens,args.browser,"owner")
    print("PASS: owner deletion/maintainer denial, conditional delete, detached links and monotonic IIDs"+
          (", browser cancel and confirm" if args.browser and not args.base else ""))
