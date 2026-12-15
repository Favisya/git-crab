# Rehearse a merge request with two source versions

Run this untimed check on private copies of the [E8 projects](exchange.md). The regular paired workload pins the original branch heads, push counts and one review version. This check changes those heads. Keep its databases, Git directories, credentials, outputs and verdict separate from the timed run.

## Create and freeze the two histories

Start from the end of round A on GitLab CE 19.6.2 and native Forge. Use the same run label and Git project on each side. The open review `!1` must point from `feature-01` to `main` and have one collected version. Use the four synthetic accounts, a writable clone of each repository and the matching database. Let Sidekiq process pushes on CE.

Set `E7_LABEL`, `E7_SIDE` (`ce` or `forge`), `E7_BASE` (the loopback URL), `E7_CA` for HTTPS and `E7_CREDS` for the chosen side. Give each side a fresh private `E7_ROOT` with that project's numeric ID in `git/id`. Run the following on each copy.

```sh
bash tools/e8/review-history.sh before
```

The client reads the original version as Developer and outsider. It pushes a target change as Owner and a source change as Developer. The client waits for the new version and saves the ordered details in `$E7_ROOT/history.json`. Store those paths as `CE_SOURCE` and `FORGE_SOURCE`. Fence the writers, drain CE and retain the SQL and Git objects from that same point. Use a fresh target in each direction.

## Restore CE on Forge

Use the [forward conversion](forward.md) for accounts, repositories and grants. The review step uses [the SQL export](forward-reviews.sql) against the frozen database and `import-merge-requests --inline-diffs`. It requires an inventory of regular version IDs, precise dates, file contents and ordered commits. Git must still contain the original start, base and head for every version. A merge head maintained internally by CE does not belong to this list.

Repeat the import with the same inputs. Require zero new versions. Run [the version checks](verify-review-versions.sh) against the restored review. They compare the full list and detail responses with the export before any new push.

## Restore Forge on CE

Use the [reverse lab](reverse/README.md) with its pinned Omnibus image. Provide a read-only PostgreSQL copy and the matching repositories in `$FBASE/repos`. Create the new synthetic users, restore the project and grants, push the frozen branches and create the current review with `reverse/reviews.sh`. This produces the mapping from the Forge UUID to the CE project, review and IID. Keep other writers off the destination while recovering the version history. Run from the repository root.

```sh
bash tools/e8/reverse/versions.sh export > "$FBASE/versions.json"
bash tools/e8/reverse/versions.sh
bash tools/e8/reverse/versions.sh
```

The exporter cross-checks each start and head against the saved review refs and checks the merge base in Git. The CE runner verifies the current review and imports the earlier versions from their exact Git objects in one transaction. If a hidden merge head occupies a required ID, the runner moves that review's own hidden row and its children together. A foreign ID or unsupported dependency fails the transaction. The second call must report `retried: true`.

## Verify both destinations

For each restored listener set the corresponding target environment and a fresh `E7_ROOT` as above. Set `SOURCE` to the opposite stack's saved history. Verify it before and after restarting the application. Then push a third version.

```sh
bash tools/e8/review-history.sh verify "$SOURCE"
# Restart the target, reconnect and check its owner account.
bash tools/e8/review-history.sh after "$SOURCE"
bash tools/e8/review-history.sh verify-all "$E7_ROOT/updated-history.json"
```

Each request for a list or a detail pairs a Developer read with an outsider denial. Compare the four private files in the order shown. Use the updated CE history for `CE_TARGET` and the updated Forge history for `FORGE_TARGET`.

```sh
bash tools/e8/review-history.sh compare "$CE_SOURCE" "$FORGE_SOURCE" "$CE_TARGET" "$FORGE_TARGET"
```

Across the transfer the original version IDs, order, dates, patch IDs, files and ordered commit IDs must survive. CE serializes timestamps to milliseconds. The HTTP comparison uses this precision. The importers also check database timestamps at microsecond precision. Only the comparison of independently created histories ignores their generated IDs and clocks. The final JSON reports version IDs, commit counts and file counts. Keep raw histories private.
