# User page and Releases at 68ef5d99

[Machine-readable results](results.json) · [Capture commands](../../../../tests/visual/README.md#user-page-and-releases) · [Route inventory](../../ce-web-routes.md) · [Open differences](../../../../tests/visual/web_gaps.json)

Each lossless WebP shows CE 19.6.2 on the left and Forge on the right, with no masks. We used one Chromium 156.0.8078.79 on the private `webparity/interface-parity` project, as its owner and an anonymous visitor. The CE reference ran from `gitlab/gitlab-ce@sha256:926ff73d53698c1e3724e65a8be5cc980bd18104f87db6d8d461c6f7a84d7bba`. We verified that the CE origin refused connections before starting Forge captures. The results include the offline interval, fixture revisions and asset index checksum.

| Scene | English 1440 × 900 | English 390 × 844 | Russian 1440 × 900 | Russian 390 × 844 |
| --- | --- | --- | --- | --- |
| Own profile | [Desktop](profile-desktop-en-US.webp) | [Mobile](profile-mobile-en-US.webp) | [Desktop](profile-desktop-ru-RU.webp) | [Mobile](profile-mobile-ru-RU.webp) |
| Empty Releases | [Desktop](empty-desktop-en-US.webp) | [Mobile](empty-mobile-en-US.webp) | [Desktop](empty-desktop-ru-RU.webp) | [Mobile](empty-mobile-ru-RU.webp) |
| One release | [Desktop](populated-desktop-en-US.webp) | [Mobile](populated-mobile-en-US.webp) | [Desktop](populated-desktop-ru-RU.webp) | [Mobile](populated-mobile-ru-RU.webp) |

The `empty` run checked the user header, Edit link and tabs before all asynchronous activity had arrived. We repeated the profile check after seeding the release and added a wait for the fixture project and loading indicators to clear. Use the `profile` run above for the complete screen. The earlier profile images measure an intermediate frame.

The `fields` array describes the columns for each pair. The status is the final document status, including redirects to sign-in. On Forge the canonical profile URL returned 405. We recorded that difference and captured the legacy page at `/?profile=me` with its actual 200 status. The `over_16_percent` column gives the percentage of pixels where any RGB channel differed by more than 16. The values include dynamic content such as dates. These are measurements for inspection. No pixel tolerance has been approved for cutover.

In Russian Chromium, the anonymous private-project redirect opened the English CE sign-in screen and the Russian Forge sign-in screen. After sign-in, the CE language matched the owner's preference. Forge used English labels on Edit profile even with Russian document language. We recorded both differences for [#303](https://github.com/git-rust/git-rust/issues/303).

We compared 80 pairs, including repeat visits and redirects. All 80 differed visually, 70 had at least one known behavioral or language difference, and none had unexpected failures. The counts apply to these observations only.
