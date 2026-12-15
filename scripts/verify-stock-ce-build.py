"""Compare a FOSS production build with a verified stock CE browser package."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath


REFERENCE_DIGESTS = {
    "asset-sha256.json": (
        "37e36f93c7202e629d497f94b4e5ae101d6a7fd38f75d82c63a37f01269ad9de",
        "263920bca27d938f44e89f66037baebdcd37c14a4ef1fd2a5c44349937f2faaa",
        "2774a49a6f0345298c994984de186158c1c62004bc42ff8f18d4887b6681175e",
        "65d2ca90079e09141678867eba557f528245df655217a989f3712f963934d2f3",
        "0880088d5d0907c7a403374070bf94a8b59eeca6998c4ccfffd0939f61150093",
        "db36d7c4b4d50d2d7ae99e9451748c323acb31a5514ff8e699e7069313c93e82",
        "3410cb8e60b6c4a92aea3c57ddf1d3d34e4c748e9760e3bf4ddd31afad01e875",
        "ac98c176b10085861406e578e570f311f5ff4d38e2b66cc95ca389127cfe02de",
        "78ee47fa38a80f1c8a0762fbaa8ef00e5b96ea6c7d3d3f3fd30cf17078066bc0",
        "8e6a96c3869bce8a2b6c722f2f768de080d781bbf809e9183e8679256f49d5c2",
        "bd0e02cb9ed3e0321c69d9947be8e5122bf930ec8d1d82830f02bb09b2c1a991",
        "0f5cde2baee84adb1e8655bc96c64e79691636b75011887cedd08dbcc377e9de",
        "43652186b0c71bc60994272fa85230610d3758ad9119e45765e78682c95b764a",
        "0477f81d3b0a6e9cdcf9299d7bec99e0aed18827d12cdbdd379a511bdd0d5c51",
        "28ac26460ebda006f3e98713a8f7f21ec469f81c1ff20a765517ad229ddc7b5f",
        "89f0c3cb8a7733e73b5867545fbd2f4a3a522c192c328d23b8b49a60db4597e4",
    ),
    "sprockets.json": ("7ddea6ff564db1f23a21e7be97d7c28ce6793abf61d61041e4ca4d6e3956e53b",),
    "rspack.json": ("2c034b322f28b187c9bbb40a2dae18e5f7aaace89947eeb1d5b14f61ed535da0",),
}
PAGE_ENTRYPOINTS = (
    "pages.projects.show", "pages.projects.blob.show", "pages.projects.tree.show",
    "pages.projects.commits.show", "pages.projects.branches.index", "pages.projects.tags.index",
    "pages.projects.branches.new", "pages.projects.tags.new", "pages.projects.tags.show",
    "pages.projects.compare.index", "pages.projects.compare.show",
    "pages.user_settings.profiles.show", "pages.projects.merge_requests.index",
    "pages.projects.merge_requests.show", "pages.projects.work_items",
    "pages.user_settings.personal_access_tokens",
    "pages.user_settings.personal_access_tokens.granular_new",
    "pages.user_settings.personal_access_tokens.legacy_new",
    "pages.profiles", "pages.profiles.notifications.show", "pages.user_settings.ssh_keys",
    "pages.profiles.two_factor_auths", "pages.sessions", "pages.projects.hooks",
)


def load_json(path, accepted_hashes=()):
    raw = path.read_bytes()
    if accepted_hashes and hashlib.sha256(raw).hexdigest() not in accepted_hashes:
        raise ValueError(f"Reference manifest digest differs: {path.name}")
    return json.loads(raw)


def check(reference, public_assets):
    provenance = reference / "provenance"
    assets = load_json(provenance / "asset-sha256.json", REFERENCE_DIGESTS["asset-sha256.json"])
    stock_sprockets = load_json(provenance / "sprockets.json", REFERENCE_DIGESTS["sprockets.json"])["assets"]
    stock_rspack = load_json(provenance / "rspack.json", REFERENCE_DIGESTS["rspack.json"])

    sprockets_files = sorted(public_assets.glob(".sprockets-manifest-*.json"))
    if len(sprockets_files) != 1:
        raise ValueError(f"Expected one Sprockets manifest in the build output, found {len(sprockets_files)}")
    build_sprockets = load_json(sprockets_files[0])["assets"]
    build_rspack = load_json(public_assets / "webpack" / "manifest.rspack.json")
    differences = []
    static_files = set()
    rspack_files = set()
    for url, expected in assets.items():
        relative = PurePosixPath(url.removeprefix("/assets/"))
        if not url.startswith("/assets/") or relative.is_absolute() or ".." in relative.parts:
            raise ValueError(f"Invalid asset path in the reference manifest: {url}")
        if relative.parts[0] == "webpack":
            rspack_files.add(relative.as_posix().removeprefix("webpack/"))
        else:
            static_files.add(relative.as_posix())
        path = public_assets / relative
        if not path.is_file():
            differences.append(f"Missing asset {url}")
        else:
            with path.open("rb") as asset:
                checksum = hashlib.file_digest(asset, "sha256").hexdigest()
            if checksum != expected["sha256"]:
                differences.append(f"Asset digest differs {url}: {checksum}")

    static_mappings = {name: file for name, file in stock_sprockets.items() if file in static_files}
    if set(static_mappings.values()) != static_files:
        raise ValueError("The reference Sprockets manifest does not describe every packaged static file")
    for name, expected in static_mappings.items():
        actual = build_sprockets.get(name)
        if actual != expected:
            differences.append(f"Sprockets path differs for {name}: {actual!r} (expected {expected!r})")

    stock_chunks = {
        name: paths for name, paths in stock_rspack["assetsByChunkName"].items()
        if rspack_files.intersection(paths)
    }
    build_chunks = build_rspack["assetsByChunkName"]
    for name, expected in stock_chunks.items():
        actual = build_chunks.get(name)
        if actual != expected:
            differences.append(f"Rspack chunk paths differ for {name}: {actual!r} (expected {expected!r})")
    entrypoints = [name for name in PAGE_ENTRYPOINTS if name in stock_chunks]
    for name in entrypoints:
        expected = stock_rspack["entrypoints"][name]["assets"]
        actual = build_rspack["entrypoints"].get(name, {}).get("assets")
        if actual != expected:
            differences.append(f"Rspack entrypoint assets differ for {name}: {actual!r} (expected {expected!r})")
    if build_rspack.get("errors"):
        differences.append("Rspack build manifest reports errors")
    return {
        "asset_files": len(assets),
        "sprockets_mappings": len(static_mappings),
        "rspack_chunks": len(stock_chunks),
        "rspack_entrypoints": entrypoints,
        "differences": differences,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="Extracted stock archive prepared with --project")
    parser.add_argument("public_assets", type=Path, help="Fresh FOSS production build's public/assets directory")
    args = parser.parse_args()
    try:
        report = check(args.reference, args.public_assets)
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"Unable to verify the CE build: {error}\n")
    print(json.dumps(report, indent=2))
    raise SystemExit(bool(report["differences"]))
