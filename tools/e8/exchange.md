# Test a two-way database exchange

The [paired results](../../docs/quality/e8-exchange.md) distinguish direct schema probes from a two-way conversion and application replay.

Run this on an isolated Linux test machine. Use only a **disposable, entirely synthetic** Omnibus instance. The exchange command creates and deletes projects and a private group, runs shell jobs, stops all Omnibus writers, copies both databases and their storage, and starts the CE services again. The copies contain credentials. Protect them like the original systems. Keep all working directories outside the source tree.

## Set up the lab

Use the [paired workload prerequisites](../e7/README.md) with the pinned amd64 GitLab CE 19.6.2 image. Provide absolute paths in `FORGE_STOCK_ASSETS_DIR`, `GITLAB_RUNNER`, `CHROMIUM`, `E7_REGISTRY_BIN` and `E7_CE_CREDS`. Use the complete [CE browser package](../../docs/ce-assets.md) and four dedicated confirmed users. The owner needs permission to create private projects, groups and project runners. Give each user an API token. Disable outgoing email. Use the same cgroup limits on both sides. Ensure there are no other clients or builds running.

Install Git LFS, jq, OpenSSL, curl, PostgreSQL 17 tools, Node.js, Playwright and pngjs. Both GitLab CE and Forge must allow the exact test webhook origin `http://127.0.0.1:39623`. On CE, add only this address and port to the outbound allowlist during lab setup. Forge receives that setting from the benchmark. The two receivers bind the same loopback port in separate network namespaces. Keep host loopback ports 18446 through 18459 free. Docker publishes only CE's internal port 8080 on 127.0.0.1:3457.

Set `E7_CE_CONTAINER` to the disposable container name. Confirm its identity and supply its full ID separately in `E8_DISPOSABLE_CE_ID`. The driver checks the image, the published port, the resource limits and the set of running services. It checks the ID again before selecting the container for the run.

```bash
docker inspect -f '{{.Name}} {{.Id}} {{.Image}}' "$E7_CE_CONTAINER"
cargo build --locked --release --bin forge-server --example e7 --example e8 --example e8_ci
cargo test --locked --release --example e7 --example e8 --example e8_ci
target=$(cargo metadata --no-deps --format-version 1 | jq -r .target_directory)
export FORGE_BIN=$target/release/forge-server
export E7_EXE=$target/release/examples/e7 E8_EXE=$target/release/examples/e8
export E8_CI_EXE=$target/release/examples/e8_ci
export E8_FORGE_SHA=$(git rev-parse HEAD)
umask 077
lab=$(mktemp -d "$HOME/forge-e8.XXXXXXXX")
export E7_RUN=$lab/run E8_CHECKPOINT=$lab/checkpoint
```

Record the commit that built the server in `E8_FORGE_SHA` if you use a previously built candidate. Put the measured databases and repositories on disk. A separate private tmpfs can hold `E8_CHECKPOINT` if it fits both dumps, the storage archives and the restored PostgreSQL clusters.

## Prepare a fresh pair on a previously used lab

You can keep the earlier checkpoints on a disposable Omnibus host. Give each run a new `E8_LAB_SLOT`. Keep that value through setup, both rounds and restoration. Only use this procedure after restoring the previous lab. Check that the old databases are parked with connections disabled and that there is room for two more databases and their repositories.

Stop the external clients and proxies. Use the same private paths and container ID from setup. Save the original database IDs, storage checksums and Redis snapshot before creating any users.

```bash
export CE_REVERSE_CONTAINER=$E8_DISPOSABLE_CE_ID CE_REVERSE_URL=http://127.0.0.1:3457
export E8_LAB_SLOT=e7$(openssl rand -hex 4)
export E7_LABEL=$E8_LAB_SLOT CHECKPOINT=$E8_CHECKPOINT
export FBASE=$lab/seed
mkdir -m 700 "$FBASE"
export E7_CE_CREDS=$FBASE/creds.json
bash tools/e8/fence.sh --stop-synthetic "$lab/fence-original"
bash tools/e8/reverse/fixture.sh --fresh-synthetic
bash tools/e8/reverse/identities.sh --seed-pair
```

The slot holds the original stores until you run `fixture.sh --restore-synthetic` with the converted CE fenced. The benchmark assigns a separate random run ID. Never reuse the seed directory for a conversion. Keep its credentials private.

## Run both rounds

