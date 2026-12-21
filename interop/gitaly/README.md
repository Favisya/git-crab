# Compare the Rust Gitaly adapter with GitLab CE

Use `forge-gitaly` to handle selected read and write RPCs for one bare repository. The adapter forwards other requests to the original Gitaly server. Run these checks from the GitCrab root against a [disposable GitLab CE 19.6.2 container](../../docs/ce-web.md) with Gitaly `19.6.2-g0682947`.

Build a Linux executable for the container's architecture. Set `GITALY_BIN` if Cargo writes the binary outside `interop/gitaly/target/debug/`.

```sh
git submodule update --init tools/ce
cargo build --locked --manifest-path interop/gitaly/Cargo.toml
```

## Read commits and history

Set `CE_CONTAINER` to the container name. Set `FIRST_REPO` and `SECOND_REPO` to two distinct repository paths relative to the container's storage root. Use `PROJECT_PATH` for the first project's namespace and slug. Give the first project at least two commits on `main`, a file in its root commit and a tracked `README.md`. Include `README` in a commit title for the message search. The second project needs a valid `HEAD`.

```sh
GITALY_TEST_REF=refs/heads/main bash tools/ce/gitaly/gitaly_lab.sh \
  "$CE_CONTAINER" "$FIRST_REPO" "$SECOND_REPO" "$PROJECT_PATH"
```

The script compares responses over a trusted Unix socket and a token-authenticated socket. The optional last argument adds checks through Rails. To include the original commit-list GraphQL query, set `GITALY_GITLAB_SOURCE` to the [pinned source checkout](../../docs/upstream.md). Use a private project with at least three commits and a word of three or more letters in the latest commit title.

## Write branches and tags

Use a private first project and set `PROJECT_ID` to its numeric ID. Set `OWNER` to the owner’s username and `PEER` to a test user with no project access. Prepare a `race` branch one commit ahead of the default branch. The script uses the original CE hooks and changes temporary refs to check concurrent creation, fast-forward updates, protected refs and deletion.

```sh
GITALY_TEST_OWNER="$OWNER" GITALY_TEST_PEER="$PEER" GITALY_TEST_RACE_REF=refs/heads/race \
  bash tools/ce/gitaly/gitaly_branch_lab.sh "$CE_CONTAINER" "$FIRST_REPO" "$PROJECT_PATH" "$PROJECT_ID"
```
