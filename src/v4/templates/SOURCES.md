These catalogues reproduce the built-in GitLab FOSS CE 19.6.2 templates at commit `1d622aeef067af01274e9569ac3760c8c15c7e1d`. Each adjacent LICENSE file contains the corresponding upstream notice.

- `gitlab_ci_ymls.json` contains the contents of `lib/gitlab/ci/templates` chosen by `GitlabCiYmlTemplate`, including its standard introductory comment. The list walks General, Pages, Verify and autodeploy, sorts template names within each category, and excludes `.latest.` templates and Verify/Browser-Performance. The separate named lookup also resolves Security/SAST.
- `dockerfiles.json` uses `vendor/Dockerfile/*.Dockerfile` and the introductory comment supplied by `DockerfileTemplate`.
- `gitignores.json` uses `vendor/gitignore/*.gitignore` and `vendor/gitignore/Global/*.gitignore` in category order.
