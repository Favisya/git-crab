"""Exercise asset and milestone transactions with real SDK, local HTTP, a browser and restore."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import tempfile
from urllib.parse import quote
import gitlab
from playwright.sync_api import expect, sync_playwright
import requests
import smoke
from work_item_session import password, sign_in


def exercise(root):
    live,restore=root/"live",root/"restore"
    live.mkdir();restore.mkdir()
    env=os.environ.copy()
    with smoke.cluster(live,env) as dsn:
        env["DATABASE_URL"]=dsn
        tokens={n:smoke.run(smoke.BINARY,"create-user",n,env=env).stdout.decode().strip()
                for n in ["owner","writer","reader","outside"]}
        owner_password=password(env,"owner")
        writer_password=password(env,"writer")
        with smoke.application(live,env) as base:
            clients={n:gitlab.Gitlab(base,private_token=t) for n,t in tokens.items()}
            p=clients["owner"].projects.create({"name":"assets","initialize_with_readme":True})
            for name,level in [("writer",30),("reader",20)]:
                clients[name].auth()
                p.members.create({"user_id":clients[name].user.id,"access_level":level})
            other=clients["owner"].projects.create({"name":"unrelated","initialize_with_readme":True})
            foreign=other.milestones.create({"title":"Foreign"})
            first=p.milestones.create({"title":"Candidate"})
            second=p.milestones.create({"title":"Stable"})
            root_url=f"{base}/api/v4/projects/{p.id}/releases"
            def req(method,suffix="",data=None,actor="owner"):
                return requests.request(method,root_url+suffix,headers={"PRIVATE-TOKEN":tokens[actor]},json=data,
                                        timeout=8,allow_redirects=False)
            def link(name,url,kind="other",path=None):
                obj={"name":name,"url":url,"link_type":kind}
                if path:obj["direct_asset_path"]=path
                return obj
            archive=f"{base}/api/v4/projects/{p.id}/repository/archive.zip"
            wrong=req("POST",data={"tag_name":"absent","ref":"main","milestone_ids":[foreign.id]})
            assert wrong.status_code==400 and not any(t.name=="absent" for t in p.tags.list())
            assert req("POST",data={"tag_name":"invalid","ref":"main","assets":{"links":[link("x",archive),link("x",archive)]}}).status_code==400
            tag="stable/one";encoded="/"+quote(tag,safe="")
            p.protectedtags.create({"name":"stable/*","create_access_level":40})
            rel=p.releases.create({"tag_name":tag,"ref":"main","milestones":["Candidate"],"assets":{"links":[link("Archive",archive,"package","/bin/build.zip")]}})
            assert rel.assets["count"]==5 and rel.milestones[0]["id"]==first.id
            created=rel.assets["links"][0]
            assert req("GET",encoded+"/assets/links",actor="reader").json()==[created]
            assert req("GET",encoded+"/assets/links",actor="outside").status_code==404
            standalone=encoded+"/assets/links"
            for u in ["reader","writer"]:
                assert req("POST",standalone,link("Docs","https://example.invalid/doc"),u).status_code==403
            assert req("POST",standalone,link("Other",archive)).status_code==400
            assert req("POST",standalone,link("Other","https://example.invalid/doc",path="/bin/build.zip")).status_code==400
            assert req("POST",standalone,link("Bad","file:///no")).status_code==400
            assert req("POST",standalone,link("Bad","https://example.invalid/2",path="/a/../b")).status_code==400
            response=req("GET",encoded+"/downloads/bin/build.zip")
            assert response.status_code==302 and response.headers["Location"]==archive
            latest=req("GET","/permalink/latest/downloads/bin/build.zip")
            assert latest.status_code==302
            assert latest.headers["Location"]==f"/api/v4/projects/{p.id}/releases{encoded}/downloads/bin/build.zip"
            assert req("GET",encoded+"/downloads/bin/build.zip",actor="outside").status_code==404
            ext=req("POST",standalone,link("External","https://example.invalid/manual","runbook","/manual/index.html")).json()
            external_latest=req("GET","/permalink/latest/downloads/manual/index.html")
            assert external_latest.status_code==302
            assert external_latest.headers["Location"]==f"/api/v4/projects/{p.id}/releases{encoded}/downloads/manual/index.html"
            out=req("GET",encoded+"/downloads/manual/index.html")
            assert out.status_code==300 and "Location" not in out.headers and out.json()["url"]==ext["url"]
            assert ext["direct_asset_url"]==f"{p.web_url}/-/releases{encoded}/downloads/manual/index.html"
            basic=requests.get(root_url+encoded+"/downloads/manual/index.html",auth=("reader",tokens["reader"]),allow_redirects=False,timeout=5)
            assert basic.status_code==302 and basic.headers["Location"]==ext["url"]
            assert req("PUT",encoded,{"milestone_ids":[second.id]}).json()["milestones"][0]["title"]=="Stable"
            assert req("PUT",encoded,{"name":"Changed?","milestones":["missing"]}).status_code==400
            assert p.releases.get(tag).name==tag
            assert p.releases.list(get_all=True)[0].assets["count"]==6
            # Each release owns its links. A numeric link ID cannot cross tags.
            p.releases.create({"tag_name":"plain","ref":"main","released_at":"2020-01-01T00:00:00Z"})
            assert req("GET","/plain/assets/links/"+str(created["id"])).status_code==404
            mgr=p.releases.get("plain").links
            asset=mgr.create(link("SDK","https://example.invalid/sdk"))
            asset.name="Updated SDK";asset.save()
            assert mgr.get(asset.id).name=="Updated SDK"
            asset.delete();assert mgr.list(get_all=True)==[]
            with ThreadPoolExecutor(max_workers=2) as pool:
                def race(_):return req("POST","/plain/assets/links",link("same",archive),"writer").status_code
                assert sorted(pool.map(race,range(2)))==[201,400]
            assert req("PUT",standalone+"/"+str(ext["id"]),{"direct_asset_path":None}).json()["direct_asset_url"]==ext["url"]
            assert req("GET",encoded+"/downloads/manual/index.html").status_code==404
            resp=req("GET",standalone+"?per_page=1")
            assert resp.headers["X-Total"]=="2" and len(resp.json())==1
            with sync_playwright() as pw:
                browser=pw.chromium.launch(executable_path=os.environ["CHROMIUM"])
                restricted=browser.new_page()
                sign_in(restricted,base,"writer",writer_password)
                assert restricted.goto(rel._links["self"]+"/edit").status==404
                assert restricted.goto(rel._links["self"].replace("%2F","/")+"/edit").status==404
                assert restricted.goto(p.web_url+"/-/releases/plain/edit").status==200
                restricted.close()
                page=browser.new_page()
                sign_in(page,base,"owner",owner_password)
                index=p.web_url+"/-/releases"
                page.goto(index)
                page.locator("#release-new-link").click()
                expect(page).to_have_url(index+"/new")
                p.tags.create({"tag_name":"browser/existing","ref":"main"})
                page.goto(index+"/new?tag_name=browser%2Fexisting")
                form=page.locator("#release-create-form")
                expect(form.get_by_label("Release tag")).to_have_value("browser/existing")
                expect(form.get_by_role("link",name="Cancel")).to_have_attribute("href",f"/{p.path_with_namespace}/-/releases")
                form.get_by_label("Release title").fill("Browser release")
                form.get_by_role("button",name="Create release").click()
                expect(page).to_have_url(index+"/browser%2Fexisting")
                expect(page.locator("#release-title")).to_have_text("Browser release")
                assert p.releases.get("browser/existing").name=="Browser release"
                page.goto(rel._links["self"])
                page.locator("#release-milestones").get_by_role("link",name="Stable").wait_for()
                page.locator("#release-asset-editor summary").click()
                form=page.locator("#asset-form")
                form.get_by_label("Link name").fill("Manual")
                form.get_by_label("File URL").fill("https://example.invalid/browser")
                form.get_by_role("button",name="Add link").click()
                row=page.locator("#release-assets li",has_text="Manual")
                row.get_by_role("button",name="Edit").click()
                form.get_by_label("Link name").fill("Handbook")
                form.get_by_role("button",name="Save link").click()
                row=page.locator("#release-assets li",has_text="Handbook")
                row.locator("summary").click()
                row.get_by_role("button",name="Confirm deletion").click()
                expect(page.locator("#release-assets li")).to_have_count(2)
                page.locator("#release-edit-link").click()
                expect(page).to_have_url(rel._links["self"]+"/edit")
                expect(page.locator("#release-edit-cancel")).to_have_attribute("href",f"/{p.path_with_namespace}/-/releases#stable/one")
                page.locator("#release-edit-form select").select_option(str(first.id))
                page.get_by_role("button",name="Save release").click()
                expect(page).to_have_url(rel._links["self"])
                page.locator("#release-milestones").get_by_role("link",name="Candidate").wait_for()
                browser.close()
            assert [r["id"] for r in p.releases.get(tag).milestones]==[first.id]
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restore,env) as dsn:
        env["DATABASE_URL"]=dsn
        smoke.run(smoke.BINARY,"restore","--repos",restore/"repos","--source",root/"backup",env=env)
        with smoke.application(restore,env) as base:
            p=gitlab.Gitlab(base,private_token=tokens["owner"]).projects.get("owner/assets")
            rel=p.releases.get(tag)
            assert rel.assets["count"]==6 and [m["id"] for m in rel.milestones]==[first.id]
            p.milestones.delete(first.id)
            assert "milestones" not in p.releases.get(tag).attributes
            p.releases.delete(tag)
            assert p.releases.create({"tag_name":tag}).assets["links"]==[]
    print("PASS: release assets and project milestones, protected tag permissions, SDK and browser changes, private downloads, credential-safe external links, atomic conflict and cascade, restore")

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-assets-") as d:
        exercise(Path(d))
