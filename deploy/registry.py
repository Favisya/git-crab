"""Promote two tested image configs without replacing an existing tag."""

import hashlib
import json
import subprocess

from archive import ARCHES, DIGEST, require

REGISTRIES = ("docker.io/ruthercode/gitcrab", "ghcr.io/git-rust/git-crab")


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def inspect(ref):
    result = subprocess.run(
        ["docker", "buildx", "imagetools", "inspect", "--raw", ref], capture_output=True
    )
    if result.returncode:
        # Only a missing manifest is a candidate for creation. Auth/network errors are fatal.
        message = result.stderr.decode().strip()
        if message == f"ERROR: {ref}: not found":
            return None
        raise RuntimeError(message)
    return digest(result.stdout), json.loads(result.stdout)


def push(tag, arch, config):
    subprocess.run(["docker", "tag", config, tag], check=True)
    subprocess.run(["docker", "push", "--platform", f"linux/{arch}", tag], check=True)


def create(tag, refs):
    subprocess.run(
        ["docker", "buildx", "imagetools", "create", "--tag", tag, *refs], check=True
    )


def check_child(child, config):
    require(child and child[1]["config"]["digest"] == config, "Image config mismatch")
    return child[0]


def check_index(index, children):
    entries = index[1]["manifests"]
    actual = {
        (m["platform"]["os"], m["platform"]["architecture"]): m["digest"]
        for m in entries
    }
    require(
        len(entries) == len(ARCHES)
        and actual == {("linux", arch): children[arch] for arch in ARCHES},
        "Index mismatch",
    )


def verify(repo, sha, version, configs):
    index = inspect(f"{repo}:sha-{sha}")
    require(
        index
        and index == inspect(f"{repo}:v{version}") == inspect(f"{repo}@{index[0]}"),
        f"Missing or conflicting indexes in {repo}",
    )
    children = {}
    for arch in ARCHES:
        child = inspect(f"{repo}:sha-{sha}-{arch}")
        key = check_child(child, configs[arch])
        require(
            DIGEST.fullmatch(key) and child == inspect(f"{repo}@{key}"),
            "Manifest mismatch",
        )
        children[arch] = key
    check_index(index, children)
    return {
        "index": index[0],
        "platforms": {
            arch: {"manifest": key, "config": configs[arch]}
            for arch, key in children.items()
        },
    }


def promote(repo, sha, version, configs):
    revision = f"{repo}:sha-{sha}"
    tag = f"{repo}:v{version}"
    old, published = inspect(revision), inspect(tag)
    require(not published or published == old, f"Version tag conflict in {repo}")
    children = {}
    for arch in ARCHES:
        ref = f"{revision}-{arch}"
        child = inspect(ref)
        if not child:
            require(not old, f"Missing tag for published {arch}")
            push(ref, arch, configs[arch])
            child = inspect(ref)
        children[arch] = check_child(child, configs[arch])
    if not old:
        create(revision, [f"{repo}@{key}" for key in children.values()])
        old = inspect(revision)
    require(old, "Missing commit index")
    check_index(old, children)
    if not published:
        create(tag, [f"{repo}@{old[0]}"])
    return verify(repo, sha, version, configs)
