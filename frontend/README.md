# GitCrab frontend

The server ships the original GitLab FOSS CE 19.6.2 browser assets in [web/ce.zip](../web/ce.zip). See [verification and packaging](../docs/ce-assets.md). The Rust handlers provide the page metadata, permissions, initial data and HTML normally supplied by Rails. Use the original entry point and its Rspack dependency order when adding a page. Keep GitLab code unmodified.

Some workflows still use individual CE components with GitCrab API adapters, including the repository editor, CI forms and settings. The steps below rebuild those components in `web/gitlab-ui/`. They do not rebuild the CE distribution.

## Build and verify the embedded UI

Use Node.js 22.12 or later and npm. Run these commands from the repository root. Replace `/path/to/gitlab-foss` with a Git checkout that contains the [pinned GitLab commit](../docs/upstream.md).

```sh
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
node frontend/verify_sources.mjs /path/to/gitlab-foss
```

The last command compares each file in `frontend/vendor/gitlab/`, including the [GitLab license](vendor/gitlab/LICENSE), byte for byte with the pinned commit. Preserve the [third-party notices](../web/gitlab-ui/THIRD_PARTY.txt) in the build output. Test each changed workflow in a browser on both GitCrab and GitLab CE using the [browser comparison guide](../tests/visual/README.md).
