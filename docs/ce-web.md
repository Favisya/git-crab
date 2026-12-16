# Run the GitLab CE reference UI

The `forge-ce-web` adapter forwards HTTP requests to a running GitLab CE instance. Rails handles pages, sessions and access checks. Use this setup to compare behavior or test individual operations that run in Rust. For a standalone GitCrab instance, follow the [browser asset guide](ce-assets.md).

```sh
docker compose -f deploy/ce-web.compose.yaml up -d --build
docker compose -f deploy/ce-web.compose.yaml ps
```

Once GitLab reports healthy, open `http://localhost:3443`. The initial root password is in `/etc/gitlab/initial_root_password` inside the `gitlab` service. If GitCrab already uses that port, set `FORGE_CE_WEB_PORT=3444` before running Compose and open port 3444. See the [reference configuration](../deploy/ce-web.compose.yaml).

For an existing test instance, match `--public-url` to the GitLab `external_url`. Check the gateway test report to see which server handled each request. The [embedded components](../frontend/README.md) run on GitCrab.
