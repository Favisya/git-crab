# Recover E8 Forge data on CE 19.6.2

Use this converter only for the synthetic [E8 exchange](../exchange.md).
Version 1 accepts the round A shape in [shape.v1](shape.v1), SQLx migration
284, 285 or 286, the private E7 projects and the loopback integration. It requires the
Forge SQL dump and matching archive from the same fenced run. It reads no
request log. Production data and other source shapes remain unsupported.

[Repository checks](repository-state.sql) supplement the fixed counts. A
completed measurement or a pending refresh must cover each populated repository.
CE recomputes all three. The original 79 pushes grow to 81 when the revocation
case runs. The extra pair must create and remove the same temporary branch at
the main commit, first as the temporarily elevated user and then as Owner.
The branch must be absent at the fence. The importer compares every event
and author after replay, including the deletion with a null destination.

Migration 286 checkpoints include three project visits. The Owner visited the
UI project, and the Reporter and Developer each visited the Git project.
Earlier captures include only the Owner visit. Check the accounts and projects
before conversion and compare the entire mapped history including timestamps
inside the CE transaction. Reject a partial replay or an extra visit.

The CE post-receive worker protects `main` on the first push. The importer
polls for exactly one such rule before applying additional protections.
It aborts for a missing, duplicated or mismatched rule. Simultaneous creates
in the worker and the API produced a duplicate during run `e787bab91c`.

## Disposable lab

Set `CE_REVERSE_CONTAINER` to the disposable container name and `PRIVATE`
to a private scratch directory outside the checkout.

Use a private Omnibus FOSS container running image
`sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831`.
The E8 lab maps container port 8080 to 127.0.0.1:3457. Stop its proxies,
Registry, clients and Forge writers first. Run the E8 fence once to leave
only PostgreSQL running. Start at the second block if the exchange already
fenced this instance.

```bash
export E7_CE_CONTAINER="$CE_REVERSE_CONTAINER"
bash tools/e8/fence.sh --stop-synthetic "$PRIVATE/new-fence"
```

Set `CHECKPOINT` to the private exchange directory with `direct/forge.sql`,
`forge.tar` and both SHA256SUMS files. Set `E7_LABEL` to the original run ID.
Point `E7_REGISTRY_BIN` at the pinned GitLab Registry v4.43.0-gitlab binary.
The test host used PostgreSQL 17.12 tools, Node 24, jq 1.7, Git 2.56,
Git LFS 3.6, OpenSSH, OpenSSL, curl, Docker, GNU tar and unzip. Run as
a non-root user with the PostgreSQL binaries on PATH. Keep the private
directory throughout the rehearsal and round B.

```bash
umask 077
export FBASE="$(mktemp -d /dev/shm/reverse.XXXXXXXX)"
export PGHOST="$FBASE" PGPORT=18559 PGUSER=bench PGDATABASE=postgres
export CE_REVERSE_URL=http://127.0.0.1:3457
bash tools/e8/reverse/fixture.sh --fresh-synthetic
bash tools/e8/reverse/driver.sh rehearse
jq -e '.complete and .reconciled and .restarted and .original_isolated' "$FBASE/proof.json"
```

The fixture saves the two old database OIDs and hashes the fenced storage.
It disables connections to those databases, renames them and places the
original repositories, uploads, shared files, SSH grant list and Redis dump
under a root-only directory. It creates a new CE schema with system accounts
and zero projects. Use a fresh container or the rotation below for a new run.

`prepare` restores the source on a private Unix socket. `import` reads that
copy in read-only transactions. It creates accounts, assigns observed access,
copies Git objects and LFS, and reconstructs application state. It imports
existing CI history through CE models without running jobs. It retains the
completed delivery, recomputes two repository measurements and keeps one
notification in `queue-receipt` without sending it. Keep this file with the
private recovery state. E8 does not deliver mail.

`rehearse` stops the first import after access restoration with status 75.
It then runs two imports and compares IDs. To retry before client writes,
keep the private directory and run `bash tools/e8/reverse/driver.sh import`
with the destination Registry stopped. An unexpected partial object or
mapping mismatch requires a new disposable lab from the same checkpoint.
Never repeat an import after admitting round B writes.

`verify` starts the recovered Registry on 127.0.0.1:18567, restarts Puma,
and checks the recovered data with Git and HTTP clients. The negative checks
change private copies of actual responses. They reject a foreign marker, lost
LFS payload, extra grant and duplicate delivery. Use the paired driver for
inherited edits, deletions and durability after another restart.

