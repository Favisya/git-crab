"""Exercise native git-lfs locking clients and the server-side Git ref checks."""
import concurrent.futures
import json

import smoke


def check(root, env, base, owner, guest, outside, owner_env, guest_env, ssh_owner, ssh_guest, request):
    assert smoke.api(base,"/api/projects",owner,"POST",{"name":"locks"})[0] == 201
    member = "/api/projects/alice/locks/members/guest"
    assert smoke.api(base,member,owner,"PUT",{"role":"writer"})[0] == 204
    remote=base+"/alice/locks.git"
    ssh=smoke.ssh_url(root).replace("demo.git","locks.git")
    endpoint=remote+"/info/lfs/locks"
    work=root/"lock-work"
    def git(ctx,*cmd,check=True):
        return smoke.git(ctx,*cmd,cwd=work,check=check)
    smoke.git(env,"init","-b","main",str(work))
    git(env,"lfs","install","--local")
    path="art/Модель 01.txt"
    target=work/path
    target.parent.mkdir()
    target.write_text("base\n")
    git(env,"add",".")
    git(env,"commit","-m","Base")
    git(env,"remote","add","origin",remote)
    git(env,"remote","add","ssh-origin",ssh)
    git(owner_env,"push","origin","main","HEAD:refs/heads/review-base")
    first=git(env,"rev-parse","HEAD").stdout.decode().strip()
    target.write_text("incoming\n")
    git(env,"commit","-am","Proposed change")
    git(owner_env,"push","origin","HEAD:refs/heads/review-work")
    mr="/api/v4/projects/alice%2Flocks/merge_requests"
    status,raw=smoke.api(base,mr,owner,"POST",{"title":"Change a locked file","source_branch":"review-work","target_branch":"review-base"})
    assert status==201
    merge=mr+"/"+str(json.loads(raw)["iid"])+"/merge"
    locked, = json.loads(git(ssh_guest,"lfs","lock","--json","--remote=ssh-origin",path).stdout)
    assert locked["path"]==path and locked["owner"]["name"]=="guest"
    lock_id=locked["id"]
    assert request(endpoint,outside)[0]==404
    status,_,body=request(endpoint,owner,"POST",{"path":path})
    assert status==409 and json.loads(body)["lock"]["id"]==lock_id,(status,body)
    assert json.loads(request(endpoint+"/verify",guest,"POST",{})[2])["ours"][0]["id"]==lock_id
    assert json.loads(request(endpoint+"/verify",owner,"POST",{})[2])["theirs"][0]["id"]==lock_id
    assert json.loads(git(owner_env,"lfs","locks","--json","--path="+path).stdout)[0]["id"]==lock_id
    assert smoke.api(base,merge,owner,"PUT",{})[0]==409
    assert request(endpoint+"/"+lock_id+"/unlock",owner,"POST",{})[0]==403
    # Ordinary ref operations still check locks when the client has no pre-push hook.
    for ctx,name in [(owner_env,"origin"),(ssh_owner,"ssh-origin")]:
        pushed=git(ctx,"-c","core.hooksPath=/dev/null","push",name,"HEAD:main",check=False)
        assert pushed.returncode and b"locked in Git LFS" in pushed.stderr,pushed.stderr[-500:]
        assert git(ctx,"ls-remote",name,"refs/heads/main").stdout.decode().split()[0]==first
    # A new branch introducing a change and then reverting it has no net diff.
    git(env,"checkout","-B","round-trip",first)
    target.write_text("temporary\n")
    git(env,"commit","-am","Temporary edit")
    target.write_text("base\n")
    git(env,"commit","-am","Revert edit")
    pushed=git(owner_env,"-c","core.hooksPath=/dev/null","push","origin","round-trip",check=False)
    assert pushed.returncode and b"locked in Git LFS" in pushed.stderr
    git(env,"checkout","-B","unrelated",first)
    (work/"other.txt").write_text("unrelated\n")
    git(env,"add","other.txt")
    git(env,"commit","-m","Independent file")
    git(owner_env,"push","origin","unrelated")
    git(ssh_guest,"lfs","unlock","--remote=ssh-origin","--id",lock_id)
    assert smoke.api(base,merge,owner,"PUT",{})[0]==200

    def acquire(_):
        return request(endpoint,owner,"POST",{"path":"shared.dat"})[0]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        assert sorted(pool.map(acquire,range(4)))==[201,409,409,409]
    held=json.loads(request(endpoint+"?path=shared.dat",owner)[2])["locks"][0]
    assert request(endpoint+"/"+held["id"]+"/unlock",guest,"POST",{"force":True})[0]==403
    owned=json.loads(request(endpoint,guest,"POST",{"path":"second.dat"})[2])["lock"]
    first_page=json.loads(request(endpoint+"?limit=1",owner)[2])
    second=json.loads(request(endpoint+"?limit=1&cursor="+first_page["next_cursor"],owner)[2])
    assert first_page["locks"][0]["id"]==held["id"] and second["locks"][0]["id"]==owned["id"]
    assert request(endpoint+"/"+owned["id"]+"/unlock",owner,"POST",{"force":True})[0]==200
    assert smoke.api(base,member,owner,"PUT",{"role":"reader"})[0]==204
    assert request(endpoint,guest)[0]==200 and request(endpoint,guest,"POST",{"path":"denied"})[0]==403
    print("PASS: git-lfs lock/locks/unlock over SSH and HTTP, owner force, paging, read ACL, concurrent collision, Git push and MR enforcement")
    return held
