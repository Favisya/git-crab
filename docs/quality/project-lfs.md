# Project Git LFS policy

[#310](https://github.com/git-rust/git-rust/issues/310) · [Rust checks](../../tests/server/lfs_policy.rs) · [migration guide](../migration.md)

The [CE project model](https://gitlab.com/gitlab-org/gitlab-foss/-/blob/1d622aeef067af01274e9569ac3760c8c15c7e1d/app/models/project.rb) uses its own Git LFS flag if one exists. Otherwise it reads the immediate namespace. A [group](https://gitlab.com/gitlab-org/gitlab-foss/-/blob/1d622aeef067af01274e9569ac3760c8c15c7e1d/app/models/group.rb) has its own setting and defaults to the server setting. These checks use the default enabled CE server.

## Before opening writes

A Git bundle carries no LFS setting. Export the group settings and save the authenticated project owner's full `GET /api/v4/projects/:id` response at the same write boundary. A simple project listing omits the flag. After importing the account, namespace and Git refs, apply the project policies before starting the server.

```sh
forge-server import-project-policies --owner lfstest --name policy \
  --source-project 13 --source /private/project --project-api /private/policy.json
```

Check `fields.lfs_enabled` in the report. Require a boolean source value and a matching target. The REST snapshot records the effective value, so the import pins that value on the target project. It cannot distinguish an inherited result from an explicit override. A replay preserves subsequent local edits. Stop if the snapshot omits the flag, a receipt conflicts or the current target differs. An imported disabled group supplies the disabled default for projects without overrides. Existing Forge projects with no project or group override keep working after the migration.

## Repeat the checks

Use the PostgreSQL and Git tools in [CONTRIBUTING.md](../../CONTRIBUTING.md). The first command uses temporary databases. The second requires three distinct, disposable CE users. The owner needs group creation permission. Supply their PATs through `QA_TOKEN`, `QA_PEER_TOKEN` and `QA_OUTSIDER_TOKEN`, with API and Git read/write scopes.

```sh
cargo test --locked --test server lfs_policy -- --ignored --test-threads=1
FORGE_TEST_CE_URL=http://127.0.0.1:3457 \
  cargo test --locked --test server lfs_policy::lfs_setting_and_transfer_permissions -- --ignored
```

The paired check follows each server's advertised Basic Transfer URLs. It reuses issued URLs after disabling LFS and after removing the Reporter. A successful batch response alone cannot establish that the object bytes remain available to authorized readers.

## Acceptance checks for [#52](https://github.com/git-rust/git-rust/issues/52)

The paired test uses fresh private projects and the same assertions on both servers. The server under test advertises the object URL, which differs between CE and Forge. The test checks the HTTP decision and downloaded bytes.

| Operation | Expected result |
| --- | --- |
| New personal project | The owner and Reporter see `true`. An outsider receives 404. |
| New project in a group with LFS off | A missing project override follows the group's off → on → off changes. Explicit overrides stay fixed. A fresh subgroup defaults to on. |
| Group project list | The full view agrees with individual project responses. The simple view omits the field. |
| Owner with LFS on | Upload and download batches return 200. Object PUT and GET return 200. The bytes match. |
| Reporter with LFS on | Downloads succeed. Project edits, upload batches and object PUT return 403. |
| LFS off | Owner, Reporter and outsider receive 404 for both batch operations and both previously issued object URLs. |
| Re-enable, then remove the Reporter | The same bytes return before removal. All four transfer operations return 404 after removal. Outsiders receive 404 throughout. |

This check covers project access on an LFS-enabled server. Instance-wide shutdown, replication between forks, and parity of Git pre-receive checks for missing objects or locks have separate behavior. Disabling LFS retains the stored objects.

## Results on 2026-12-14

The paired Rust test passed against GitLab FOSS CE 19.6.2 (`1d622aeef06`) and Forge. The local checks used Forge code `450de556` on `43ffce08` in a shared diagnostic build that also included #309, #311, #314 and #315. The server SHA-256 was `2ba7af742ebc29e3a9d3dad7563f4b1f8ea7ae16612e2d6c777a901d749ae94d`. The targeted Rust tests ran with cached dependencies.

- **Existing installation.** Forge `c458583b` omitted the field on a new private project and rejected the group setting with 422. After upgrading the same database and repository, the existing project retained its ID, path and LFS bytes. The field was true. Setting it to the string `"false"` immediately denied the old object URL with 404.
- **Migration.** The full authenticated CE response for a private project inheriting a disabled setting produced a matched receipt with source and target both false. After a server restart, the owner saw false and the previously allowed upload batch returned 404. The Rust import test also verified inheritance from an imported disabled group, persistence of an explicit project edit and a `local_value_changed` report on replay.
- **Repository files.** With LFS enabled, raw file and tar archive reads returned the content. With LFS disabled, they returned the pointer, the archive ETag changed, and a new file matching the LFS filter was committed as ordinary bytes. Re-enabling restored reads of the existing content.
