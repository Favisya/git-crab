# Deploy GitCrab on a Linux host

Use a dedicated test host and new volumes. GitCrab runs database migrations when the server starts. Check the migration and recovery procedure before using existing data.

The host builds the requested commit from the public `main` branch. The deployment command accepts one full commit ID on standard input. It checks the revision against a fresh clone before building. Protect `main` and review changes to the Dockerfile, Compose configuration and deployment code. A change to those files can affect the entire host.

## Configure the host

Install Git, util-linux, OpenSSL, Docker with the BuildKit builder, and Docker Compose 2.24.4 or newer. Run the following commands from a reviewed checkout as the host administrator. Replace `code.example.org` with your public DNS name. The commands refuse to replace an existing environment file.

```bash
install -d -m 700 /etc/gitcrab
(
  set -euC
  umask 077
  {
    printf 'FORGE_DB_PASSWORD=%s\n' "$(openssl rand -hex 32)"
    printf 'GITCRAB_DOMAIN=code.example.org\n'
  } > /etc/gitcrab/host.env
)
install -o root -g root -m 0755 deploy/gitcrab-deploy /usr/local/sbin/gitcrab-deploy
```

By default, point the existing HTTPS proxy at `127.0.0.1:3030` and preserve the request host. Set `GITCRAB_HTTP_PORT` in the host file if that port is taken. On a dedicated host with free ports 80 and 443, set `COMPOSE_PROFILES=https` in the host file to run Caddy with automatic TLS instead. DNS must resolve to the host and both ports must be reachable. PostgreSQL stays on the Compose network. The application does not bind a Git SSH port or take over the administrative SSH port.

For the original browser pages, install the [verified CE package](../docs/ce-assets.md) in `/opt/gitcrab/ce-web`. The deployment command uses the minimal UI if this directory is absent. Keep the package readable by UID 10001. Run `bash deploy/test-host.sh` to check both proxy modes without starting containers.

## Restrict deployment access

Use a dedicated `deploy` account with no Docker group membership. Install its **public** Ed25519 deployment key in `~deploy/.ssh/authorized_keys` with this prefix on the same line.

```text
restrict,command="/usr/bin/sudo -n /usr/local/sbin/gitcrab-deploy" ssh-ed25519 PUBLIC_KEY_DATA gitcrab-actions-deploy
```

Use `visudo` to allow just the installed command with no arguments. Keep the script, configuration and release directories writable only by root.

```text
deploy ALL=(root) NOPASSWD: /usr/local/sbin/gitcrab-deploy ""
```

Create a GitHub environment named `production`. Limit deployments to the `main` branch and require a reviewer. Store the private key in the environment secret `DEPLOY_SSH_KEY`. Set these environment variables.

| Name | Value |
| --- | --- |
| `GITCRAB_DOMAIN` | Public DNS name used by SSH and HTTPS, without a scheme |
| `DEPLOY_SSH_PORT` | Administrative SSH port |
| `DEPLOY_KEY_FINGERPRINT` | Optional SHA256 fingerprint from `ssh-keygen -lf deploy.pub` for the authorized deployment key |
| `DEPLOY_HOST_KEY` | Trusted contents of `/etc/ssh/ssh_host_ed25519_key.pub` from the server console |

Run **Deploy GitCrab** on `main` with the default **check-key** option. It derives the public fingerprint without connecting to the server. Compare it with the authorized key. Select **deploy** explicitly once Quality succeeds. The runner needs a route to the configured SSH endpoint. A private VPN connection in a development environment does not give GitHub-hosted runners access to it. For a private host, use an authorized machine with access to that network and a trusted host key to send the reviewed revision directly.

```bash
git fetch origin main
git rev-parse origin/main | ssh -T -o StrictHostKeyChecking=yes -i "$DEPLOY_KEY_FILE" -p "$DEPLOY_SSH_PORT" "deploy@$GITCRAB_DOMAIN" /usr/local/sbin/gitcrab-deploy
curl --fail --show-error "https://$GITCRAB_DOMAIN/health/ready"
```

Check that both `database` and `storage` are true. Open `/users/sign_in` and verify the expected user interface.

## Recover after a failed upgrade

The host keeps its last successful checkout in `/var/lib/gitcrab-deploy/current` and its predecessor in `previous`. A failed application health check leaves these links unchanged. Inspect the app and database logs before changing anything. A failed readiness check can follow a completed schema migration.

If the old server supports the current schema, select the last working checkout and reuse its image and volumes. Use `previous` if the new version passed the local check but failed external verification.

```bash
cd /var/lib/gitcrab-deploy/current
export GITCRAB_REVISION="$(git rev-parse HEAD)"
files=(-f compose.native.yaml -f compose.host.yaml)
if [[ -d /opt/gitcrab/ce-web ]]; then
  export FORGE_STOCK_ASSETS_DIR=/opt/gitcrab/ce-web
  files+=(-f compose.ce-assets.yaml)
fi
docker compose --env-file /etc/gitcrab/host.env -p gitcrab "${files[@]}" up -d --no-build --wait
```

For an incompatible schema, stop writes and [restore the matching pre-upgrade database and repositories](../docs/operations.md) into separate storage. Keep the failed installation available for diagnosis. The deploy command never removes volumes.
