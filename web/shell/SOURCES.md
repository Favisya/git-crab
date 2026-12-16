The project owner supplied the [original GitCrab logo](../../docs/gitcrab.png) as a transparent 2048 × 2048 PNG. The [vector version](gitcrab.svg) uses the same mark for the sign-in page, navigation and browser icon. The server embeds only the SVG.

The legacy `logo.svg` asset is the original `app/views/shared/_logo.svg` from GitLab FOSS CE at `1d622aeef067af01274e9569ac3760c8c15c7e1d`. GitLab's [license notice](../../docs/GitLab-LICENSE) accompanies it.

The GitLab Sans font is unmodified from `@gitlab/fonts` 1.3.1, pinned by that release. Its SHA‑256 is `9892dc17af892e03de41625c0ee325117a3b8ee4ba6005f3a3eac68510030aed`, matching the font served by the CE reference instance. See [SIL Open Font License](GitLabSans-LICENSE.txt).

The SVG sprite contains the named glyphs in `dist/sprite_icons` from `@gitlab/svgs` 3.174.0. See [icon license](icons-LICENSE.txt).

The branch and tag empty-state illustrations in `web/refs` use the same pinned SVG package and [icon license](icons-LICENSE.txt).
