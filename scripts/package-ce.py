"""Reproduce the embedded GitLab CE browser distribution from the pinned Omnibus image."""

import argparse
import csv
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
CATALOG = json.loads((ROOT / "src/stock_ce_assets/ce-19.6.2.json").read_bytes())
PUBLIC = "opt/gitlab/embedded/service/gitlab-rails/public"
ARCHIVE = ROOT / "web/ce.zip"


def manifest():
    files = {}
    for path in sorted((ROOT / "scripts").glob("ce-19.6.2-*-assets.json")):
        files.update(json.loads(path.read_bytes()))
    # English strings are part of the JS. GitCrab currently negotiates en and ru.
    return {
        key[1:]: value
        for key, value in files.items()
        if not key.startswith("/assets/locale/") or key.startswith("/assets/locale/ru/")
    } | CATALOG["release_license_files"]


def verify(name, data, expected):
    if (
        len(data) != expected["bytes"]
        or hashlib.sha256(data).hexdigest() != expected["sha256"]
    ):
        raise ValueError(f"GitLab CE asset mismatch: {name}")


def check(archive):
    files = manifest()
    with zipfile.ZipFile(archive) as package:
        if package.namelist() != sorted(files):
            raise ValueError("Unexpected CE archive contents")
        for name, expected in files.items():
            verify(name, package.read(name), expected)
        entries = json.loads(package.read("provenance/rspack.json"))["entrypoints"]
        with (ROOT / "tests/fixtures/ce-19.6.2/ce-web-routes.tsv").open(encoding="utf-8", newline="") as routes:
            for page in csv.DictReader(routes, delimiter="\t"):
                if page["kind"] != "upstream":
                    raise ValueError(f"Expected a CE page for {page['path']}")
                entry = page["action"] if page["entry"] == "=" else page["entry"]
                if entry == "-":
                    continue
                key = "pages." + entry.replace("/", ".")
                for asset in entries[key]["assets"]:
                    if asset.endswith((".js", ".css")) and "assets/webpack/" + asset not in files:
                        raise ValueError(f"Missing {key} dependency: {asset}")


def build(container):
    image = subprocess.check_output(
        ["docker", "inspect", "-f", "{{.Image}}", container], text=True
    ).strip()
    if image != CATALOG["image_id"]:
        raise ValueError("Expected " + CATALOG["image_repo_digest"])
    files = manifest()
    sources = {
        entry.get("path_in_package", f"/{PUBLIC}/{name}").lstrip("/"): name
        for name, entry in files.items()
    }
    result = subprocess.run(
        ["docker", "exec", "-i", container, "tar", "-C", "/", "-cf", "-", "-T", "-"],
        input="".join(path + "\n" for path in sources).encode(),
        stdout=subprocess.PIPE,
        check=True,
    )
    output = io.BytesIO()
    with (
        tarfile.open(fileobj=io.BytesIO(result.stdout)) as tar,
        zipfile.ZipFile(output, "w") as archive,
    ):
        for path, name in sorted(sources.items(), key=lambda item: item[1]):
            member = tar.getmember(path)
            if not member.isfile():
                raise ValueError(path)
            data = tar.extractfile(member).read()
            verify(name, data, files[name])
            archive.writestr(
                zipfile.ZipInfo(name), data, zipfile.ZIP_DEFLATED, compresslevel=9
            )
    check(output)
    ARCHIVE.write_bytes(output.getvalue())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--from-container", metavar="CONTAINER")
    parser.add_argument("--export-notices", type=Path, metavar="NEW_DIRECTORY",
                        help="Export the verified license and dependency files for distribution")
    args = parser.parse_args()
    if args.from_container:
        build(args.from_container)
    check(ARCHIVE)
    if args.export_notices:
        args.export_notices.mkdir()
        with zipfile.ZipFile(ARCHIVE) as package:
            for name, metadata in CATALOG["release_license_files"].items():
                data = package.read(name)
                verify(name, data, metadata)
                if Path(name).is_absolute() or ".." in Path(name).parts:
                    raise ValueError(f"Unsafe CE notice path: {name}")
                path = args.export_notices / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
    print(f"Verified {len(manifest())} GitLab CE files in {ARCHIVE.name}")
