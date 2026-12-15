"""Import GitLab's group hierarchy fixtures, exercise ACLs, retries, rollback and Git."""
import argparse
import json
import os
from pathlib import Path
import shutil
import tarfile
import tempfile

import gitlab
import smoke


def exercise(root, fixtures):
    source = root / "export"
    source.mkdir()
    with tarfile.open(fixtures / "group_export.tar.gz") as export:
        for name in ["_all.ndjson", "956.json"]:
            (source / name).write_bytes(export.extractfile("tree/groups/" + name).read())
    tree = fixtures / "lib/gitlab/import_export/group_exports/visibility_levels/private/tree/groups"
    nested = root / "tree"
    shutil.copytree(tree, nested)
    env = os.environ.copy()
    with smoke.cluster(root, env) as db:
        env["DATABASE_URL"] = db
        def cli(*args, check=True):
            return smoke.run(smoke.BINARY, *args, env=env, check=check)
        tokens = {u:cli("create-user", u).stdout.decode().strip() for u in ["operator", "peer"]}
        def ingest(directory, source_id, *args, owner="operator", check=True):
            return cli("import-groups", "--owner", owner, "--source", directory,
                       "--source-root", str(source_id), *args, check=check)
        with smoke.application(root, env) as url:
            gl = gitlab.Gitlab(url, private_token=tokens["operator"])
            gl.auth()
            peer = gitlab.Gitlab(url, private_token=tokens["peer"])
            peer.auth()
            assert b"Imported 1 private groups" in ingest(source, 956).stdout
            complex_tree = fixtures/"lib/gitlab/import_export/group_exports/complex/tree/groups"
            assert b"Imported 3 private groups" in ingest(complex_tree,4351,"--path","3rd.org").stdout
            digit_child = json.loads((complex_tree/"4353.json").read_bytes())["path"]
            migrated = gl.groups.get("3rd.org/"+digit_child)
            code = gl.projects.create({"namespace_id":migrated.id, "name":"digit", "initialize_with_readme":True})
            smoke.git(env, "clone", code.http_url_to_repo, root/"digit", credentials=smoke.auth("operator",tokens["operator"]))
            assert (root/"digit/README.md").is_file()
            key, _ = smoke.register_key(root,env,url,"operator",smoke.auth("operator",tokens["operator"]))
            host = smoke.run("ssh-keygen","-y","-f",root/"repos/.forge-ssh-host-key",env=env).stdout
            (root/"known-hosts").write_bytes(b"forge-test "+host)
            ref = smoke.git(smoke.ssh_context(root,env,key), "ls-remote", code.ssh_url_to_repo, "HEAD").stdout
            assert ref.split()[0] == smoke.git(env,"rev-parse","HEAD",cwd=root/"digit").stdout.strip()
            for slug in ["123", "invalid.git", ".dot", "last.", "reserved.atom"]:
                assert ingest(source,956,"--path",slug,check=False).returncode
            h5bp = gl.groups.get("h5bp")
            assert h5bp.name == "H5bp" and h5bp.visibility == "private"
            assert [m.username for m in h5bp.members.list()] == ["operator"]
            opts = ["--parent", "h5bp", "--path", "migrated"]
            assert ingest(nested, 283, *opts, owner="peer", check=False).returncode
            assert b"Imported 4 private groups" in ingest(nested, 283, *opts).stdout
            imported = gl.groups.get("h5bp/migrated")
            assert {g.path for g in imported.descendant_groups.list()} == {"public", "private", "internal"}
            child = gl.groups.get("h5bp/migrated/public")
            assert child.visibility == "private" and child.project_creation_level == "developer"
            assert child.subgroup_creation_level == "maintainer"
            project = gl.projects.create({"namespace_id":child.id, "name":"code", "initialize_with_readme":True})
            credentials = smoke.auth("operator", tokens["operator"])
            smoke.git(env, "clone", project.http_url_to_repo, root/"clone", credentials=credentials)
            assert (root/"clone/README.md").exists()
            assert not peer.groups.list() and not peer.projects.list()
            child.project_creation_level = "noone"
            child.save()
            assert b"4 previously imported" in ingest(nested, 283, *opts).stdout
            assert gl.groups.get(child.id).project_creation_level == "noone"
            row = nested / "286.json"
            original = json.loads(row.read_bytes())
            def change(**fields):
                row.write_text(json.dumps(original | fields))
            change(name="New name")
            assert ingest(nested, 283, *opts, check=False).returncode
            change(path="internal")
            assert ingest(nested, 283, "--path", "collision", check=False).returncode
            change(parent_id=286)
            assert ingest(nested, 283, "--path", "cycle", check=False).returncode
            change(require_two_factor_authentication=True, two_factor_grace_period=3)
            assert b"Imported 4 private groups" in ingest(nested, 283, "--path", "mfa").stdout
            child = gl.groups.get("mfa/" + original["path"])
            assert child.require_two_factor_authentication and child.two_factor_grace_period == 3
            assert b"4 previously imported" in ingest(nested, 283, "--path", "mfa").stdout
            change(require_two_factor_authentication=True, two_factor_grace_period=-1)
            assert ingest(nested, 283, "--path", "invalid-mfa", check=False).returncode
            assert not ({"collision", "cycle", "invalid-mfa"} & {g.path for g in gl.groups.list()})
    print("PASS: official GitLab group archive and mixed-visibility subtree, private nested Git clone, ownership, retry, collision rollback, cycles and restricted settings")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--fixtures", required=True, type=Path)
    with tempfile.TemporaryDirectory(prefix="forge-export-groups-") as directory:
        exercise(Path(directory), parser.parse_args().fixtures.resolve())
