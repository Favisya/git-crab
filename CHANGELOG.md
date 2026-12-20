# GitCrab changelog

Entries describe candidates until they appear in [GitHub Releases](https://github.com/git-rust/git-crab/releases).

## 0.1.0-alpha.1

First alpha for isolated evaluation of a single-node Git server. Start with an empty PostgreSQL 17 database and disposable repositories.

- Run Git over HTTP or SSH, manage projects and groups, and try issues, merge requests and a subset of CI/CD.
- Choose a [Linux archive](https://github.com/git-rust/git-crab/blob/v0.1.0-alpha.1/docs/linux.md) or [Docker Compose](https://github.com/git-rust/git-crab/blob/v0.1.0-alpha.1/deploy/dockerhub.md) on amd64 or arm64. The embedded UI covers a subset of CE pages. The separate CE web adapter stays in the image.
- [Verify](https://github.com/git-rust/git-crab/blob/v0.1.0-alpha.1/docs/releasing.md#verify-a-download) the archives, SPDX inventories, checksums and signed provenance. Pin Compose to an index digest below.

GitLab FOSS CE 19.6.2 is the comparison target. Browser, permissions, Runner, import and recovery coverage remains partial. Keep production traffic on the existing server. Follow the [compatibility checklist](https://github.com/git-rust/git-crab/blob/v0.1.0-alpha.1/docs/compatibility.md), [upgrade and restore rehearsal](https://github.com/git-rust/git-crab/issues/41) and [migration decision](https://github.com/git-rust/git-crab/issues/55). Before upgrading, restore a backup to fresh volumes and check access and repository contents. Recover the previous application together with its matching database and files.

Maintainer and contributor — [Paul (@Ruthercode)](https://github.com/Ruthercode). See the [commit history](https://github.com/git-rust/git-crab/commits/v0.1.0-alpha.1/) and [upstream credits](https://github.com/git-rust/git-crab/blob/v0.1.0-alpha.1/docs/upstream.md).
