# Repository content viewers

The versions and SHA-512 tarball digests match `yarn.lock` in GitLab FOSS CE 19.6.2, commit `1d622aeef067af01274e9569ac3760c8c15c7e1d`. All assets are local. The browser loads each viewer when its content type is displayed.

- `marked.js` is the unchanged `lib/marked.esm.js` from `marked@16.4.2`. Its license is in `marked-LICENSE`.
- `purify.js` is the unchanged `dist/purify.es.mjs` from `dompurify@3.4.17`. The license texts are in `dompurify-LICENSE` and `dompurify-LICENSE-MPL`.
- `highlight.js` uses `lib/core.js` from `highlight.js@11.12.0` with its CommonJS export replaced by a default ESM export. It bundles the upstream ESM grammars for Rust, JavaScript, TypeScript, Python, YAML, Bash, JSON, Markdown, XML, CSS, Go, Ruby, SQL, INI, C, C++, and diff, each registered with the core. Its license is in `highlight-LICENSE`.
- The file icon sprite and filename matcher come from the release dependency `@gitlab/svgs@3.174.0`. The matcher exports `getIconForFile` as an ES module. See `gitlab-svgs-LICENSE` and `file-icons-NOTICE.md`.
