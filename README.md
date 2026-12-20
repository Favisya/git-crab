# <img src="web/shell/gitcrab.svg" alt="" width="48" height="48" align="middle"> GitCrab

GitCrab is a self-hosted Git server written in Rust. It runs on a single node with PostgreSQL. It supports Git over HTTP and SSH, private projects, groups, roles, issues, merge requests and a subset of CI/CD.

We test against [GitLab FOSS CE 19.6.2](docs/upstream.md). **Keep production data on your existing server.** Full migration, rollback, access parity and performance still need verification. Use an isolated database and disposable repositories for evaluation.

[Contribute](#make-your-first-contribution) · [Compatibility roadmap](https://github.com/git-rust/git-crab/issues/22) · [Quality checks](https://github.com/git-rust/git-crab/actions/workflows/quality.yml) · [Get help](SUPPORT.md) · [Report a vulnerability](SECURITY.md)

## Try GitCrab

**Release candidate [0.1.0-alpha.1](CHANGELOG.md).** Check [GitHub Releases](https://github.com/git-rust/git-crab/releases) for availability before using the [Linux archives](docs/linux.md) or [signed images](docs/releasing.md#verify-a-download). The Docker Hub `latest` tag can point to an older build.

### Run from Docker Hub

Use [Docker Compose](deploy/dockerhub.md) to start GitCrab and PostgreSQL with persistent volumes on Linux amd64 or arm64. The [published tags](https://hub.docker.com/r/ruthercode/gitcrab/tags) identify each release by its full commit ID.

### Run locally on Linux with Bash

Install the [pinned Rust toolchain](rust-toolchain.toml), Git, `flock`, and PostgreSQL. Start PostgreSQL and use a local role that can create a database. Adjust the socket directory for your installation.

```sh
cargo build --locked --bin forge-server
ln -sf forge-server target/debug/gitcrab
createdb gitcrab
export DATABASE_URL='postgresql://localhost/gitcrab?host=/var/run/postgresql'
target/debug/gitcrab create-user alice
read -rs -p 'Browser password (at least 12 characters) ' password
printf '\n'
printf '%s\n' "$password" | target/debug/gitcrab set-password alice
unset password
target/debug/gitcrab serve --repos ./repositories
```

Save the token printed by `create-user`. Use the password you set for [browser sign-in](http://127.0.0.1:3030/users/sign_in). Use the token when curl and Git ask for a password. In another terminal, check readiness and create a project.

```sh
curl --fail http://127.0.0.1:3030/health/ready
curl --fail --user alice --json '{"name":"demo"}' http://127.0.0.1:3030/api/projects
git clone http://alice@127.0.0.1:3030/alice/demo.git
printf '# Demo\n' > demo/README.md
git -C demo add README.md
git -C demo -c user.name=Alice -c user.email=alice@example.test commit -m 'Initial commit'
git -C demo push -u origin HEAD:main
```

## Make your first contribution

Browse [unassigned first issues](https://github.com/git-rust/git-crab/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22+no%3Aassignee) or [requests for help](https://github.com/git-rust/git-crab/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22). If the lists are empty, you can still improve a setup instruction or [report a reproducible difference from GitLab CE](https://github.com/git-rust/git-crab/issues/new?template=compatibility.yml).

The [contributing guide](CONTRIBUTING.md) walks you through a first PR, including a check you can run with just Python. Please follow our [code of conduct](CODE_OF_CONDUCT.md).

## Deployment and compatibility

The default build embeds the [GitLab CE 19.6.2 frontend](docs/ce-assets.md). GitCrab serves the assets, navigation and supported CE pages from the same origin. See the [frontend guide](frontend/README.md) to open the pinned Vue sources and trace a browser request through the Rust handlers. The [reference environment](docs/ce-web.md) runs a separate GitLab CE server for comparison.

The installed command is `gitcrab`. The Cargo target and existing `forge-server` executable, `FORGE_*` settings, database names and stored identifiers remain compatible with earlier deployments. GitCrab preserves GitLab protocol names, import formats, client interfaces and upstream attribution.

- [Feature support, known gaps and migration checklist](docs/compatibility.md)
- [Operations, Compose and backups](docs/operations.md)
- [Deploy a published image behind an HTTPS proxy](deploy/README.md)
- [Migration rehearsal](docs/migration.md)
- [Report an issue](https://github.com/git-rust/git-crab/issues/new/choose) or [an accessibility barrier](ACCESSIBILITY.md)

## License

GitCrab code is available under the [MIT license](LICENSE). Third-party components retain their own licenses. See [upstream sources and notices](docs/upstream.md).
