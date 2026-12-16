# GitCrab’s GitLab sources and licenses

GitCrab uses GitLab FOSS CE 19.6.2 as its compatibility reference. The REST schema checks and GitLab QA tests pin [commit `1d622aeef067af01274e9569ac3760c8c15c7e1d`](https://gitlab.com/gitlab-org/gitlab-foss/-/tree/1d622aeef067af01274e9569ac3760c8c15c7e1d). See the [GitLab FOSS license](GitLab-LICENSE) and [compatibility test instructions](../tests/compat/README.md).

## Components and templates

- Follow the [frontend guide](../frontend/README.md) to verify the imported components and rebuild the embedded UI. Keep the [GitLab license for the imported files](../frontend/vendor/gitlab/LICENSE) and the [third-party notices for the compiled assets](../web/gitlab-ui/THIRD_PARTY.txt).
- The [CI template archive](../src/ci/ce-ci-templates.zip) contains templates from `lib/gitlab/ci/templates` and the upstream license. To rebuild it, run [`scripts/generate-ce-ci-templates.sh /path/to/gitlab-foss`](../scripts/generate-ce-ci-templates.sh) from the repository root. You need Bash, Git, tar, Info-ZIP (`zip`), GNU Findutils and GNU Coreutils.
- See the [project API template sources](../src/v4/templates/SOURCES.md) for the origin and separate license notices of the built-in templates.
- The [CE page and asset inventory](quality/ce-frontend-owners.md) links to the upstream controllers, routes and JavaScript entry points behind the browser scenarios.

## Personal access token pages

GitCrab can use GitLab CE’s original scripts to list and create personal access tokens. To test these pages, prepare the `profile` package from a running container named `gitlab-ce` using the [pinned CE image](ce-assets.md). Extract it into a new directory that the GitCrab service account can read.

```sh
bash scripts/prepare-stock-ce-assets.sh gitlab-ce ce-profile-assets.tar.gz profile
mkdir ce-profile-assets
tar -xzf ce-profile-assets.tar.gz -C ce-profile-assets
export FORGE_STOCK_ASSETS_DIR="$PWD/ce-profile-assets"
```

For this partial package, leave `FORGE_REQUIRE_CE_ASSETS` unset. Restart GitCrab with the environment above and open `/-/user_settings/personal_access_tokens`. The scripts use GitCrab’s API to read token data and manage tokens. The package also includes GitLab’s original file viewer assets.

See the [profile asset checksums](../scripts/ce-19.6.2-profile-assets.json) and [packaging script](../scripts/prepare-stock-ce-assets.sh). For a native installation, use the [complete browser package](ce-assets.md).
