# Install the GitLab CE browser package for GitCrab

Use this package for the original GitLab FOSS CE 19.6.2 project, repository and account pages. GitCrab serves the JavaScript, CSS, fonts, translations, icons and dynamic chunks from its own origin. You keep your GitCrab repositories and PostgreSQL database. Only the packaging machine needs the pinned CE image.

## Prepare once

Use Linux amd64 with Docker, Bash, jq, GNU coreutils, find, tar and gzip. From the source checkout, set `CE_ASSET_CONTAINER` to a running container from the image in the [catalog](../src/stock_ce_assets/ce-19.6.2.json). A disposable container with its entrypoint set to `sleep infinity` also provides these files. The script reads installed package files and checks the image ID, registry digest, version, architecture and FOSS revision. It needs no database credentials.

Use a new directory outside the checkout for each release. Transfer the archive and its checksum together to the GitCrab host.

```sh
set -eu
out=$(mktemp -d)
bash scripts/prepare-stock-ce-assets.sh --repository --project \
  "$CE_ASSET_CONTAINER" "$out/ce-web.tar.gz" account
(cd "$out" && sha256sum ce-web.tar.gz > ce-web.sha256)
```

On the GitCrab host, set `out` to the absolute path of the directory holding both files. Use an operator-owned directory on persistent storage. GitCrab keeps the `FORGE_*` configuration names for compatibility. Set `FORGE_STOCK_ASSETS_DIR` to a new directory path without a symlink.

```sh
set -eu
(cd "$out" && sha256sum -c ce-web.sha256)
export FORGE_STOCK_ASSETS_DIR="$out/ce-web"
mkdir "$FORGE_STOCK_ASSETS_DIR"
tar -xzf "$out/ce-web.tar.gz" -C "$FORGE_STOCK_ASSETS_DIR"
chmod -R a+rX,go-w "$FORGE_STOCK_ASSETS_DIR"
```

Only extract archives you prepared or received through a trusted channel. Use the transfer checksum to detect copying errors. GitCrab also checks the contents against the catalog built into the binary.

## Native binary

Complete the [PostgreSQL and user setup](../README.md) first. Use the same binary for verification and serving. For a [local build](../CONTRIBUTING.md#integration-and-browser-tests), use `./target/debug/gitcrab` in both commands. Persist the environment variables in the service configuration. The service account needs read access to the package and search access to its parent directories.

```sh
export FORGE_REQUIRE_CE_ASSETS=true FORGE_GRAVATAR_ENABLED=false
gitcrab verify-ce-assets "$FORGE_STOCK_ASSETS_DIR"
gitcrab serve --repos ./repositories
```

The check runs before the database connection, migrations or HTTP listener. An incomplete package, unexpected version, changed license, unreadable file or invalid digest stops startup. Inspect the reported path, check read permissions and prepare a fresh package if the bytes differ. Do not edit the manifests to bypass a mismatch.

## Native container

Set the database password as described in [operations](operations.md). Keep both Compose files in all subsequent commands, including upgrades. The override also works with `compose.native.yaml` in place of `compose.yaml`. The app sees a read-only bind mount at `/opt/forge/ce-web`. The host files must be readable by UID 10001.

```sh
export COMPOSE_FILE=compose.yaml:compose.ce-assets.yaml
docker compose config --quiet
docker compose build app
docker compose run --rm --no-deps app verify-ce-assets /opt/forge/ce-web
docker compose up -d
```

For an upgrade, verify a new directory with the target binary or image before switching the service to it. Keep the old binary and directory together until the browser checks pass. Replace the container after changing the mount. For a native service, restart the process after changing its environment. Asset verification runs on every start. The process serves verified bytes from memory.

## Coverage and integration

The [catalog](../src/stock_ce_assets/ce-19.6.2.json) maps 34 Rspack page entries to selected chunks and records the FOSS commit, package, image and dependency files. The archive includes the same catalog as `provenance/provenance.json`, the size and SHA-256 of each of the 514 files in `provenance/asset-sha256.json`, both upstream asset maps, package.json, yarn.lock and both license notices. Preserve the archive contents. The combined asset manifest has SHA-256 `89f0c3cb8a7733e73b5867545fbd2f4a3a522c192c328d23b8b49a60db4597e4`.

GitCrab supplies authorized data, URLs and initial HTML through the [project](../src/v4/web_repository/stock_shell.rs) and [account](../src/web/stock_settings.rs) adapters. The [embedded build](../frontend/README.md) uses verified source components for sign-in and local forms. The adapters handle the rendering and startup work that Rails performs in GitLab CE.

Project overview requires a commit. The text viewer covers UTF-8 blobs up to 512 KiB. GitCrab uses separate renderers for binary files, empty repositories, public profiles and Releases. Check the [browser route matrix](../tests/fixtures/ce-19.6.2/ce-web-routes.tsv) for the role, renderer and known gaps for each page state.

For development, plain `serve` and the base Compose file use the minimal embedded UI. Older partial packages still work with `FORGE_STOCK_ASSETS_DIR` alone. These modes can return HTTP 200 without a stock entry. Use the full configuration above for acceptance and migration.

## Branding

GitCrab uses its own name, logo and favicon by default. To customize them, set the environment variables below before startup. For containers, pass them to the app service and mount the PNG files read-only at the corresponding paths inside the container.

| Variable | Effect |
| --- | --- |
| `FORGE_BRAND_NAME` | Sign-in heading and page title suffix |
| `FORGE_BRAND_LABEL` | Accessible home link and sign-in image text, defaults to the configured name |
| `FORGE_BRAND_LOGO` | Path to a local PNG logo, up to 1 MiB |
| `FORGE_BRAND_FAVICON` | Path to a local PNG favicon, up to 1 MiB |

Changing the branding leaves user content and upstream notices intact. GitCrab uses the [MIT license](../LICENSE). Keep the [GitLab FOSS license](GitLab-LICENSE), the [component notices](../web/gitlab-ui/THIRD_PARTY.txt) and both license files in the archive. Before redistributing CE assets, review the [upstream sources and licenses](upstream.md) and applicable trademark terms. The [embedded frontend](../frontend/package.json) uses Vue 2.7.16.

## Verify offline

Stop the reference instance. Use a disposable account with the private `interface-parity` project seeded by the [visual fixture](../tests/visual/fixture.py). Provide its `base`, `username` and `password` in a private JSON file outside Git. With Node and Playwright installed, run the same check after installation and after an offline restart.

```sh
CHROMIUM=/usr/bin/chromium node tests/visual/ce_assets.cjs "$FORGE_TEST_ACCOUNT"
```

Chromium opens a fresh context, allows only the configured origin, checks both entry chunks, switches README between source and rendered views, updates the bio through the account form, verifies persistence through the API and restores the original value. If you configured a custom logo, pass the same `FORGE_BRAND_LOGO` variable to check that the sign-in form keeps the chosen image after loading. The report contains the Chromium version, origins, chunks and action results. It excludes credentials.
