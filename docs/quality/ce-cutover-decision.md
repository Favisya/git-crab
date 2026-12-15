# GitLab CE 19.6.2 cutover decision

**Keep production traffic on CE.** [Run `e7f27eb153`](e8-exchange.md) verified a two-way conversion on four private projects per system. Both rounds met all performance limits. Direct schema exchange still fails. The browser captures differ, 3,792 contracts lack paired checks and the converters only accept the synthetic fixture. Keep the [E8 gate](https://github.com/git-rust/git-rust/issues/8) open.

## Candidate and scope

| Item | Identity |
| --- | --- |
| GitLab FOSS CE | `1d622aeef067af01274e9569ac3760c8c15c7e1d`, `gitlab-ce 19.6.2-ce.0 amd64` |
| Pinned CE image | `gitlab/gitlab-ce@sha256:926ff73d53698c1e3724e65a8be5cc980bd18104f87db6d8d461c6f7a84d7bba` |
| Local CE image ID | `sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831` |
| Exchange clients | Git 2.56.1, LFS 3.6.1, Chromium 156.0.8078.79, Playwright 1.62.1, Node 24.22.3, Registry 4.43.0-gitlab and Runner 19.6.0. See the [standalone trial](standalone-cutover.json) for Registry and Runner checksums. |
| Exchange release | `10c1001b4af20ad9a012239be46db85f14320054`, SHA-256 `8844a276cca25266ecc106ab3fabe4269eea3392a9fc8cd05818c39b13345f44` |
| Earlier standalone candidate | `c458583bd06fbd9d09de7af7703b442b88af0ba2`, release binary SHA-256 `2fef089b756fe4099d9cdaa540ba37f435529ad2c4395ca8ae6f697b02444986` |
| Exchange browser package | [34 page entries](../../src/stock_ce_assets/ce-19.6.2.json), manifest SHA-256 `89f0c3cb8a7733e73b5867545fbd2f4a3a522c192c328d23b8b49a60db4597e4` |

The [card register](ce-cutover-cards.tsv) maps the [82 original scenarios](https://github.com/git-rust/git-rust/blob/d15401a98b2ba3d3f178f8363e79014d8d927057/docs/ce-replacement-backlog.md) and [the two-way exchange](https://github.com/git-rust/git-rust/issues/304) to their issue, evidence revision and observed result. For the 76 scenarios in issues 9–48 the revision identifies the merged evidence. The linked report or PR gives the tested source, roles and limitations. Those runs used different binaries. A closed issue records the result for that scope only. For E8 the revision identifies the evidence available for each decision. Keep untested cases open.

## Candidate QA

On the release binary, all 14 original REST schemas passed. The [12 stock GitLab QA suites](ce-cutover-qa.json) ran 34 examples with fresh PostgreSQL 17.12 data. **29 passed and five failed.** Login, MFA, Git, Wiki and branch API examples passed. The repeated issue runs below do not change the totals. One commit suite preloaded the predefined user’s API client. MFA and MR downloads provisioned a separate admin on the disposable database.

| Failing examples | Observed on the release |
| --- | --- |
| [Issue editing](https://github.com/git-rust/git-rust/issues/311) · 1 | Save returned HTTP 200 with a GraphQL error for `descriptionWidget`. A separate private project retained the old REST description. The stock example failed on three fresh fixtures. |
| [MR creation](https://github.com/git-rust/git-rust/issues/314) · 2 | Both new MRs rendered the expected text. The original page object could not locate the CE description wrapper. |
| [MR patch and diff](https://github.com/git-rust/git-rust/issues/315) · 2 | The Code menu was missing. Neither example reached the download. |

The REST inventory found 501 matching signatures among 1,544 CE method and path pairs. That count measures route shape. It provides no evidence about response bodies or permissions.

The [upstream inventory](ce-qa-19.6.2.json) declared 368 examples. The default dry run selected 296, marked four pending and excluded 68. The six passing examples per system there cover the API and issue suites. The earlier [paired checkpoint](ce-replacement-checkpoint-2026-11-29.json) separated 14 schema checks, two adapted RSpec examples and three stock QA examples per system. Do not sum overlapping runs or count the dry run as execution.

Two E8 API checks exposed additional differences on this candidate. An owner received 200 from CE and 400 from Forge for [issue search](https://github.com/git-rust/git-rust/issues/309). Forge omitted [lfs_enabled](https://github.com/git-rust/git-rust/issues/310) from the project response. Successful LFS transfers do not test disabled projects.

The [browser audit](ce-web-routes.md) found 32 states using original entries, 20 using a component, 70 local states and eight missing states across 130 page states. [The navigation fix](ui-19.6.2/project-navigation.md) eliminated duplicate controls in the repeated 80 observations. Other differences remained in 70, including the user URL returning 405, the fallback Releases screens and the language of legacy pages. The [private Guest](https://github.com/git-rust/git-rust/issues/300) saw an empty release list on CE and 404 on Forge. Use the [strict comparison](../../tests/visual/README.md#user-page-and-releases) when testing the candidate. A known difference still blocks the corresponding requirement.

### Follow-up checks

The debug build reran the four affected suites with the original flags. **Seven of eight examples passed.** The [issue description](https://github.com/git-rust/git-rust/pull/321) persisted, both [MR description](https://github.com/git-rust/git-rust/pull/320) checks passed and the [Code menu](https://github.com/git-rust/git-rust/pull/318) served the patch and diff. A separate two-example issue check overlapped this set.

The remaining MR example reached the assignee check on line 64. Forge showed the account name. [GitLab QA](https://gitlab.com/gitlab-org/gitlab-foss/-/blob/1d622aeef067af01274e9569ac3760c8c15c7e1d/qa/qa/resource/user.rb#L53-55) expected a generated name because its predefined user had no loaded profile. We repeated `mr-create-metadata` with `--preload-user` on each build. This [initializes the upstream API client](../../tests/compat/qa_preload_user.rb) before user lookup. With the profile loaded the release still failed on line 63 at the description wrapper. The debug build passed the description, assignee, label and milestone assertions. Both repeats used the original spec and are excluded from the totals.

[Project search](https://github.com/git-rust/git-rust/pull/317) matched 64 retained CE probes on the debug build. The comparison excluded a failed repository setup and one rate-limited request. The [LFS check](https://github.com/git-rust/git-rust/pull/319) covered defaults, overrides and denied reads. Importing a disabled project preserved the denial after restart. A REST snapshot reports the effective value and cannot distinguish an inherited setting from an override.

[The QA record](ce-cutover-qa.json) gives the build, source trees and SHA-256. The server source, browser files and migrations match `05b680192803d57a615fe092cf245a1c0a9a2672`. On this source tree, `cargo test --locked --offline --bin forge-server` reported 142 passed, zero failed and three ignored. Repeat the full release checks and workload before reconsidering the decision.

### Confirmation after merging the five fixes

We repeated the same 12 suites on the debug binary with the merged runtime sources at `05b68019`. All 34 selected upstream examples and all 14 REST schema checks passed. We checked the list of specs and example names against the release run. The only setup change was to initialize the predefined account through GitLab QA's own API client for `mr-create-metadata`. The release and debug controls above show the effect of this setup. No upstream assertions changed.

We also compiled the integration test harness from this commit with the cached dependencies. All nine selected tests passed against fresh databases. They cover issue search, work item updates and access, repository visibility, LFS policy and migration, and private MR downloads. The 116 remaining server integration tests were outside this selection. This run used the local debug build. The performance table below still describes the earlier release.

### Reproduce the checks

Run from a clean checkout with PostgreSQL tools on PATH. Set `CE_CHECKOUT` to the pinned source including `qa/` and `spec/fixtures/api/schemas/`. Set `FORGE_BIN` to the absolute binary path, `FORGE_STOCK_ASSETS_DIR` to the [verified package](../ce-assets.md) and `OUT` to a new private directory outside the checkout. The [compatibility harness](../../tests/compat/README.md) creates a disposable cluster, user and public test group per QA suite. Do not pass an existing server URL. Use the same binary for every suite. The final status is nonzero if any QA suite fails.

```bash
set -eu
export FORGE_REQUIRE_CE_ASSETS=true FORGE_GRAVATAR_ENABLED=false
export FORGE_BIN FORGE_STOCK_ASSETS_DIR SE_OFFLINE=true SE_AVOID_STATS=true
sha256sum "$FORGE_BIN"
test "$(git -C "$CE_CHECKOUT" rev-parse HEAD)" = 1d622aeef067af01274e9569ac3760c8c15c7e1d
python3 tests/compat/route_inventory.py docs/quality/ce-19.6.2-registered-routes.json
python3 tests/compat/run.py . "$CE_CHECKOUT" --output "$OUT/schemas"
status=0
for suite in api browser issue-all repository-clone repository-browser \
             repository-commit repository-template mr-create mr-create-metadata \
             mr-download mfa wiki-all
do
  options=()
  case "$suite" in
    repository-commit) options+=(--preload-user) ;;
    mr-create-metadata) if [[ ${CHECK_MERGED:-0} == 1 ]]; then options+=(--preload-user); fi ;;
    mr-download|mfa) options+=(--instance-admin) ;;
  esac
  python3 tests/compat/native.py "$CE_CHECKOUT" --suite "$suite" \
    --output "$OUT/$suite" "${options[@]}" || status=1
done
test "$status" -eq 0
```

Set `CHECK_MERGED=1` before running the commands to reproduce the post-merge profile setup. Leave it unset for the original release flags. Use a separate output directory for each run.

## Rehearsal gates

| Checkpoint | Evidence for the release | Decision |
| --- | --- | --- |
| [#49](https://github.com/git-rust/git-rust/issues/49) · writer fence and traffic | [Project 867](cutover.md) stayed fenced when an idle authorization poller blocked the first drain. The operator resumed the drain. Two database and file comparisons agreed. No authorization work or retries remained, one poller was idle and CE retained 57 scheduled entries. The old HTTPS and SSH endpoints, host key, project ID, refs, file, registry and OAuth checks passed after **220.243 s** including intervention. An SSH branch write and HTTPS deletion restored the original refs by **220.999 s**. | Test project switched. Tokens and OAuth registration were reissued. |
| [#50](https://github.com/git-rust/git-rust/issues/50) · autonomous service | On [project 865](standalone-cutover.md) with CE stopped the owner edited and restored the profile. Pipeline 236 retained job 364, ZIP and trace. The new Git push ran job 365 in pipeline 237 with Runner 19.6.0. Hook delivery returned 200. Generic and OCI round trips passed. The trace showed no CE path or connection. | Passed for the owner in 14.79 s after import. Preserve the package ID map and account for omitted ZIP metadata. |
| [#51](https://github.com/git-rust/git-rust/issues/51) · rollback | [A private project](ce-rollback.md) returned to CE in 3.233 s before writes and 17.528 s after eight acknowledged effects. All eight survived. Two hook attempts shared one event ID and the queue drained. Independent Runner replay took 23.613 s. Both extracted payloads matched but ZIP bytes, traces, IDs and times changed. OCI replay retained manifest, configuration, layer and access checks. | Project replay verified. Instance-wide history and recovery remain unproven. |
| [#304](https://github.com/git-rust/git-rust/issues/304) · exchange | [Run e7f27eb153](e8-exchange.md) verified both converted datasets, inherited changes and 20 supplemental actions per stack and round. Both rounds met all performance limits. | Direct interchange, captures and inventory coverage still fail. |
| [#52](https://github.com/git-rust/git-rust/issues/52) · admission | The candidate failed upstream examples and lacks a verified whole-instance transfer and reverse path. | Hold |

Each recovery interval ends at the reported client check. The additional Runner and OCI checks used separate fixtures. Do not add these times to estimate whole-instance recovery.

## What the exchange measured

The [two-round results](e8-exchange.md) and [machine-readable verdict](e8-exchange.json) cover one uninterrupted invocation. The fence lasted **787.200 s** to verified inherited reads and **790.950 s** to verified writes. Both source manifests reconciled after restart. These measurements apply only to the four-project fixture. [Two earlier attempts](e8-exchange.md#excluded-attempts) stopped before B.

The release `10c1001b` completed 740 operations per stack **in each round**. All 15 workloads met the p95 and throughput targets in both rounds. CPU and mean and peak PSS also passed in each round. The second round used the databases and stores from the opposite application via the [forward](../../tools/e8/forward.md) and [reverse](../../tools/e8/reverse/README.md) converters. Direct SQL interchange failed before startup in both directions.

Require full coverage, matching browser results and rehearsed recovery for every production data type before changing traffic. The standalone QA evidence above remains separate from the paired inventory.

## Operator runbook

1. **Before scheduling downtime**, identify the exact image or binary, verified assets, PostgreSQL and registry versions, limits, feature flags, external stores and actor roles. Compare [contracts](ce-contract-inventory-2026-12-05.md), permissions, QA and navigation on that configuration. Resolve every required mismatch. Record which optional services the target excludes and why. Agree on a downtime and recovery window for the target volume. No production window follows from these lab timings.
2. **Rehearse transfer and restore on copies.** Check [IDs, roles, keys, tokens and stores](../migration.md) before importing linked data. The [nine-project trial](ce-migration-unified-2026-12-07.json) retained project IDs, mapped global IDs and paused schedules. It needed explicit visibility changes, skipped a ZIP index and rejected unsupported active hooks. Check 8 MiB external diffs and 16 MiB [CI archives](ci-artifacts-acceptance-2026-12-06.md) and [package uploads](package-formats-2026-12-12.md) against the actual workload. Stop on any unhandled mandatory object. The [independent restore](https://github.com/git-rust/git-rust/pull/228) took 5.324 s to readiness and 5.454 s to a verified issue read. Repeat reads with an authorized account and an outsider. Verify every Git ref, LFS object, attachment, job record and registry digest.
3. **Prove recovery and performance before a live change.** Rehearse both rollback branches below. Run #304 on equal quotas. Stop on missing coverage, any unintended authorization, data loss or duplicate effect. Require opposite origin markers and matching manifests before round B. Record direct and converted paths separately. For equal completed work in each round require every Forge p95, CI queue p95, CPU seconds and mean and peak PSS to stay at or below CE. Require every successful throughput to reach or exceed CE. Compare disk and network separately.
4. **Fence CE and record the time.** Stop admission on UI, REST, GraphQL, Git HTTPS and SSH, LFS, Registry and packages. Pause Runner pickup, mail, schedules, hooks and internal writers. Drain or account for each request and job. Confirm denied writes on every route, zero unaccounted work and stable final watermarks and manifests on two reads. Keep the final immutable database, storage and decryption material together outside Git. Verify final deltas and disallow concurrent writers.
5. **Switch only test traffic first.** Keep client writes closed. Verify the same DNS, TLS chain, SSH host key, clone URLs, OAuth callbacks and OCI origin. Block contact with the old services and storage. Check original page entries, roles, revoked access, Git reads and file bytes. A dependency on the old instance, missing object, stale permission or unverified identity requires the pre-write rollback. If the read gate passes, admit controlled canary writes only on Forge and record the time.
6. **If a pre-write rollback is necessary**, prove Forge committed no updates. Fence it before restoring CE traffic. Reconcile the final IDs, refs and pending work. Test CE read and write as the expected user. If any target write might have committed, use the next branch instead.
7. **After the first target write**, keep CE fenced. Journal command IDs, actors, receipts, refs, hashes and side effects, including canary writes. Check Runner output, packages, OCI, issues, MRs and deliveries after restart. On failure freeze Forge, preserve its final state and replay only verified missing effects into isolated CE. Stop on a conflicting digest, lost history, uncertain external delivery or failed denial. Reconcile permissions and every acknowledged write before reopening CE. Never route clients to a stale copy.
8. **Record the decision.** Measure downtime through successful client reads and writes, recovery time from failure to verified service, and recovery point from the last reconciled acknowledgment. Require zero lost acknowledged writes and recovery within the approved window. A [lagging standby](https://github.com/git-rust/git-rust/pull/242) lost one HTTP 201 write, so confirm WAL durability on the candidate before promotion. Verify actual blob reads even when tag listing works. Keep both sides fenced if neither copy is authoritative. A live cutover requires a separate decision under the [replacement plan](https://github.com/git-rust/git-rust/blob/d15401a98b2ba3d3f178f8363e79014d8d927057/docs/ce-replacement-roadmap.md).