Use the [isolated CE fixture](reverse/README.md) with the original stores parked, slot A initialized and all Omnibus services running. The driver requires an empty project list and the four confirmed non-admin accounts from the E7 setup. Use a new lab path of fewer than 65 characters and a short checkpoint path for PostgreSQL sockets. Install the [forward converter prerequisites](forward.md). Give the pinned Runner only the trusted synthetic CI file. The shell executor runs locally.

```bash
export E8_LAB=$lab/paired
bash tools/e8/paired.sh
```

If both direct probes completed but conversion has never started, keep the original path variables and run `bash tools/e8/paired.sh --from-checkpoint`. This entry point requires a private lab, a fenced CE with only PostgreSQL running, the matching release digest, both original four-project manifests and intact checkpoint digests. It refuses an existing reader, target or second round. Never rerun a workload over a partially written target.

If a client stops during B, keep those samples as an interrupted run. Revoke the test credentials and fence both targets. Save the B folder, both conversion targets, transfer receipts and logs under a separate private path. Keep the original A directories and digests. Park the stopped scratch reader separately. See [retry after an interruption](reverse/README.md#retry-after-an-interrupted-client-run) before choosing a new rotation slot. For the first retry use `E8_B_ATTEMPT=2 bash tools/e8/paired.sh --from-checkpoint`. Both conversions must run again. Never combine samples from different attempts.

After both conversions, [check the receipt comparison](test-receipts.sh) with `bash tools/e8/test-receipts.sh`. It verifies the original pair, then requires rejection of eight corrupted copies. Only the approved counts and digests from [the comparison](reconciliation.jq) enter the report. Private identifier maps stay in the lab.

Inspect the result even if the command returns nonzero. The benchmark rejects any incomplete direction, missing scenario, access discrepancy or strict budget miss. Recompute the verdict offline with the same version of the evaluator.

```bash
jq '{run_id, passed, transfer_modes, failures, budgets, coverage}' "$E8_LAB/b/results/report.json"
"$E8_EXE" "$E8_LAB/b/results/final.json"
```

For diagnosis, `bash tools/e7/run.sh exchange` runs only A and the direct probes. It leaves the conversion verdict pending. Its output lives under `$E7_RUN/results`. The paired driver keeps a separate `a/results` and `b/results`. If it stops between the two, inspect `forward.log`, `ce.log`, `reverse.log` and the two private conversion proofs. A blocked B must never receive a copy of A's samples.

Keep credentials, requests, logs, dumps, screenshots, service configurations and raw results private. Publish only reviewed aggregates. The lab contains synthetic identity and key material even after the benchmark returns.

## What runs

1. **Round A.** The [E7 clients](../e7/phases.sh) prepare four private projects on each side under a shared random label. That label seeds the LFS object and the issue titles. The clients run concurrent warm-ups, a 60-second idle measurement and a common load window. Both sides must finish each workload before the next one starts. The Registry clients synchronize every operation. See the [resource definitions](../e7/resources.md) for what the counters include.
2. **State checks.** Check all branch OIDs, the CI payload and archived job traces, release bytes, access denials and issue history. The CI payload contains the application's own pipeline ID. Each client checks its own expected bytes. The paired comparison uses the common commit, job names, status and verified artifact reads. Record each side's project IDs, pipeline relationship, work item and distinct origin issue. Update the marker twice, reject a nonmember write, delete another issue and compare the resulting list.
3. **Supplemental checks.** Outside timing, wait for the reopening event in Activity and compare raw RGBA hashes for the same work item at 1450 × 940. The hash includes generated names, relative dates and loading indicators. Inspect both private PNGs before attributing a difference to a product defect. Run each additional [case](coverage.json) in parallel. The LFS client pushes a pointer on the Registry project's first branch and verifies the Reporter's checkout. A separate metadata check tests `lfs_enabled`. The hook receivers check the issue and the event history after delivery.
4. **Fence.** Stop the clients, runners, proxies, native server and separate registries. The [#49 fence](fence.sh) drains CE, records the ready, retry and scheduled queues, checks outstanding authorization events and compares two watermarks. Keep copies of PostgreSQL, Git, LFS, uploads, artifacts, packages, both registries, Redis and decryption material under the private checkpoint directory. Validate SHA-256 before and after the probes. The timing fields cover this lab's freeze, copy and conversion phases. They cannot establish production RTO or RPO.
5. **Direct interchange.** [Restore](direct.sh) each database on a separate socket in a disposable cluster. Confirm the opposite origin title, project count and migration count. Try the Forge startup path on the CE copy. On the other copy, use CE's ActiveRecord migration context and execute the first pending migration SQL in a transaction. The current schema conflicts happen before either target can use application storage. A zero exit from this internal diagnostic means it reproduced both expected migration failures. The benchmark records both directions as blocked. An unexpected migration outcome aborts the driver.
6. **Converted interchange.** After the schema probes, restore the frozen databases again on private sockets. [Convert CE to Forge](forward.md) and [convert Forge to CE](reverse/README.md) in parallel. Both conversions start with clean targets and separate credentials. Record both original SQL digests. Keep the first subset diagnostic separate from the converted results. The paired driver rejects a partial proof, a different database size or live trace recovery from another checkpoint.
7. **Round B.** [Start new client connections](resume.sh) and require two opposite markers, both conversion reports, the original role denials and the inherited object reads. Only then issue keys and enroll runners. Update a marker and delete a snippet created by the other stack. Work on fresh branches and package versions, keep the inherited histories, and check that the issue timeline grows from 44 to 88 transitions. After restarting both applications, verify the changes, old and new deletions and exactly one new webhook response.

For a separate two-version merge request rehearsal with a target branch update and a post-restore push, follow [the history check](review-history.md). It uses fresh copies so the measured Git workloads keep their original refs.

## Check write revocation

The untimed `revocation` case uses the same account and token throughout. On a private project the account first receives 404 for the main branch. The owner grants Developer access. The new member creates a branch from main and reads its commit with `can_push=true`. After a downgrade to Reporter the same commit remains readable with `can_push=false`. Creating another branch must return 403. Removing the member must make both reading and creating branches return 404.

The owner checks that each rejected write left no branch, then deletes the test branch and verifies its absence. Before B writes, the driver checks the restored member lists, denied repository access and the absence of both temporary refs. It repeats these checks for both rounds after restarting the targets. The report requires the expected status sequence on each stack. An identical permission error on both stacks fails the case.

## Check roles and browser actions

The [group case](inheritance.sh) grants access to a private parent, checks the
effective role in a child, tries a downgrade and revokes membership. It removes
the temporary child and schedules deletion of the parent. Both converters carry
the empty top-level group, its sole Owner and its original deletion date. Check
these fields and three denials in B before the writes and again after restart.

The [administration case](administration.sh) uses the lab's CE root token.
On Forge it checks the database path, all four generated accounts and all four
private projects before temporarily granting the synthetic Owner instance
administration. It reads the default project limit, checks that a denied
outsider update left it unchanged, and submits the current value again.
It revokes the grant and verifies that the Owner receives 403. An interrupted
run must remain isolated until the disposable databases are retired.

The [standalone checks](standalone.cjs) edit and restore the Owner's bio using
the CE profile form. They verify the sign-in redirect and reject anonymous
access to the private project and the latest published OCI manifest. This is
part of #50. The README preview and a single push through CI and webhook
delivery still require separate evidence.

The [browser checks](browser.cjs) exercise 14 repository, merge request and
environment pages in English on desktop. The driver validates the required
role, stock page entry, fixture content and the outsider's 404 for each page.
It signs out after each role and checks that the session no longer works.
The disposable CE disables product telemetry. Omnibus advertises HTTP behind
the local TLS edge. On this CE origin only, the client sends POST requests
for `http://127.0.0.1:18446/api/graphql` through the same HTTPS edge as the
page. No other origin is allowed. The converters preserve the Owner's UI
project visit and the Reporter and Developer visits to the Git project.

## Check private project reads

After the supplemental writes in each round, the driver starts the [read checks](../../examples/e8/probe/mod.rs) against both listeners in parallel. Each check uses the same request with a project member and an outsider. The client verifies the four account identities and the origin issue first. For REST it checks the member response against the expected project data and requires HTTP 404 for the outsider. It saves only the role, status codes and match result. These requests run outside the resource and latency windows.

The [GraphQL checks](../../examples/e8/probe/graphql.rs) send 56 CE operations. The client verifies `getPermissions` separately on all four projects and checks the selected fields for each operation. The outsider must receive HTTP 200 and an explicit null project under the requested name or alias. An error, omitted field or extra payload fails the check.

The two CI forms can return a project ID and a null field while CE fills the
cache. Following the CE forms, the probe repeats only this exact response at
three-second intervals within a 15-second deadline. It checks both roles each
time and sets `failOnCacheMiss` on the final attempt. The report records the
attempt count. An empty field must resolve to the expected array to pass.

The 56 additional routes cover members, project users, Git objects, protections, pipelines, jobs, artifacts, packages, environments, merge requests, reviews, work items, boards, snippets, wiki, releases, integrations, hooks and export status. Each route is registered by the code that exercises it. The catalog test rejects duplicates and unknown CE routes. A check covers one role pair and one fixture, including the selected fields in its predicate.

To diagnose one existing private fixture while its listener is available, set `E7_BASE` to its loopback URL, `E7_CA` to the lab CA for HTTPS and `E7_CREDS` to the matching private credentials file. Pass that side's state file from the same round.

```sh
"$E8_EXE" --reads "$E7_RUN/results/forge-state.json"
```

Exit status 2 means at least one route failed. The paired driver keeps these observations and the evaluator fails the report. An invalid manifest, identity or origin aborts collection. A replay against a later build is diagnostic only. Keep the original run and its verdict intact.

## Read the recovery measurements

The paired driver measures elapsed time on the same Linux host using `/proc/uptime` at 10 ms resolution. Both intervals start just before stopping the first CI client in A. They include draining, storage copies, direct probes, conversions, restarts and waits. The steady-state measurements exclude this work.

| Report field | End of the interval |
| --- | --- |
| `recovery.interval.fence_to_reads_ms` | Both targets passed the inherited reads and preflight. |
| `recovery.interval.fence_to_writes_ms` | Both targets accepted the issue edit and snippet deletion. The driver read back the changed state on both. |

Use the second interval for the lab's write downtime. The intervals overlap. Adding the individual phase durations misses waits and client setup. A resumed run, missing timestamp or inconsistent phase total leaves the interval null and fails the verdict. The [December run](../../docs/quality/e8-exchange.md#recovery) reports both intervals from the same fence.

After both transfers and the post-restart checks succeed, `recovery.verified_manifest_sql_sha256` identifies the source dump for each recovered manifest. A checkpoint restart can still establish this recovery point. If either transfer fails verification, the field stays null. These results cover the acknowledged writes in the synthetic manifest. Production RPO and RTO remain unverified.

## Inspect individual contracts and screenshots

The local report lists every CE identifier under `coverage.inventory.<family>.contracts`. The published JSON omits entries with two missing verdicts. Use the same command on either file to inspect all 3,986 entries. Each mapped row includes the scenario, roles, expected outcome and client. Web keys include state or role. QA keys use the upstream RSpec IDs.

```bash
python3 tools/e8/contract-report.py docs/quality/e8-exchange.json > contracts.tsv
awk -F '\t' 'NR == 1 || $3 != "covered" || $4 != "covered"' contracts.tsv
```

The [exporter](contract-report.py) checks mappings, scenario verdicts and round totals against the pinned catalogs before writing any rows. It reconstructs only unmapped rows. A successful export means the inventory is internally consistent. See `passed` and `failures` in the report for the admission verdict. Rebuild the GraphQL and QA lists from the [pinned CE captures](../../tests/compat/README.md) with `tools/e8/contract-ids.sh`. The script checks the three input digests before extracting identifiers.

The raw capture decides the UI check. Inspect `rounds.A.ui_comparison` and `rounds.B.ui_comparison` for the pixel counts and hashes. The client saves the original PNG before rendering a second diagnostic image. It changes relative dates only after checking the timestamps and the displayed ages. It standardizes the project avatar color only when the class matches the project ID. The comparison keeps the menu, badges and activity visible. A match on the second image cannot override a raw mismatch.

## Interpret the verdict

The [evaluator](../../examples/e8.rs) checks full sample counts, successful responses, unrounded per-operation p95 and throughput, CI queue p95, CPU time, mean and peak PSS. It reports disk and TCP counters separately. A failed series cannot yield valid throughput. Timeout counts include only explicit timeout records. If a client exits before writing the last sample, its incomplete series fails even when the exact timeout count is unknown.

Coverage credits only the explicitly mapped operations. The inventory counts form a lower bound. Passing a single wiki transaction, for example, leaves the rest of the wiki surface untested. The `missing` list names areas where full coverage still needs work. An omitted test, an observed incompatibility and a skipped round have distinct outcomes. Never approve a switch on a partial report.

## Teardown

The client driver revokes its temporary SSH keys and runners. The paired driver leaves the converted databases and private registries available for inspection. Stop the two standalone registries and the converted PostgreSQL cluster, then follow [the lab restoration steps](reverse/README.md) with the new CE target fenced. Keep the original stores offline until the target is fenced. Check the original database identities and storage hashes before reopening the lab. Revoke fixture credentials and dispose of the private test data when the investigation ends.
