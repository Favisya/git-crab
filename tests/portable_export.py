"""Rehearse an actual CE export, normalization with source identities, backup and restore."""
import argparse
import json
import os
from pathlib import Path
import shutil
import tempfile

import gitlab
import smoke
from export_inventory import extract_relations

KINDS = ("labels", "milestones", "issues", "merge_requests")


def rehearse(root, archive, manifest, project, author, output):
    env = os.environ.copy()
    source = extract_relations(root, archive)
    prepared = root / "prepared"
    prepared.mkdir()

    def cli(*args, check=True):
        return smoke.run(smoke.BINARY, *args, env=env, check=check)

    def prepare(kind, identities, out, check=True):
        return cli("prepare-export-relation", "--source", source / (kind + ".ndjson"),
                   "--source-project", str(project), "--identities", identities, "--output", out, check=check)

    rows = [json.loads(line) for line in manifest.read_text().splitlines()]
    originals = {kind: [json.loads(line) for line in (source / (kind + ".ndjson")).read_text().splitlines()] for kind in KINDS}
    for kind in KINDS:
        out = prepared / (kind + ".ndjson")
        prepare(kind, manifest, out)
        before = out.read_bytes()
        assert prepare(kind, manifest, out, check=False).returncode and out.read_bytes() == before
    for path in source.glob("*.ndjson"):
        if path.stem not in KINDS:
            shutil.copyfile(path, prepared / path.name)

    # Identity conflicts, ambiguous matches and a manifest from another project fail atomically.
    broken = root / "invalid.ndjson"
    missing = root / "incomplete.ndjson"
    issue_note = next(row for row in rows if row["kind"] == "notes" and row["parent_type"] == "Issue")
    for candidate in ([r for r in rows if r != issue_note], rows + [issue_note | {"id": issue_note["id"] + 1000000}],
                      [r | {"project": project + 1} for r in rows]):
        broken.write_text("".join(json.dumps(r) + "\n" for r in candidate))
        assert prepare("issues", broken, missing, check=False).returncode and not missing.exists()
    # A source-side internal flag takes precedence even when CE omits it from a portable note.
    broken.write_text("".join(json.dumps(r | {"restricted": True} if r == issue_note else r) + "\n" for r in rows))
    restricted = root / "restricted.ndjson"
    prepare("issues", broken, restricted)
    assert any(n.get("internal") for line in restricted.read_text().splitlines() for n in json.loads(line)["notes"] if n["id"] == issue_note["id"])

    prepared_rows = {kind: [json.loads(line) for line in (prepared / (kind + ".ndjson")).read_text().splitlines()] for kind in KINDS}
    private_note_ids = {r["id"] for r in rows if r["kind"] == "notes" and r["restricted"]}
    for kind in ("issues", "merge_requests"):
        for obj in prepared_rows[kind]:
            for note in obj["notes"]:
                if note["id"] in private_note_ids:
                    assert note["internal"] is True
    users = root / "users.tsv"
    users.write_text(f"{author}\towner\n")
    common = ["--owner", "owner", "--name", "imported", "--source-project", str(project)]
    snapshot = root / "snapshot"
    original_root = root / "original"
    restored_root = root / "restored"
    original_root.mkdir()
    restored_root.mkdir()

    expected_refs = smoke.git(env, "bundle", "list-heads", root / "source.bundle").stdout.decode().splitlines()
    expected_refs = {ref: sha for sha, ref in (line.split() for line in expected_refs) if ref.startswith(("refs/heads/", "refs/tags/"))}
    assert len(expected_refs) >= 2
    def verify(app_root, token):
        auth = smoke.auth("owner", token)
        with smoke.application(app_root, env) as base:
            client = gitlab.Gitlab(base, private_token=token)
            imported = client.projects.get("owner/imported")
            assert smoke.api(base, "/api/v4/projects/" + str(imported.id))[0] == 404
            protected = imported.protectedbranches.get("main")
            assert [entry["access_level"] for entry in protected.push_access_levels] == [40]
            assert [entry["access_level"] for entry in protected.merge_access_levels] == [40]
            if (source / "protected_tags.ndjson").is_file():
                rule = imported.protectedtags.get("v*")
                assert [entry["access_level"] for entry in rule.create_access_levels] == [40]
            checkout = app_root / "checkout"
            smoke.git(env, "clone", "--mirror", imported.http_url_to_repo, checkout, credentials=auth)
            smoke.git(env, "fsck", "--strict", cwd=checkout)
            heads = smoke.git(env, "for-each-ref", "--format=%(objectname) %(refname)", "refs/heads", "refs/tags", cwd=checkout).stdout.decode().splitlines()
            assert {ref:sha for sha,ref in (line.split() for line in heads)} == expected_refs
            for kind, manager in (("issues", imported.issues), ("merge_requests", imported.mergerequests)):
                assert len(manager.list(get_all=True)) == len(originals[kind])
                for raw in prepared_rows[kind]:
                    obj = manager.get(raw["iid"])
                    assert (obj.title, obj.state, obj.author["username"]) == (raw["title"], raw["state"], "owner")
                    notes = [n.body for n in obj.notes.list(get_all=True) if not n.system]
                    assert sorted(notes) == sorted(n["note"] for n in raw["notes"] if not n["system"] and not n.get("internal") and not n.get("confidential"))
                    if kind == "issues":
                        assert obj.labels == sorted(link["label"]["title"] for link in raw["label_links"])
                        assert obj.milestone["iid"] == raw["milestone"]["iid"]
                    else:
                        assert {change["new_path"] for change in obj.changes()["changes"]} == {"payload.txt"}
        report = json.loads(cli("audit-project-export", *common, "--source", prepared).stdout)
        for kind in KINDS:
            value = report["relations"][kind]
            assert value["records"] == value["imported_present"] == len(originals[kind]) and not value["reasons"]
        return report

    with smoke.cluster(original_root, env) as db:
        env["DATABASE_URL"] = db
        token = cli("create-user", "owner").stdout.decode().strip()
        policy = ["--protected-branches", source / "protected_branches.ndjson"]
        if (source / "protected_tags.ndjson").is_file():
            policy += ["--protected-tags", source / "protected_tags.ndjson"]
        cli("import-repository", *common, "--source", root / "source.bundle", "--repos", original_root / "repos", *policy)
        for kind in KINDS:
            args = ["import-" + kind.replace("_", "-"), *common, "--source", prepared / (kind + ".ndjson")]
            if kind in ("issues", "merge_requests"):
                args += ["--users", users]
            if kind == "merge_requests":
                args += ["--repos", original_root / "repos"]
            cli(*args)
            cli(*args)
        report = verify(original_root, token)
        cli("backup", "--repos", original_root / "repos", "--destination", snapshot)
        assert json.loads(cli("verify-backup", "--source", snapshot, "--git-fsck").stdout)["repositories"] == 1
    with smoke.cluster(restored_root, env) as db:
        env["DATABASE_URL"] = db
        cli("restore", "--source", snapshot, "--repos", restored_root / "repos")
        assert verify(restored_root, token) == report
    if output:
        output.write_text(json.dumps(report, indent=2) + "\n")
    print("PASS: CE export, original database identities, atomic rejection, repeat import, SDK metadata and notes, private Git refs, restore into an empty PostgreSQL cluster")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--archive", required=True, type=Path)
    p.add_argument("--identities", required=True, type=Path)
    p.add_argument("--source-project", required=True, type=int)
    p.add_argument("--author", required=True, type=int)
    p.add_argument("--output", type=Path)
    args = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="forge-portable-") as tmp:
        rehearse(Path(tmp), args.archive, args.identities, args.source_project, args.author, args.output)
