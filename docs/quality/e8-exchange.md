# Two-way exchange on 15 December 2026

**Keep production traffic on GitLab CE.** [Run `e7f27eb153`](e8-exchange.json) completed both rounds in one invocation. Both rounds met all performance limits. The driver returned exit 1. Of 3,986 entries in the CE inventory, 3,792 still lack paired checks. Direct interchange failed in both directions. Conversion worked for this synthetic fixture.

## Build and workload

- CE 19.6.2 at `1d622aeef067af01274e9569ac3760c8c15c7e1d` and [Forge `10c1001b`](https://github.com/git-rust/git-rust/tree/10c1001b4af20ad9a012239be46db85f14320054). Both rounds used the same release executable, SHA-256 `8844a276cca25266ecc106ab3fabe4269eea3392a9fc8cd05818c39b13345f44`.
- Run `bash tools/e8/paired.sh` after [preparing the isolated lab](../../tools/e8/exchange.md). The CE tracking service is disabled. Browser probes on CE send GraphQL POSTs through the private HTTPS edge.
- Four private projects per system, four synthetic roles, 64 commits and 32 branches. Each client completed 740 timed operations per round. All 2,960 completed without an error or timeout. Browser and API checks outside the load window earn no throughput credit.

[Export the complete inventory](../../tools/e8/exchange.md#inspect-individual-contracts-and-screenshots), including unmapped rows. Compared with [the previous release](https://github.com/git-rust/git-rust/blob/217196ec/docs/quality/e8-exchange.md), this run adds 13 REST routes, 31 GraphQL operations and 15 web contracts. Each stack also passed 20 untimed actions per round, including profile restoration, anonymous access denial and administrative permission checks.

## Recovery

| Source → target | Direct migration on an untouched copy | Converted copy after restart |
| --- | --- | --- |
| CE → Forge | The initial SQLx migration collided with the existing projects table. | The [forward converter](../../tools/e8/forward.md) reconciled the four projects, roles and 44 issue transitions. |
| Forge → CE | ActiveRecord encountered the existing namespaces table. | The [reverse converter](../../tools/e8/reverse/README.md) reconciled the same workload with CE identifiers. |

The converters now carry the single remaining owner of the empty group pending deletion, its original deletion date and three project visits. After restart the clients checked the inherited edit and deletion, access to the pending group and the newly written objects. The measured intervals below share one starting point. They are lab measurements. Production RPO and RTO remain unknown.

| Interval | Seconds |
| --- | ---: |
| Stop writes and copy storage | 124.230 |
| SQL dumps and direct probes | 20.450 |
| Initial conversion probes | 3.940 |
| Parallel conversion and restarts | 604.220 |
| Fence to verified inherited reads | **787.200** |
| Fence to verified inherited writes | **790.950** |

## Performance and resources

CPU is cumulative seconds. Memory, disk and TCP counters use MiB. The final column is CI queue p95 in milliseconds. Disk and network are reported separately from the [agreed limits](https://github.com/git-rust/git-rust/issues/46).

| Round | Stack | CPU | Mean PSS | Peak PSS | Read | Write | RX | TX | Queue |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A | CE | 583.58 | 4404.7 | 4499.1 | 2.7 | 267.7 | 51.9 | 268.1 | 4374.7 |
| A | Forge | 139.89 | 763.4 | 867.6 | 2.5 | 432.2 | 67.6 | 459.4 | 2180.9 |
| B | CE | 590.21 | 4366.5 | 4460.5 | 8.8 | 99.1 | 52.2 | 303.7 | 2869.2 |
| B | Forge | 130.99 | 769.0 | 839.7 | 2.8 | 298.6 | 68.2 | 490.7 | 1619.9 |

In B, Forge wrote 3.01 times as many bytes to disk and sent 1.62 times as many bytes over TCP as CE. Neither counter has an agreed ceiling.

Each pair below shows **CE / Forge**. Latency is p95 in milliseconds. Throughput is successful operations per second. The JSON also includes p50, p99, errors, timeouts, service measurements, idle windows and the change from A to B for each stack.

| Operation | n per stack per round | A p95 | A ops/s | B p95 | B ops/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| `api.history.c1` | 80 | 524.75 / 129.08 | 6.247 / 13.140 | 197.42 / 100.35 | 7.220 / 13.433 |
| `api.history.c4` | 80 | 311.57 / 191.15 | 18.036 / 32.558 | 464.94 / 176.05 | 15.922 / 36.373 |
| `ci.pipeline` | 20 | 9971.36 / 4510.68 | 0.142 / 0.312 | 10109.26 / 3551.41 | 0.144 / 0.346 |
| `git.https.clone` | 20 | 912.13 / 463.95 | 2.173 / 3.481 | 547.40 / 294.94 | 2.417 / 3.959 |
| `git.https.push` | 20 | 1088.27 / 319.61 | 1.447 / 4.923 | 887.33 / 224.37 | 1.752 / 6.032 |
| `git.ssh.clone` | 20 | 900.98 / 466.05 | 2.141 / 3.606 | 497.78 / 371.44 | 2.464 / 3.925 |
| `git.ssh.push` | 20 | 1278.19 / 505.26 | 1.039 / 3.011 | 1204.51 / 468.22 | 1.215 / 3.380 |
| `registry.generic.download` | 100 | 184.40 / 47.96 | 8.015 / 32.024 | 155.66 / 44.79 | 8.996 / 34.379 |
| `registry.generic.publish` | 100 | 553.04 / 63.43 | 3.991 / 25.911 | 357.67 / 51.66 | 4.421 / 27.159 |
| `registry.oci.pull` | 100 | 416.72 / 198.29 | 4.664 / 8.893 | 274.81 / 149.50 | 5.245 / 9.565 |
| `registry.oci.push` | 100 | 534.68 / 237.08 | 3.501 / 5.753 | 338.77 / 205.78 | 4.028 / 6.054 |
| `ui.issue.close` | 20 | 2927.87 / 1007.97 | 0.517 / 1.552 | 3249.42 / 1606.65 | 0.472 / 0.870 |
| `ui.issue.denied` | 20 | 826.92 / 472.95 | 2.529 / 4.162 | 1044.23 / 332.74 | 1.913 / 4.583 |
| `ui.issue.open` | 20 | 5680.18 / 3570.41 | 0.245 / 0.331 | 6214.91 / 4013.14 | 0.235 / 0.313 |
| `ui.issue.reopen` | 20 | 1459.44 / 850.19 | 1.240 / 2.156 | 2063.21 / 689.72 | 0.997 / 1.922 |

## Coverage

| Inventory | Total | Passed A | Passed B | Failed A / B | Skipped A / B | Unmapped |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| REST routes | 1,544 | 119 | 119 | 0 / 0 | 0 / 0 | 1,425 |
| GraphQL operations | 991 | 57 | 57 | 0 / 0 | 0 / 0 | 934 |
| GraphQL roots | 953 | 2 | 2 | 0 / 0 | 0 / 0 | 951 |
| Web contracts | 130 | 16 | 16 | 0 / 0 | 0 / 0 | 114 |
| Upstream QA examples | 368 | 0 | 0 | 0 / 0 | 0 / 0 | 368 |

Mapped entries overlap across inventories. For example, a GraphQL operation and its root may share a request. The JSON omits only contract rows with two missing verdicts. The [pinned inventory](../../examples/e8/inventory.rs) supplies every identifier.

## Work item capture

| Round | Different pixels | Normalized difference | History rows CE / Forge |
| --- | ---: | ---: | ---: |
| A | 5,367 | 3,375 | 44 / 44 |
| B | 4,779 | 3,276 | 88 / 88 |

The raw image decides the verdict. The [diagnostic comparison](../../tools/e8/compare-ui.cjs) adjusts relative dates and project avatar colors separately. [#305](https://github.com/git-rust/git-rust/issues/305) tracks remaining browser work.

Both stacks displayed 44 history entries in A and 88 in B. Both showed Monitor. Only CE showed Secure and Analyze. Neither stack displayed Imported. [Migration 0286](../../migrations/0286_issue_import_source.sql) preserves the source recorded on the issue. Copying a locally created issue through the converter used to make it appear imported on Forge. Unknown legacy receipts retain the previous fallback until provenance is available.

A separate Forge check covered four roles, two locales (English and Russian) and desktop and mobile layouts. Twelve member sessions exercised the incident filter. Four owner sessions checked invitation focus. The four outsider sessions received 404. These checks do not establish parity with CE's menus and dialogs in those configurations.

## Excluded attempts

- `e76c1c22f2` at `49737b94` stopped before B. The converter rejected a scheduled CE cleanup worker. The new guard verifies 44 successful builds across the instance before classifying the three argument-free cleanup jobs as idle. The corrected converter passed on the original snapshot. In A, commit history at concurrency four took 375.06 ms at p95 on Forge and 356.31 ms on CE. The new implementation reads commit metadata during the unfiltered Git walk.
- `e70ab06810` used the current candidate. CE returned GraphQL `validationTimeout` on a work item reopen during A. We kept the failed attempt separate and repeated the same command against fresh databases without changing the limits. The repeat cannot establish how often CE times out.

Neither attempt contributed samples, conversions or recovery times to this report.

## Acceptance failures

- The raw work item captures differ in both rounds.
- The inventory lacks 3,792 paired checks, including all 368 upstream QA examples.

[#304](https://github.com/git-rust/git-rust/issues/304) also requires the remaining [standalone actions](standalone-cutover.md) and upstream QA coverage. The [cutover decision](ce-cutover-decision.md) keeps these gates independent of the performance result. The [previous run](https://github.com/git-rust/git-rust/blob/217196ec/docs/quality/e8-exchange.md) had 3,851 unmapped entries.
