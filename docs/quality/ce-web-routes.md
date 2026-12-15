# Native browser route audit

[Route matrix](ce-web-routes.tsv) · [Browser checks](../../tests/visual/README.md#user-page-and-releases) · [Results and captures](ui-19.6.2/web-routes/) · [CE contracts from #16](ce-frontend-owners.md)

At Forge `68ef5d99` and GitLab FOSS CE 19.6.2 we traced 130 page states to 123 distinct GET route/action pairs and 105 of the [358 page entries](ui-19.6.2/ce-page-entries.json). We counted the empty and populated Releases screens separately. Direct URLs, query aliases, locales, widths and repeat visits count once per state. One entry can serve several states. The CE dump includes feeds, redirects, alternate scopes and data endpoints. Its 1,126 distinct GET route/action pairs cannot serve as a page count.

## Read the matrix

Open the TSV in GitHub or a spreadsheet. Each row gives the role for a representative visit, without claiming a minimum access level. In paths, `P` stands for the project namespace and slug, `G` for the group path. Parameters use Rails syntax. The canonical path and controller/action come from CE. The aliases column includes old query links and Forge routes that lead to related controls. Some canonical paths still lack a handler even when an alias works.

Resolve `template` under `app/views/` with the suffix `.html.haml` and `entry` under `app/assets/javascripts/pages/` with `/index.js`. An equals sign repeats the controller/action path. A dash means no dedicated entry, handler, legacy link or identified test. Requests name the main data or action to trace. Use the [observed HTTP and GraphQL traces](ce-frontend-contracts.json) for the subset captured under #16. The handler column identifies the Forge dispatch or renderer. A test path under `tests/` points to the nearest scenario, which can cover only the API. Under [#210](https://github.com/git-rust/git-rust/issues/210), check `tests/server/<name>.rs` for replacements of root Python tests.

| Kind | States | Meaning on a native install with the full verified asset package |
| --- | ---: | --- |
| upstream | 32 | Forge serves the original page entry and supplies the HTML and data it expects. Check the selected state, permissions and asset version before claiming parity. |
| component | 20 | A local page reuses a CE component or shell. |
| local | 70 | A local handler serves a fallback, sometimes only via a query link. |
| missing | 8 | We found no matching browser screen. |

The script below verifies each action against a live Rails dump, each template and entry against the pinned tree, and each handler and test reference against the Forge checkout. It writes unclassified actions and entries separately. Review those under [#305](https://github.com/git-rust/git-rust/issues/305) before expanding the matrix. Each row names a follow-up. Remove a renderer under [#302](https://github.com/git-rust/git-rust/issues/302) only after its replacement passes the paired browser checks.

```sh
docker exec "$CE_CONTAINER" gitlab-rails runner '
  Rails.application.routes.routes.each do |route|
    next unless route.verb.to_s.match?(/GET/)
    next if route.defaults[:controller].blank? || route.defaults[:action].blank?
    puts [route.path.spec.to_s,route.defaults[:controller],route.defaults[:action],route.name].join("\t")
  end
' > "$OUT/routes.tsv"
node tests/visual/check_web_inventory.cjs "$FOSS_CHECKOUT" "$OUT/routes.tsv" > "$OUT/inventory.json"
```

## Standalone findings for [#50](https://github.com/git-rust/git-rust/issues/50) and [#52](https://github.com/git-rust/git-rust/issues/52)

Without the external assets the project home, root tree, README blob and Edit profile all returned 200 with no CE page ID or page entry. [#297](https://github.com/git-rust/git-rust/issues/297) covers that installation path. With the verified package, Edit profile loaded `pages.user_settings.profiles.show` and the owner could edit their name. Replacing the document with the 200 response from `/?profile=me` failed the page identity check.

The owner received HTTP 405 at `/webparity`. The avatar menu on Releases opened the legacy `/?profile=me` screen. The owner saw an avatar, name, username and numeric ID. CE also showed Edit and activity. Both `/P/-/releases` and `/P?view=releases` displayed the old project tabs alongside the sidebar. English Chromium received Russian body text on those legacy screens. CE correctly used the signed-in language preference. The fallback list could open a release and display its notes. The empty screen lacked the CE illustration and instructions.

The [navigation checks and paired captures](ui-19.6.2/project-navigation.md) cover the duplicate controls in [#298](https://github.com/git-rust/git-rust/issues/298). Track the user page in [#299](https://github.com/git-rust/git-rust/issues/299), release browsing in [#300](https://github.com/git-rust/git-rust/issues/300), forms in [#301](https://github.com/git-rust/git-rust/issues/301) and language in [#303](https://github.com/git-rust/git-rust/issues/303). The cutover check must still treat the [known differences](../../tests/visual/web_gaps.json) as open.
