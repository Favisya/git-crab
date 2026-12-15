# Project navigation in GitLab CE 19.6.2 and Forge

[English captures](navigation-en-US.webp) · [Russian captures](navigation-ru-RU.webp)

The two sheets show scaled Chromium viewports at 1440 × 900 and 390 × 844. GitLab CE is on the left and Forge is on the right. Compare the selected sidebar item, the breadcrumb and the location of project actions. Some CE issue and merge request widgets were still loading after the navigation settled. The Releases body and creation form still use local code. [#300](https://github.com/git-rust/git-rust/issues/300) and [#301](https://github.com/git-rust/git-rust/issues/301) cover those views.

## Fixture and checks

Use a private project under a subgroup on each isolated instance. Give two dedicated users direct Maintainer and Guest roles. Use distinct display names and path segments. Create a main branch with a nonempty README.md, one issue and one merge request from a second branch. Leave the release list empty. The paired fixture used `Nav Team / Nav Sub / Sandbox`, issue IID 1, merge request IID 1 and main commit `0ed25fbe47b985482793656ac969a0930a6b3c92`.

Save the project path and local numbers in a fixture file.

```json
{"path":"navteam/navsub/sandbox","issue":1,"merge_request":1}
```

Install the [CE browser package](../../ce-assets.md) for Forge. Use the same Node, Playwright, pngjs and Chromium as the [route checks](../../../tests/visual/web_routes.cjs). Keep each account's `base`, `username` and `password` in a private JSON file outside the checkout. Use separate files per instance. The CE run sets the language on each test account for the capture and restores the initial preference.

```sh
CHROMIUM=/usr/bin/chromium node tests/visual/project_navigation.cjs \
  --side forge --maintainer /private/forge-maintainer.json \
  --guest /private/forge-guest.json --fixture /private/fixture.json \
  --output /private/captures/forge
```

For the reference run use `--side ce`, the CE credentials and a separate output directory. The script records full viewports. It also checks the HTTP clone URL, fork control, sidebar collapse, a mobile project link, browser history and the Forge `?view=releases` link.

## Observations

On Forge `68ef5d99` the [shared check](../../../tests/visual/web_routes.cjs) rejected Releases with `unexpected difference duplicate-project-navigation` after we removed the exception in `web_gaps.json`. The stock project overview also omitted Code because its Vue component received no download list. Forge now supplies the archive links that branch and tag pages use.

The [baseline](web-routes/results.json) recorded duplicate navigation in 40 of 80 paired observations. Repeating the 80 checks on Forge `90457f41` found no duplicates. Other known differences remained in 70 observations. The regression check now fails on any duplicate project navigation.

The paired captures use the verified CE package on Forge with the reference service stopped. The same role and navigation checks also passed in the minimal configuration. Both Maintainer sessions could reach the five pages. The issue sidebar label remains “Work items” in Russian, matching this CE release. Both Guest sessions could open the project overview and issue. Both showed a disabled Fork button and no clone menu. Direct merge request and repository settings URLs returned HTTP 404 to Guests.

**Guest Releases remains different.** GitLab CE returned HTTP 200 for the empty release list. Forge requires repository read access and returned HTTP 404. Treat this as an open difference in [#300](https://github.com/git-rust/git-rust/issues/300). The navigation change grants no new access to repository contents, downloads or release data.
