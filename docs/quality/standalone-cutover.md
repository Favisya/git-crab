# Standalone cutover check

[#50](https://github.com/git-rust/git-rust/issues/50) · GitLab FOSS CE 19.6.2 · [Rust test](../../tests/offline_cutover.rs) · [CE browser check](../../tests/visual/ce_assets.cjs)

Use disposable instances and a dedicated shell runner. This test pushes a branch, starts a pipeline, delivers a webhook, publishes a Generic package and writes an OCI artifact. Keep the instance private. The runner must execute only this synthetic project.

## Run on CE

Create the non-admin owner `eoffline` and private personal project `interface-parity`. Disable shared runners, Auto DevOps and external avatars. Protect the default branch `main` and push a single `README.md` containing `# Interface parity` followed by a newline. Use an owner PAT with API, project runner creation and management, registry read and write scopes. Use Git, Docker, curl 8, timeout, Chromium, Node with Playwright, GitLab Runner 19.6.0 and the Rust toolchain from the repository.

Configure a loopback HTTP recorder on each instance. Accept a POST at `/<branch>` only if `project.path_with_namespace` is `eoffline/interface-parity` and `ref` is `refs/heads/<branch>`. Return 200. Allowlist just the recorder origin for webhooks. The CE recorder and Registry listen inside the Omnibus container. The test runs the CE Registry client there with `docker exec`. The Forge recorder and Registry use separate processes and storage.

Save a private JSON file outside Git with these keys. Substitute the fixture's real values. The test accepts loopback HTTP origins only.

```json
{
  "base": "http://127.0.0.1:3457",
  "ce_container": "ce-test",
  "registry": "http://127.0.0.1:5000",
  "sink": "http://127.0.0.1:39623",
  "username": "eoffline",
  "password": "<disposable password>",
  "token": "<owner PAT>",
  "project": 865,
  "main": "<Git commit>"
}
```

```sh
export GITLAB_RUNNER=/private/gitlab-runner CHROMIUM=/usr/bin/chromium
CUTOVER_SIDE=ce CUTOVER_FIXTURE=/private/ce.json \
  cargo test --locked --test offline_cutover -- --ignored --nocapture
```

Save the output JSON. Wait for CE to archive the job trace. Verify the archive and trace hashes in the final snapshot. Keep the ZIP, trace, package bytes, Git bundle and registry objects outside Git.

## Import and isolate

Follow the [migration guide](../migration.md) and the checkpoint procedure in [#49](https://github.com/git-rust/git-rust/issues/49). Use a new Forge database and repository directory. Use one source instance name for all imports. Import the verified owner account, rotate credentials and set a new local password. Import the Git bundle with the main protection rule, preserving the source project ID. Check the planned digest with `--verify-target`. Import project settings and registry repository IDs. Restore the job with `import-ci-history --preserve-source-ids`, and the Generic package with `import-generic-packages`. Start an independent Registry with its own signing key pair and Forge as its token authority. Copy the two original blobs and the manifest under the source tag. The lab copied these three objects by digest over the distribution API.

Stop the CE container. Keep its volumes and sockets off the Forge host paths. Serve the [verified browser package](../ce-assets.md) in strict mode with external avatars off. Configure the separate recorder using `FORGE_WEBHOOK_LOCAL_ORIGINS`. In a new private JSON file, keep the same username, project ID and main SHA. Set the Forge password, token and origins. Remove `ce_container`, set `stopped_container` to the CE container name and `stopped_ce` to the old HTTP origin. Set `source` to the CE output JSON object.

```sh
CUTOVER_SIDE=forge CUTOVER_FIXTURE=/private/forge.json \
  cargo test --locked --test offline_cutover -- --ignored --nocapture
```

The check requires a stopped container and closed CE port before and after the test. Before writing, it checks the transferred branch, pipeline, job, ZIP, trace, package and OCI bytes. The browser rejects requests to another origin and verifies the CE JavaScript entries, README preview and profile updates. The new job checks its commit, copies the imported README and uploads the result. The test reads the resulting package, webhook delivery, OCI tag and manifest digest. It rejects anonymous project and manifest reads.

## Paired observations

On 14 December 2026 the lab used CE `1d622aeef067af01274e9569ac3760c8c15c7e1d`, Chromium 156.0.8078.79, GitLab Runner 19.6.0 `9e4c6b50` (Shell executor) and GitLab Registry v4.43.0-gitlab. The project owner had access level 50. Anonymous requests had no credentials.

The source branch `main` pointed at `b955ba18b567a97fa51248810fefce6eb82f13fa`. Its README, the file in the CI artifact, the downloaded package and the OCI payload all hashed to `815b6354ac4026ba4807a929738d3960509635b7f761e1f4993ae0c4ad33ea97`. The registry stored a text artifact under an OCI manifest. This check covers publication and retrieval, with no container execution.

| Source record | Value |
| --- | --- |
| Owner and project | 353 · `eoffline` · private project 865 |
| Push | `offline-tmpR2A583` · `8cad4250894bc4bdd1fab7812df0a13098ac3753` |
| Pipeline and job | 236 · 364 · success |
| ZIP 403 | `cff7d9f068f10c92a42b138542dfd49f61a8e9a28b07af52918b27d08c547028` |
| Archived trace 405 | `cecc8742bd2ba1e1891a4ca99b09275fba1e06dfa314ebd7efd2ed1c3b4c4a27` |
| Generic package and file | 515 · 678 |
| OCI repository and manifest | 78 · `d0493843394f5439562414c3f265e849b217a71c44f22c5cc342282740f12449` |
| Push hook | Event 651 · HTTP 200 · matching branch and commit |

The test refused the Forge phase while CE still served requests. The CE run loaded the original blob and profile entries from `http://127.0.0.1:3457`. The operator exported the ZIP and live trace after the job finished, waited for archival, then matched the trace to the archived record. The original owner and project had no other writers.

The Forge release used commit `c458583bd06fbd9d09de7af7703b442b88af0ba2` and binary SHA-256 `2fef089b756fe4099d9cdaa540ba37f435529ad2c4395ca8ae6f697b02444986`. Its verifier accepted the CE 19.6.2 assets. The importer verified two refs against Git and protection snapshot `68476b91b9d4da4c8223b4c251db84df27d7587b9dc7da41e87a4329864492c1`. It retained the project, registry repository, pipeline and job IDs. It mapped package 515 and file 678 to 1 and 1. The CI importer skipped CE's auxiliary ZIP metadata record 404. Operators must retain the ID map and account for the omitted metadata. The test reissued owner credentials and registered a new runner on each side.

With the CE container stopped, a wrong expected ZIP digest failed before the browser opened. The full Forge check then passed in 14.79 seconds. This is the time to run the check after import. It excludes downtime and transfer. The browser contacted only `http://127.0.0.1:18550`. The two CE page chunks matched the originals, the README switched between source and preview, and the account bio changed and returned to its prior value.

Git push `76ae640dc6275fbadb6f0f22ab41702b76856252` started pipeline 237 and job 365. The recorder received the new commit and returned 200. The runner checked out that commit, wrote the expected bytes to the ZIP and logged their hash. Forge accepted a new package and OCI tag with matching payloads. The check reread the source objects, including the original ZIP and trace, before and after the new operations. Both instances returned 404 for anonymous project access and 401 for anonymous OCI manifest access.

We traced `connect`, `openat` and `openat2` on the native server and its independent registry with `strace -D -f -qq -s 256`. The server made one outbound TCP connection to the recorder at `127.0.0.1:39623`. Its Unix socket destinations were the private PostgreSQL socket and the system name service cache. The registry made no outbound connections. Neither trace contained a CE storage path. The browser and runner ran separately from these traces.

[Sanitized observations](standalone-cutover.json) combine the CE browser and job results with hashes from the final CE snapshot and the Forge test output. The CE run preceded the added checks for imported data and final archive hashes. This evidence covers one private owner workflow, anonymous denial and a project push integration. Production cutover still depends on [#52](https://github.com/git-rust/git-rust/issues/52).
