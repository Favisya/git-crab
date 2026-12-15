# Rehearse a single-writer cutover

Use a disposable Omnibus GitLab FOSS CE 19.6.2 with synthetic tenants. The procedure stops all services in that container. Keep real credentials, databases, private keys, manifests with personal information and registry storage outside Git. Give the run directory mode 0700. Use the same source revision, image digest, Registry binary and TLS setup as the [paired workload](../../tools/e7/README.md).

## Scope

The handover project checks a private personal namespace, a protected main branch, a change after the initial copy, SSH identity, HTTPS, a registry image and OAuth consent. The second project checks migrated CI and registry history in [#50](https://github.com/git-rust/git-rust/issues/50). Unrelated synthetic projects remain on the stopped source. A consistent fingerprint across the host does not imply that every project has an importer.

## Prepare

Use a private working directory `E7_RUN` with `ce` and `forge` subdirectories. Keep the same loopback address, certificate, SSH host key and client trust store throughout the test. The browser helper uses Playwright, Node and Chromium. Run the E7 edge with `ce` first and `switch` for the target. Each phase has one edge process.

| Client | Stable address | Source backend | Target backend |
| --- | --- | --- | --- |
| HTTPS, Git HTTP, API | `https://127.0.0.1:18446` | Omnibus on 3457 | Forge on 18450 |
| SSH | `git@127.0.0.1`, port 18448 | Omnibus sshd via 18455 | Forge on 18451 |
| Registry | `/v2/` on the HTTPS address | Registry on 18453 | Independent copy on 18454 |
| OAuth client | `https://127.0.0.1:18460/callback` | CE application | Reissued Forge application |

1. Create a synthetic owner with an API token, a browser password and an Ed25519 SSH key. Set `E7_CE_CREDS` to a private JSON file with `username` and `password`. Register the public key for authentication. Save the private test key as `ce/key` and the trusted host key as `ce/known` in OpenSSH format with host `[127.0.0.1]:18448`. Use the same Ed25519 host key in Forge storage. Never substitute a newly generated key after clients pin the endpoint.
2. Use a private personal project named `handover`, one protected branch named `main`, no tag rules, no inherited grants and no deploy keys. Save its API response as `ce/project`. Clone the initial state as `ce/pre.git` using Git HTTPS. Then commit `delta.txt` containing exactly `Confirmed after first snapshot` without a trailing newline. Record the acknowledged refs in `ce/check/refs`, one full object ID, space and ref name per line, in Git ref order.
3. Launch the separate [E7 Registry](../../tools/e7/registry-service.sh) using filesystem storage. Publish a one-layer OCI image at `<owner>/handover:final`. Save the exact manifest, configuration and compressed layer as `ce/manifest`, `ce/config` and `ce/layer`. The external Registry and the Omnibus internal Registry use separate stores. The latter is covered by the whole-source fingerprint.
4. Save the reissued token for each side in `<side>/token`. Register separate confidential OAuth applications with the same callback above and `read_user` scope. Keep each registration response in `<side>/oauth`. The application IDs, secrets and tokens can change. Set `E7_KEY` and `E7_CA` to the TLS key and certificate. Run `bash tools/e8/canary.sh ce` while the source owns the endpoint.

## Freeze, verify and switch

Start the outage timer immediately before withdrawing the source edge. Stop both the edge and its SSH forwarder. Stop the separate source Registry and any external producers. Confirm both public transports reject new connections. Leave the Forge listener down.

```sh
set -euo pipefail
umask 077
owner=$(jq -er .username "$E7_CE_CREDS")
id=$(jq -er .id "$E7_RUN/ce/project")
bash tools/e8/fence.sh --stop-synthetic "$E7_RUN/ce/seal"
bash tools/e8/export-delta.sh "$owner" "$id" "$E7_RUN/ce/scoped"
```

The fence requires the pinned local image on port 3457 and a fresh output directory. It stops HTTP, SSH, KAS, Workhorse, Puma and the internal Registry, waits for ready and busy jobs, then stops Sidekiq and Gitaly. It records counts and digests for retries and scheduled jobs, persists Redis, and leaves PostgreSQL alone for extraction. The script checks open database sessions and compares two full logical dumps of each database and two filesystem digests. Discard the run on a difference. If a command fails, keep traffic closed. Inspect the service list and the last confirmed write before restarting a writer.

Account for every delayed and retry job. The checkpoint retains them on CE. Never treat a nonempty retry set as a zero-loss transfer to Forge. An unreviewed delivery, active scheduler, unresolved write or missing storage object blocks opening real traffic.

Save the final Registry files with the Registry stopped. Verify the copied tree against the source before starting the target Registry. Stop the source PostgreSQL and container. Verify that Docker reports the source stopped and the private CE port refuses a connection. With a fresh PostgreSQL database for Forge, export `DATABASE_URL`, `FORGE_BIN` and `FORGE_REPOS`. Set `FORGE_STOCK_ASSETS_DIR` and require the [verified browser package](../ce-assets.md).

```sh
bash tools/e8/verified-delta.sh "$owner" "$id" "$E7_RUN/ce/pre.git" \
  "$E7_RUN/ce/scoped" "$E7_RUN/forge/plan"
```

The script verifies the exported digests and applies the final bundle to an independent mirror. It checks HEAD and every branch and tag, imports the account and public key, and requires rejection of the first snapshot hash against the final refs. It pins the final import to a new hash and verifies the published repository, project ID and protection rules.

Set the synthetic owner's password, issue the target token and register the target OAuth application. Start the target services and the `switch` edge. Run `bash tools/e8/canary.sh forge`. The canary checks both Git transports, project ID and visibility, file bytes, anonymous denial, OCI by tag and digest and OAuth in a fresh browser. It verifies the returned token outside the browser session and tries the authorization code twice. Require a rejected replay. Stop the read outage timer only after all checks pass. Create a branch over SSH, verify its SHA over HTTPS, delete it over HTTPS and recheck all refs over SSH before declaring writes ready.

If a check fails before any accepted business writes, stop the target and its Registry before returning the original edge to CE. After any accepted write, use the [replay checks in #51](https://github.com/git-rust/git-rust/issues/51) and reconcile the acknowledged operations before allowing clients back.

## Observed on 14 December 2026

We ran Forge [c458583b](https://github.com/git-rust/git-rust/commit/c458583bd06fbd9d09de7af7703b442b88af0ba2) in release mode. Its binary SHA-256 was `2fef089b756fe4099d9cdaa540ba37f435529ad2c4395ca8ae6f697b02444986`. Omnibus image ID `sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831` supplied FOSS revision `1d622aeef067af01274e9569ac3760c8c15c7e1d`. We tested one host with four CPUs, 32 GiB of RAM, PostgreSQL 18.7 on CE and PostgreSQL 17 on Forge. Other tests shared the host. The values below measure this rehearsal only.

| Milestone | Seconds from withdrawal |
| --- | ---: |
| Shared SSH and HTTPS stopped accepting connections | 0.466 |
| Services drained, database and storage digests matched | 206.107 |
| Final source snapshot verified | 208.671 |
| Source stopped, Docker exit code 0 | 211.377 |
| Target import and registry copy verified | 214.095 |
| TLS sign-in endpoint answered | 215.710 |
| All read and OAuth checks passed | 220.243 |
| SSH push, HTTPS read and delete, final SSH refs verified | 220.999 |

The initial drain stopped the procedure. One Sidekiq slot kept polling despite an empty permission work queue. We kept ingress down while we inspected the [CE worker](https://gitlab.com/gitlab-org/gitlab-foss/-/blob/1d622aeef067af01274e9569ac3760c8c15c7e1d/app/workers/authz/project_authorizations/refresh_worker.rb) and corrected the check. The timer includes that intervention. All 69 authorization events had status processed. Sidekiq returned one idle polling slot to Redis on shutdown. The updated check permits only the known slot with argument 1 and zero pending authorization events. Any other ready job prevents the snapshot. There were zero retries and 57 scheduled jobs in the stopped source. We kept the Redis checkpoint on CE. This rehearsal did not move those timers or authorize their delivery from Forge.

* The full dumps of each database and the sorted storage archive matched on consecutive scans. The combined watermark SHA-256 was `734bb1748cabed917736a3b52c04931a473864e046c218a487c2c4df76740ee6`. The two reads of the account, public key, policy, selected project and CI metadata and refs both produced `a972deeb51606e99e4d5b5fd909a35582d8cdec11c2b220282da3bc51e36a0d2`.
* Project 867 retained its numeric ID and private path. Main advanced from `df73063862e84a5e37a2ee868450c6d059d8116d` to `589c017bc0c9080dc67b1eb526b51f370ca07328`. Forge rejected the old pin and verified the final snapshot `7cc748fed66919b5a3b92b3a9bf0c63a904f61084c6cef1e9692168fd7908cb3`. Both transfers used the original host trust files. We used the same loopback IP throughout. No public DNS record changed.
* Both registries served `sha256:5efe09e5e57a4a976e30e79f8f5d77cc189146e13a9810e58c226bf5334e57ca` by tag and digest. Configuration and layer bytes matched. Anonymous project access returned 404 and anonymous manifest access returned 401 on both sides.
* Both confidential applications delivered the code to the same TLS callback with the correct state. The code yielded the original owner in a separate API session. Replaying the code returned 400 on both sides.
* We stopped the target before restarting CE. Production admission still requires a site-specific manifest, a disposition for every retained job and a verified replay plan for every acknowledged write.
