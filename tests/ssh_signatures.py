"""Verify ordinary Git SSH signatures against local keys and the claimed committer."""
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.parse
import gitlab
from playwright.sync_api import expect, sync_playwright
import smoke
import work_item_session


def exercise(root):
    live,restored=root/"live",root/"restored"
    live.mkdir()
    restored.mkdir()
    env=os.environ|{"GIT_AUTHOR_NAME":"Contributor","GIT_AUTHOR_EMAIL":"external@example.invalid",
                    "GIT_COMMITTER_NAME":"Owner","GIT_COMMITTER_EMAIL":"owner@forge.invalid",
                    "GIT_CONFIG_GLOBAL":"/dev/null"}
    private=root/"signer"
    smoke.run("ssh-keygen","-q","-t","ed25519","-f",private,"-N","","-C","hidden-comment",env=env)
    public=private.with_suffix(".pub").read_text()
    with smoke.cluster(live,env) as db:
        env["DATABASE_URL"]=db
        tokens={u:smoke.run(smoke.BINARY,"create-user",u,env=env).stdout.decode().strip() for u in ["owner","outsider"]}
        password=work_item_session.password(env,"owner")
        auth={u:smoke.auth(u,t) for u,t in tokens.items()}
        with smoke.application(live,env) as base:
            gl=gitlab.Gitlab(base,private_token=tokens["owner"])
            gl.auth()
            project=gl.projects.create({"name":"signed","initialize_with_readme":True})
            clone=root/"clone"
            smoke.git(env,"clone",project.http_url_to_repo,clone,credentials=auth["owner"])
            def git(*args):
                return smoke.git(env,*args,cwd=clone,credentials=auth["owner"]).stdout.decode().strip()
            git("config","gpg.format","ssh")
            git("config","user.signingkey",str(private))
            git("switch","-c","feature/review")
            git("commit","-S","--allow-empty","-m","Signed revision")
            signed=git("rev-parse","HEAD")
            git("push","origin","HEAD")
            route=f"/api/v4/projects/{project.id}/repository/commits/"
            def code(ref,actor="owner"):
                return smoke.api(base,route+urllib.parse.quote(ref,safe="")+"/signature",auth[actor])[0]
            def signature(ref):
                return project.commits.get(ref).signature()
            assert code("main")==404 and code(signed,"outsider")==404
            assert signature(signed)["verification_status"]=="unknown_key"
            key=gl.user.keys.create({"title":"Login","key":public,"usage_type":"auth"})
            assert signature(signed)["verification_status"]=="unknown_key"
            key.delete()
            key=gl.user.keys.create({"title":"Code signing","key":public,"usage_type":"signing"})
            for ref in [signed,"feature/review"]:
                assert code(ref)==200
            sig=signature(signed)
            assert sig["signature_type"]=="SSH" and sig["verification_status"]=="verified"
            assert sig["key"]["id"]==key.id and "hidden-comment" not in sig["key"]["key"]
            assert "last_used_at" not in sig["key"] and sig["commit_source"]=="git"
            with sync_playwright() as p:
                browser=p.chromium.launch(executable_path=os.environ["CHROMIUM"])
                page=browser.new_page()
                work_item_session.sign_in(page,base,"owner",password)
                history=page.goto(project.web_url+"/-/commits/feature/review?ref_type=heads")
                assert history.status==200
                signed_row=page.get_by_test_id("commit-row").filter(has_text="Signed revision")
                signed_row.get_by_test_id("verify-commit-signature").click()
                expect(signed_row.get_by_test_id("commit-signature-result")).to_have_text("Verified SSH signature · Code signing")
                browser.close()
            alt=env|{"GIT_COMMITTER_EMAIL":"someone@example.invalid"}
            smoke.git(alt,"commit","--allow-empty","-S","-m","Another identity",cwd=clone)
            other=git("rev-parse","HEAD")
            git("push","origin","HEAD")
            assert signature(other)["verification_status"]=="other_user"
            # Reusing a valid signature on a changed message must not authenticate the changed object.
            raw=smoke.git(env,"cat-file","commit",signed,cwd=clone).stdout
            changed=subprocess.run(["git","hash-object","-t","commit","-w","--stdin"],input=raw+b"amend\n",check=True,
                                   env=env,cwd=clone,capture_output=True).stdout.decode().strip()
            git("push","origin",changed+":refs/heads/edited")
            assert signature(changed)["verification_status"]=="unverified"
            git("tag","reviewed",signed)
            git("push","origin","refs/tags/reviewed")
            assert code("reviewed")==200
            key.delete()
            assert signature(signed)["verification_status"]=="unknown_key"
            gl.user.keys.create({"title":"Re-registered key","key":public,"usage_type":"auth_and_signing"})
            assert signature(signed)["verification_status"]=="verified"
        smoke.run(smoke.BINARY,"backup","--repos",live/"repos","--destination",root/"backup",env=env)
    with smoke.cluster(restored,env) as db:
        env["DATABASE_URL"]=db
        smoke.run(smoke.BINARY,"restore","--repos",restored/"repos","--source",root/"backup",env=env)
        with smoke.application(restored,env) as base:
            project=gitlab.Gitlab(base,private_token=tokens["owner"]).projects.get("owner/signed")
            assert project.commits.get(signed).signature()["verification_status"]=="verified"
            assert project.commits.get(changed).signature()["verification_status"]=="unverified"
    print("PASS: signed Git commits, canonical committer, byte-exact verification, changed payload, signing scope and revocation, private ACL, branch and tag routes, python-gitlab and backup restore")


if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="forge-signed-") as d:
        exercise(Path(d))
