"""Exercise native Git diffs, their v4 representation and persisted MR notes."""
import hashlib
import json

import v4


def saved_view(base, path, credentials):
    views = {}
    for suffix in ["commits", "diffs", "diffs?unidiff=true", "raw_diffs", "notes"]:
        status, _, data = v4.request(base + path + "/" + suffix, credentials)
        assert status == 200, (suffix, status, data[:160])
        if suffix in ("commits", "notes"):
            # The restored instance can bind a different port. Verify that every link
            # uses its current origin and keep the project path and revision in the digest.
            rows = json.loads(data)
            for row in rows:
                target = row if suffix == "commits" else row["author"]
                keys = ("web_url",) if suffix == "commits" else ("web_url", "avatar_url")
                for key in keys:
                    assert target[key].startswith(base + "/")
                    target[key] = target[key][len(base):]
            data = json.dumps(rows, sort_keys=True).encode()
        views[suffix] = hashlib.sha256(data).hexdigest()
    return views


def exercise(base, owner, member, stranger, root, env, api, git, client):
    repo = root / "changes-fixture"
    remote = base + "/alice/demo.git"
    git(env, "init", "-b", "diff-target", str(repo))

    def local(*args):
        return git(env, *args, cwd=repo).stdout

    (repo / "original").write_text("one\n")
    (repo / "old").write_text("moved\n")
    (repo / "gone").write_text("gone\n")
    (repo / "kind").write_text("regular\n")
    (repo / "data").write_bytes(b"\x00old")
    local("add", ".")
    local("commit", "-m", "Baseline")
    base_id = local("rev-parse", "HEAD").decode().strip()
    local("checkout", "-b", "diff-feature")
    (repo / "original").write_text("two\ndiff --git is hunk text\n")
    (repo / "old").rename(repo / "new\nимя")
    (repo / "gone").unlink()
    (repo / "kind").unlink()
    (repo / "kind").symlink_to("original")
    (repo / "data").write_bytes(b"\x00new")
    local("add", "-A")
    local("commit", "-m", "Several file kinds")
    (repo / "added").write_text("more\n")
    local("add", "added")
    local("commit", "-m", "Last change")
    head = local("rev-parse", "HEAD").decode().strip()
    git(env, "push", remote, "diff-target", "diff-feature", credentials=owner, cwd=repo)
    collection = "/api/v4/projects/alice%2Fdemo/merge_requests"
    status, body = api(base, collection, member, "POST", {
        "title": "Review file changes", "source_branch": "diff-feature", "target_branch": "diff-target"})
    assert status == 201, (status, body)
    mr = json.loads(body)
    path = collection + "/" + str(mr["iid"])
    for suffix in ["diffs", "raw_diffs", "commits", "notes"]:
        assert v4.request(base+path+"/"+suffix, stranger)[0] == 404
    status, headers, body = v4.request(base+path+"/diffs?per_page=2&page=2", member)
    assert status == 200 and headers["X-Total"] == "6" and len(json.loads(body)) == 2
    assert v4.request(base+path+"/diffs?unidiff=invalid", member)[0] == 400
    rows = json.loads(v4.request(base+path+"/diffs", member)[2])
    by_name = {r["new_path"]: r for r in rows}
    assert by_name["kind"]["b_mode"] == "120000" and by_name["kind"]["a_mode"] == "100644"
    assert by_name["new\nимя"]["renamed_file"] and by_name["new\nимя"]["old_path"] == "old"
    assert by_name["gone"]["deleted_file"] and by_name["added"]["new_file"]
    assert by_name["original"]["diff"].startswith("@@ ") and "+diff --git" in by_name["original"]["diff"]
    assert by_name["data"]["diff"] == "Binary files a/data and b/data differ\n"
    assert by_name["added"]["a_mode"] == "0" and by_name["gone"]["b_mode"] == "0"
    raw = v4.request(base+path+"/raw_diffs", member)[2]
    unified = json.loads(v4.request(base+path+"/diffs?unidiff=true", member)[2])
    unified = {entry["new_path"]: entry["diff"] for entry in unified}
    assert unified["original"] == "--- a/original\n+++ b/original\n"+by_name["original"]["diff"]
    assert unified["added"] == "--- /dev/null\n+++ b/added\n"+by_name["added"]["diff"]
    assert unified["data"] == by_name["data"]["diff"]
    assert unified["new\nимя"] == ""
    assert raw == local("diff","--full-index","--find-renames",base_id,head,"--")
    status, email = api(base,"/alice/demo/-/merge_requests/"+str(mr["iid"])+".patch",member)
    assert status == 200 and b"GIT binary patch" in email
    patch = root / "review.patch"
    patch.write_bytes(email)
    local("checkout", "diff-target")
    local("am", str(patch))
    assert local("write-tree") == local("rev-parse", head+"^{tree}")
    status, headers, body = v4.request(base+path+"/commits?per_page=1", member)
    assert status == 200 and headers["X-Total"] == "2" and json.loads(body)[0]["id"] == head
    notes = path + "/notes"
    status, body = api(base, notes, owner, "POST", {"body": "Owner comment"})
    assert status == 201, (status, body)
    first = json.loads(body)
    assert first["noteable_type"] == "MergeRequest" and first["noteable_id"] == mr["id"] and first["created_at"]
    item = notes + "/" + str(first["id"])
    assert api(base, item, member, "PUT", {"body": "changed"})[0] == 403
    assert api(base, item, member, "DELETE")[0] == 403
    assert api(base, notes, member, "POST", {"body": " "})[0] == 400
    assert api(base, collection + "/999999/notes", member)[0] == 404
    if client:
        import gitlab
        service = gitlab.Gitlab(base, private_token=v4.token(member), per_page=1)
        model = service.projects.get("alice/demo").mergerequests.get(mr["iid"])
        assert [entry.id for entry in model.commits()] == [head, local("rev-parse", head+"^").decode().strip()]
        note = model.notes.create({"body": "From SDK"})
        note.body = "Edited via SDK"
        note.save()
        assert [n.body for n in model.notes.list(iterator=True)] == ["Edited via SDK", "Owner comment"]
        note.delete()
    assert api(base, path + "/merge", owner, "PUT", {"sha": head, "base_sha": base_id})[0] == 200
    views = saved_view(base, path, member)
    git(env, "push", "--delete", remote, "diff-feature", credentials=owner, cwd=repo)
    assert views == saved_view(base, path, member)
    print("PASS: MR notes, SDK commits, paged diffs, renamed path, mode change, binary git apply and deleted source")
    return path, views