Keep credentials, `map.json`, `relations.json`, `push.map`, `queue-receipt` and
the Registry map private. CE uses new passwords and PATs. Original sessions,
password hashes, token digests and host keys never grant access to CE.
The public SSH keys keep their original owners. The recovered external
wiki URL comes from the authenticated encrypted integration. The lab disables
signup and permits the loopback callback on port 39623.

After both clients finish, stop external services, fence the target and
restore the previous lab. Keep the converted databases and storage isolated.

```bash
export E7_CE_CONTAINER="$CE_REVERSE_CONTAINER"
export MAP="$FBASE/map.json" CE_REVERSE_CREDS="$FBASE/creds.json"
bash tools/e8/reverse-registry.sh stop
bash tools/e8/fence.sh --stop-synthetic "$PRIVATE/converted-fence"
bash tools/e8/reverse/fixture.sh --restore-synthetic
pg_ctl -D "$FBASE/db" -m fast -w stop
```

## Evidence

[Run e7a1ae1942](https://github.com/git-rust/git-rust/blob/6d9bbdbe/docs/quality/e8-forge-to-ce.json) used the component
commands in stages. We retried interrupted conversion phases and verified
the recovered service after restart. We also restored the same source into
a second private database and confirmed rejection of a wrong label and a
missing LFS object. The source restore took 2.227 seconds. Repeating the core
import took 40.551 seconds, excluding CI and package conversion. Puma needed
125.471 seconds to serve the owner API after restart. Development pauses
prevented a continuous end-to-end recovery measurement. The [clean recovery](../../../docs/quality/e8-forge-to-ce.json) for
`e76200840a` used the Forge release from `d92b5e67`. The first B client
process stopped during browser timing. Its target and samples were parked.
The next conversion verified the original SQL and storage digests and used
a new target. The full import after the interruption control took 213.190 s.
A second import took 125.622 s and the identifier map was identical. CE
served the owner API 98.247 s after starting the Puma restart. These numbers
include only individual conversion phases. The paired report accounts for
both targets, client writes and resource measurements.
The direct database swap remains blocked by incompatible schemas.

## Two rounds on the same isolated Omnibus installation

The previous lab must already be parked by `--fresh-synthetic`.
For a new measurement, fence the active lab, choose a new empty private
`FBASE` and set `PGHOST=$FBASE`. Run the following to provision empty CE for A.

```bash
E8_SLOT=a bash tools/e8/reverse/fixture.sh --rotate-synthetic
```

This starts the built-in Registry with a fresh database and starts logrotate.
Run A and save the checkpoint. Fence the active services, set a new
`FBASE` and `PGHOST`, and export the actual round A `E7_LABEL` for the
conversion. A provisional label used to provision A can differ from this ID.

```bash
E8_SLOT=b bash tools/e8/reverse/fixture.sh --rotate-synthetic
bash tools/e8/reverse/driver.sh rehearse
```

Each rotation isolates the current databases and storage, including live CI
traces if present. For B use the paired standalone Registry instead of the
built-in daemon. After B, use the restore procedure above to bring back the
first two database OIDs and original storage. The retired synthetic databases
stay closed to connections. Migration 285 permits inherited LFS defaults.
The converter requires an enabled effective policy for each of the four
projects and rejects any explicitly disabled policy.

Migration 286 records the original CE issue import source. Round A creates
all three issues locally. The source counts reject any issue import receipts
and the converter checks that CE returns `imported=false` and `imported_from=none`.

## Identifier checks

The first recovered read passed on `e7a1ae1942`. The next CI write exposed
a stale per-project allocator despite valid global IDs. The operator repaired
the synthetic counter before continuing that run. Existing pipelines and jobs
retained their IDs. The importer now tracks the last pipeline IID and probes
the next CE allocation in a rolled-back savepoint. Before client writes,
`sequences.sh` checks 32 database sequences and four scoped allocators,
including the deleted work item IID. The fresh preflight on
`e76200840a` verified 23 as the next pipeline IID. The paired workload then
ran the two warm-up pipelines on top of that history.

### Retry after an interrupted client run

Fence the disposable CE instance again. Check that the previous B client,
Runner, proxies, registries and converted Forge have stopped. Keep the
interrupted samples and both private target directories separately. Preserve
the original A files and their digests. Never replay the measured writes
against targets that have already accepted them.

For a fresh rebuild from the same A checkpoint, set `E8_B_ATTEMPT=2` on
the second invocation of the paired driver. The fixture checks that the
previously parked A databases remain closed and that their storage exists.
It parks the interrupted B databases and storage in a new slot. The
suffix accepts one digit from 2 through 9 and rejects a slot already in
use. A successful retry supplies its own timing window and comparison.
