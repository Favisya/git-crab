# GitCrab frontend components

The adapters in `frontend/` connect GitLab FOSS CE 19.6.2 components to the GitCrab API. You can see them on the sign-in page, in the repository tree and in branch and pipeline forms. GitCrab embeds the compiled files from `web/gitlab-ui/`. To compare them with the full Rails interface, use the [GitLab CE test environment](../docs/ce-web.md).

## Build and verify the embedded UI

Use Node.js 22.12 or later and npm. Run these commands from the repository root. Replace `/path/to/gitlab-foss` with a Git checkout that contains the [pinned GitLab commit](../docs/upstream.md).

```sh
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
node frontend/verify_sources.mjs /path/to/gitlab-foss
```

The last command compares each file in `frontend/vendor/gitlab/`, including the [GitLab license](vendor/gitlab/LICENSE), byte for byte with the pinned commit. Preserve the [third-party notices](../web/gitlab-ui/THIRD_PARTY.txt) in the build output. Test each changed workflow in a browser on both GitCrab and GitLab CE using the [browser comparison guide](../tests/visual/README.md).

## Prepare CE assets for development

For a native installation, follow the [complete browser package guide](../docs/ce-assets.md). The examples below prepare smaller packages for testing individual pages. Leave `FORGE_REQUIRE_CE_ASSETS` unset for these examples. GitCrab retains the `FORGE_*` configuration names and the `forge-server` Cargo target. The examples use the installed `gitcrab` command. For a [local build](../CONTRIBUTING.md#integration-and-browser-tests), use `./target/debug/gitcrab`.

Set `CE_ASSET_CONTAINER` to the name of a running container from `gitlab/gitlab-ce@sha256:926ff73d53698c1e3724e65a8be5cc980bd18104f87db6d8d461c6f7a84d7bba`. The [packaging script](../scripts/prepare-stock-ce-assets.sh) checks the image digest, Omnibus package version, GitLab FOSS commit `1d622aeef067af01274e9569ac3760c8c15c7e1d` and file checksums. Each archive includes the GitLab FOSS and Omnibus licenses and the original dependency manifests.

Extract each package to a separate directory. The examples assume you can create directories under `/srv/gitcrab`. Give the GitCrab service account read access and keep the directory protected from writes by that account.

## File viewer assets

The default package contains [60 files](../scripts/ce-19.6.2-blob-assets.json) for the original CE Blob page. Use it to open a README with an empty browser cache, switch between rendered and source views and check the Markdown syntax highlighting worker with YAML and XML. Other viewers and editors may request additional chunks.

```sh
bash scripts/prepare-stock-ce-assets.sh "$CE_ASSET_CONTAINER" ce-blob-assets.tar.gz
mkdir /srv/gitcrab/ce-blob-assets
tar -xzf ce-blob-assets.tar.gz -C /srv/gitcrab/ce-blob-assets
export FORGE_STOCK_ASSETS_DIR=/srv/gitcrab/ce-blob-assets
gitcrab serve
```

GitCrab verifies the manifest and every file before accepting HTTP requests. It serves only the listed `/assets/...` URLs from its own origin. Without `FORGE_STOCK_ASSETS_DIR`, GitCrab uses its default embedded assets.

Add `--repository` to include the repository tree, text viewer and syntax highlighting chunks. GitCrab uses this package for direct links to the tree and to UTF-8 files up to 512 KiB. The tree loads entries through GraphQL and the latest commit for each entry through `logs_tree`.

```sh
bash scripts/prepare-stock-ce-assets.sh --repository "$CE_ASSET_CONTAINER" ce-repository-assets.tar.gz
```

<a id="исходные-ассеты-главной-страницы-проекта"></a>

## Project overview assets

Use `--project` to add the project overview JavaScript and CSS, 78 locale bundles and the original Rspack and Sprockets manifests to the file viewer package.

```sh
bash scripts/prepare-stock-ce-assets.sh --project "$CE_ASSET_CONTAINER" ce-project-assets.tar.gz
mkdir /srv/gitcrab/ce-project-assets
tar -xzf ce-project-assets.tar.gz -C /srv/gitcrab/ce-project-assets
export FORGE_STOCK_ASSETS_DIR=/srv/gitcrab/ce-project-assets
export FORGE_GRAVATAR_ENABLED=false
gitcrab serve
```

GitCrab serves the original `pages.projects.show` chunk and supplies project data from local Git repositories and PostgreSQL according to the viewer’s permissions. Set `FORGE_GRAVATAR_ENABLED=false` to disable external commit author avatars in GraphQL and the recent commits list. See the [cold-load checks](../tests/visual/README.md#контракты-страниц-ce) and [comparison results](../docs/quality/ce-frontend-owners.md).

For each independent production build of the pinned GitLab FOSS source, compare its `public/assets` directory with the extracted `--project` package. The [verification script](../scripts/verify-stock-ce-build.py) requires Python 3.11 or later. It checks asset hashes, Sprockets paths, Rspack chunks and the load order on the project and file pages.

```sh
python3 scripts/verify-stock-ce-build.py /srv/gitcrab/ce-project-assets /path/to/gitlab-foss/public/assets
```

## Combined project and repository assets

Combine `--repository` and `--project` to test the original project, repository tree and text file pages with shared navigation in one GitCrab process. The archive also includes assets for history, branches, tags, profile settings and project lists, along with manifests and translations.

```sh
bash scripts/prepare-stock-ce-assets.sh --repository --project "$CE_ASSET_CONTAINER" ce-native-pages.tar.gz
mkdir /srv/gitcrab/ce-native-pages
tar -xzf ce-native-pages.tar.gz -C /srv/gitcrab/ce-native-pages
export FORGE_STOCK_ASSETS_DIR=/srv/gitcrab/ce-native-pages
export FORGE_GRAVATAR_ENABLED=false
gitcrab serve
```
