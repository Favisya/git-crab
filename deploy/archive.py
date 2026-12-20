"""Validate the Linux package before extraction or promotion (Python 3.12+)."""

import hashlib
import json
from pathlib import Path
import re
import sys
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ARCHES = {"amd64": 62, "arm64": 183}
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def version():
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]


def check_ce(read):
    catalog = json.loads((ROOT / "src/stock_ce_assets/ce-19.6.2.json").read_bytes())
    for name, metadata in catalog["release_license_files"].items():
        data = read(name)
        require(
            len(data) == metadata["bytes"]
            and hashlib.sha256(data).hexdigest() == metadata["sha256"],
            f"CE file mismatch {name}",
        )


def check_rust(read):
    expected = set(read("crates.txt").decode().splitlines())
    covered = set()
    for line in read("SHA256SUMS").decode().splitlines():
        digest, name = line.split("  ", 1)
        require(
            hashlib.sha256(read(name)).hexdigest() == digest, f"Bad Rust notice {name}"
        )
        crate, filename = name.split("/", 1)
        if filename != "Cargo.toml":
            covered.add(crate)
    require(expected and covered == expected, "Incomplete Rust notices")


def validate(path, expected, arch, sha, dest=None):
    require(
        expected == version() and arch in ARCHES, "Unexpected version or architecture"
    )
    prefix = f"gitcrab-v{expected}-linux-{arch}"
    names = set()
    contents = {}
    with tarfile.open(path, "r:gz") as archive:
        for entry in archive:
            parts = entry.name.split("/")
            require(
                parts[0] == prefix
                and not {"", ".", ".."}.intersection(parts)
                and entry.name not in names,
                f"Unsafe path {entry.name}",
            )
            names.add(entry.name)
            if parts[1:3] == ["bin", "forge-server"]:
                require(
                    len(parts) == 3 and entry.issym() and entry.linkname == "gitcrab",
                    "Unsafe command alias",
                )
            else:
                require(entry.isfile() or entry.isdir(), f"Unsafe type {entry.name}")

            # Read in tar order. Reopening gzip for each notice would inflate the
            # entire server binary hundreds of times.
            if entry.isfile():
                name = entry.name.removeprefix(prefix + "/")
                limit = 20 if name == "bin/gitcrab" else None
                contents[name] = archive.extractfile(entry).read(limit)

        def read(name):
            data = contents[name]
            require(data, f"Empty file {name}")
            return data

        require(f"{prefix}/bin/forge-server" in names, "Missing alias")
        binary = read("bin/gitcrab")
        require(
            binary.startswith(b"\x7fELF\x02\x01")
            and int.from_bytes(binary[18:20], "little") == ARCHES[arch]
            and archive.getmember(f"{prefix}/bin/gitcrab").mode & 0o111,
            "Invalid executable",
        )
        read("README.md")
        doc = "share/doc/gitcrab/"
        for pattern in (
            "LICENSE",
            "docs/GitLab-LICENSE",
            "Cargo.lock",
            "frontend/vendor/gitlab/LICENSE",
            "web/*/*LICENSE*",
            "web/*/*NOTICE*",
            "web/*/SOURCES.md",
            "src/v4/templates/*-LICENSE",
            "src/v4/templates/SOURCES.md",
        ):
            for source in ROOT.glob(pattern):
                require(
                    read(doc + str(source.relative_to(ROOT))) == source.read_bytes(),
                    f"Different notice or inventory {source.name}",
                )
        check_ce(lambda name: read(doc + "ce/" + name))
        check_rust(lambda name: read(doc + "rust/" + name))
        info = json.loads(read("build.json"))
        require(
            info["version"] == expected
            and info["commit"] == sha
            and info["platform"] == f"linux/{arch}"
            and DIGEST.fullmatch(info["config"]),
            "Archive provenance mismatch",
        )
        if dest:
            archive.extractall(dest, filter="data")
        return info


if __name__ == "__main__":
    validate(*sys.argv[1:])
