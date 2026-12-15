# Returning a migrated project to GitLab CE

[Issue #51](https://github.com/git-rust/git-rust/issues/51) · [Rust rehearsal](../../tests/server/migration_rehearsal/rollback.rs) · [Recorded run](ce-rollback.json)

## Scope

We used GitLab FOSS CE 19.6.2 at `1d622aeef067af01274e9569ac3760c8c15c7e1d` and native Forge on one host. The owner used separate credentials behind one fixed loopback HTTP address. Git and API clients kept their URLs through both switches. One synthetic private project had no other members, shared runners, schedules, inbound email or integrations. The test added one local webhook on Forge.

Use a disposable CE installation on loopback. Supply `QA_TOKEN` through the environment for a test owner who can create and retire private projects, push code and set API pipeline variables. The test creates a random project in that user's namespace and requests its deletion even after an assertion failure. CE can defer physical deletion. The temporary Forge instance needs Git, curl and the PostgreSQL server and client tools from [CONTRIBUTING.md](../../CONTRIBUTING.md). Use a local test socket directory that PostgreSQL can open.

```sh
export FORGE_TEST_CE_URL=http://127.0.0.1:3457
cargo test --locked --release -p forge-server --test server \
  migration_rehearsal::rollback:: -- --ignored --nocapture --test-threads=1
```

The two tests exercise the paired rehearsal and the Runner pause/timeout regression. The rehearsal prints a JSON line on success. Use a fresh project for each run. Replaying into a partially populated destination requires reconciliation first.

## Measured boundaries

On December 14 we ran the [two tests at 2c7e6d46](https://github.com/git-rust/git-rust/blob/2c7e6d46104382ef0aaedab8afd051ae1b83877b/tests/server/migration_rehearsal/rollback.rs) against Forge `c458583bd06fbd9d09de7af7703b442b88af0ba2`. The release binary had SHA-256 `2fef089b756fe4099d9cdaa540ba37f435529ad2c4395ca8ae6f697b02444986`. We compiled a focused Rust test harness against the existing binary to share the same executable with the other cutover checks. The Cargo command above selects these tests in a normal checkout.

| Project 884 with one HTTP endpoint | Observed result |
| --- | --- |
| Return after failure of the archived canary | 3.233 s to the first verified read on reopened CE. The project ID, path and original branch OID matched. |
| Return after acknowledged client writes | 17.528 s from the start of the Forge freeze to verified CE reads. The interval included 3.228 s from process stop through export and the second stop. |
| Recovery point | Zero lost logical writes out of eight. Both branch updates, the tag, generic file, issue, MR, CI creation and CI cancellation survived. |
| Webhook | Two delivery attempts with one event ID and one body digest. The final queue held zero pending deliveries. |
| Access | The owner could write on the selected project after reopening. Anonymous users could read none of the five private resources. The pipeline list returned 401 on Forge and 404 on CE. |
| Identity | CE retained the project ID and both issue and MR IIDs. CE assigned fresh global IDs for the issue, MR, pipeline, job, package and package file. |

Two independent checks ran concurrently on the same host and release. Their measurements apply to separate synthetic projects.

* **Official GitLab Runner 19.6.0.** We created an API pipeline on Forge, ran the build and verification jobs, stopped Forge and replayed the same command against the same Git SHA on CE. The verification job consumed the first ZIP. CE reproduced both file hashes in 23.613 s from Forge stop. The ZIP containers and traces had different bytes. Looking up the operation marker again found the existing pipeline without a duplicate POST.
* **OCI registry.** The owner published one image to the Forge registry. We fetched the manifest by tag and digest and copied the downloaded manifest, configuration and layer to the CE registry. Both publications returned 201, and all bytes matched. A Reporter could fetch both blobs and the manifest and received 401 on upload. An outsider received 401 on read. CE initially refused project deletion with 400. CE then returned 204 for each of the three token revocations and account removals. A follow-up project search found no matching project. We did not check physical garbage collection.

We used the existing local Runner and registry fixtures for these two checks. The Rust test command measures the project rollback and checks Runner settings. It does not rerun these additional fixtures.

## Procedure

1. Seed CE with a commit on `main`. Archive the project, record its ref and clone a bare copy. Require the dry-run SHA-256 for both `import-repository` and `--verify-target`. Keep the CE project ID and path. Before letting clients use the imported project, archive it too. Verify that the owner cannot create issues, start API pipelines, upload packages or push a new branch on either archived project.
2. **Before client writes**, route the address to the archived Forge copy. Check the ID, path, visibility and refs. Kill the canary process and check that its listener is gone. Move the address back to CE, check the project ID and old ref, unarchive and verify the ref again. The first interval starts at the canary stop and ends at this read.
3. Fence CE again. Start Forge and verify that the archive flag survived the restart. Switch routing before reopening writes. Advance `main`, push `topic` and tag `proof` atomically, upload one generic package file, start and cancel an API pipeline, open an MR and create an issue. A unique job tag keeps the verification job off active runners. Record the pipeline marker before archiving because Forge requires write access to read its variables.
4. **After acknowledgements**, hold the issue webhook response. Start timing before archiving Forge. Probe denied writes again. Kill Forge with one delivery pending and no event record. Check that the listener closed, restart into the archived state and accept the retry only if it has the same body, webhook ID and idempotency key. Expect an empty delivery queue and one recorded attempt after acknowledgement. An external receiver must deduplicate deliveries by ID.
5. Read the source through Git and REST. Clone the refs and run `git fsck --strict`. Stop Forge and check its listener and queue again. Switch the address to the archived CE project. Require the original ref, zero issues, MRs, pipelines and packages and no receiving webhooks. Keep other clients out. Unarchive CE, push the three refs atomically without force, upload the bytes read from Forge and replay only the four acknowledged API commands in order.
6. Compare list counts, owner names, states, IIDs, relationships to Git SHAs, CI source, job and package digest. Record the ID mapping and check anonymous access on both sides. The second interval ends after verified CE reads. A disagreement, queued delivery, additional write, unexpected pre-existing object or access grant fails the test.

The test operator is the only client. The private project archive and process stops fence these specific operations. [#49](https://github.com/git-rust/git-rust/issues/49) covers installation-wide write isolation and the TLS and SSH endpoints. Production operators must also hold unrelated writers and outbound side effects during replay. Keep the write gate closed if CE has diverged from the saved checkpoint. Resolve partial attempts against the journal before retrying. Never re-run non-idempotent deployments, deliveries or external jobs on the strength of a pipeline marker alone.

## Earlier, independent checks

These December 3 runs used the same CE revision and different native binaries. The intervals measure different operations. We did not add them together.

| Forge revision or binary | Rehearsal | Result |
| --- | --- | --- |
| `1a30bb9` | Git HTTP and LFS | A new commit invalidated the initial import plan. The final snapshot retained three refs. Cutover took 2.276 s, return before writes 0.356 s and recovery after an atomic branch and tag update 1.713 s. All four refs matched after recovery. |
| `a425343` | Shared-address read recovery | Project 93 retained HEAD, three branches, its CI ZIP, 69 LFS bytes and the OCI manifest, configuration and layer. The proxy denied five write probes per phase in CE, restored Forge and CE again. |
| `a425343` | Shared-address write recovery | Project 123 kept its numeric URL. One replayed commit `abd7ea3298f76956b6b88479693cd9be0a28bbd1` and one issue retained the parent, file digest, title, description, author, IID and creation time to CE precision. CE assigned issue ID 27 in place of 1. |
| `1a30bb9` | Issue and MR history | Six commands survived a hard stop, including both comments, both closures and the issue–MR link. Verified CE reads took 5.285 s. CE assigned new IDs and timestamps and returned an MR closure time absent from the source response. |
| `6378178` | Generic package | Two files in version 2.0 returned to project 66 in 2.065 s. A matching path and SHA-256 suppressed a second upload. A digest mismatch blocked it. The Developer could publish again. The Reporter could read both files and received 403 on upload. |
| SHA-256 `17db220a95e08b31ac3494232b5864228b98f0be9d7a9143d16312a1d19e9bfc` | OCI | The CE registry accepted the exact configuration, layer and manifest. Reads by tag and digest matched `sha256:48eed7adf19b65c82f80a670d49712aab2ef634b9e86ada1171a8dc29a442799`. The Reporter could pull and received 401 on upload. An outsider received 401 on pull. |
| `e81b100` | Official Runner 19.6.0 drain | On both sides a job in progress completed and published its artifact after pause. The second job stayed pending until explicit cancellation. Archived projects rejected a new API pipeline with 403. |
| `1a30bb9` | CI commands | Creating and canceling a two-job pipeline with the same author, ref, SHA, source and two variables took 1.597 s to replay. Two POSTs with the same idempotency key created separate CE pipelines. Check the project, ref, SHA, source and marker before replay. Stop on ambiguous matches. |
| `1a30bb9` | Official Runner 19.6.0 execution | Two separate deterministic replays took 11.237 s and 13.781 s. The second job consumed the first job's artifact. Both unpacked files matched SHA-256 `67a43dda6a5da2b461f71189f81ec4a0c2ac45611586665875924cdda5892e6e`. ZIP bytes, job traces, timestamps, IDs and pipeline IIDs changed. |

These checks do not establish an exact history transplant, bulk OCI index recovery, an instance-wide RPO or an instance-wide RTO. The paired test exercises command replay for these controlled effects. It cannot certify direct interchange of the two databases in [#304](https://github.com/git-rust/git-rust/issues/304).
