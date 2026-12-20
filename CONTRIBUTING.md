# Contributing to GitCrab

Choose an acceptance criterion from a [GitCrab issue](https://github.com/git-rust/git-crab/issues). Create a branch with the issue number in its name and open a pull request against `main`. Link the issue in GitHub’s **Development** section. Use `Refs #N` for partial work and `Closes #N` once you have verified all the criteria.

For compatibility changes, run the same scenario on GitCrab and [GitLab FOSS CE 19.6.2](docs/upstream.md) with separate test data. Report the commit SHA you tested, the roles you used and the outcome on each server. Include a test result or a focused regression test for any change in behavior.

Keep permission checks close to the write and reuse existing checks. If a concurrent update could change the result, check again inside the transaction or while holding the lock. Verify that existing data still works and that users can retry failed operations safely.

## Rust checks

From the repository root, run formatting checks, Clippy and the test suite with the Rust version in [rust-toolchain.toml](rust-toolchain.toml).

```sh
./scripts/check-rust
```

To check one package, pass its name. For example, run the CE web adapter checks with `./scripts/check-rust forge-ce-web`.

## Integration and browser tests

Add the PostgreSQL server and client tools to `PATH`, including `initdb`, `postgres`, `pg_isready`, `pg_dump` and `pg_restore`. The tests create a temporary PostgreSQL instance.

Run the same local integration tests as Quality, including the interrupted import and restore rehearsal.

```sh
paired=migration_rehearsal::rollback::replay_confirmed_writes_after_a_crash
cargo test --locked --test server -- --ignored --skip "$paired"
```

The separate crash replay writes to an isolated GitLab CE 19.6.2 instance and schedules deletion of its test project. Set `FORGE_TEST_CE_URL` to the disposable server's loopback HTTP origin and supply its operator token through `QA_TOKEN`. Never use a production instance. Run the following command in that environment and confirm that one test passed.

```sh
cargo test --locked --test server -- --ignored --exact migration_rehearsal::rollback::replay_confirmed_writes_after_a_crash
```

GitCrab keeps the `forge-server` Cargo target and `FORGE_BIN` variable for compatibility with existing scripts. To use the installed command name in a local build, link the debug binary as `gitcrab`.

```sh
cargo build --locked --bin forge-server && ln -sf forge-server target/debug/gitcrab
FORGE_BIN="$PWD/target/debug/gitcrab" python3 tests/smoke.py
```

For the browser and API client checks, install Playwright for Python, Chromium and `python-gitlab`. Set `CHROMIUM` to the local executable.

```sh
FORGE_BIN="$PWD/target/debug/gitcrab" CHROMIUM=/usr/bin/chromium \
  python3 tests/smoke.py --browser --gitlab-client
```

Write new tests in Rust or use [upstream GitLab QA scenarios](tests/compat/README.md). For existing Python tests and scripts, run `ruff check --no-cache tests scripts` with Ruff 0.17.6.

## Frontend

Run `npm --prefix frontend run upstream` to check out the matching GitLab CE sources. The [frontend guide](frontend/README.md) traces a page from its Haml template and Vue entry point to GitCrab's Rust handlers and browser test. Rebuild the server after changing embedded HTML or the CE archive. Verify the archive with `python3 scripts/package-ce.py`.

After changing the component build in `frontend/src`, rebuild `web/gitlab-ui/` and include the generated changes in your pull request. CI compares the build output with the checked-in files.

```sh
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
```

## Dependencies and secrets

- After changing Rust dependencies, run `./scripts/check-dependencies` with cargo-deny 0.22.2.
- Use a full clone and Gitleaks 8.30.1 to scan the Git history with `./scripts/check-secrets`.
- Preserve [source attribution and license notices](docs/upstream.md) when updating third-party files.

See the [quality workflow](.github/workflows/quality.yml) for the checks that run on each pull request.
