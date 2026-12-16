# Operate GitCrab

Use [Docker Hub](../deploy/dockerhub.md) for a prebuilt image or [the host deployment guide](../deploy/README.md) for an HTTPS proxy. In the native command examples, replace `gitcrab` with `target/debug/gitcrab` if you [built it locally](../README.md). Keep test installations separate from production data. See [migration from GitLab CE](migration.md) for the import procedure.

## Build a local instance

From the repository root, use Docker Compose and OpenSSL. Create `.env` once. If it exists, keep the password that PostgreSQL used to initialize the database.

```sh
(umask 077; set -C; printf 'FORGE_DB_PASSWORD=%s\n' "$(openssl rand -hex 32)" > .env)
docker compose -f compose.native.yaml up --build -d
docker compose -f compose.native.yaml ps
```

[Native Compose](../compose.native.yaml) runs PostgreSQL 17, GitCrab and Caddy. It binds HTTPS to `localhost:3443` and Git SSH to `localhost:2222` on loopback. Set `FORGE_HTTPS_PORT` or `FORGE_SSH_PORT` in `.env` to change a port. Keep the named volumes for PostgreSQL, repositories and Caddy certificates. The `down --volumes` option deletes them.

Once Caddy has generated its local certificate, copy the public CA and check readiness. Adjust the URL if you changed the port.

```sh
docker compose -f compose.native.yaml exec -T proxy \
  cat /data/caddy/pki/authorities/local/root.crt > forge-local-ca.crt
curl --fail --cacert forge-local-ca.crt https://localhost:3443/health/ready
docker compose -f compose.native.yaml exec -T app gitcrab create-user alice
```

Trust this CA in your test browser and point Git at it with `GIT_SSL_CAINFO` or `http.sslCAInfo`. The default build uses the embedded UI. [Install the CE browser package](ce-assets.md) for supported upstream pages.

## Sign-in and credentials

Save the token from `create-user` in a secret store for API access and Git over HTTP. To replace an account's legacy token, run `gitcrab rotate-token alice` against the same `DATABASE_URL`. The old token stops working. Capture the replacement from standard output without logging it.

For browser sign-in, set a password of 12 to 1,024 UTF-8 bytes. Changing the password revokes the user's web sessions and remembered logins. In Bash, run the following commands and open `/users/sign_in`.

```bash
read -rs -p 'Browser password for alice ' password
printf '\n'
printf '%s\n' "$password" | docker compose -f compose.native.yaml exec -T app gitcrab set-password alice
unset password
```

For a native process, run `gitcrab set-password alice` on the right side of the pipe. Use the same executable and database as the running server.

To investigate a password login, match the response's `X-Request-Id` with the `correlation_id` in the `password_login` JSON event on standard error. Check the UTC time and `outcome`. Restrict access to logs and keep credentials, cookies and raw request bodies out of incident reports.

## Monitor availability

| Probe | What to check |
| --- | --- |
| `/health` or `/-/liveness` | An HTTP 200 confirms that the process responds. |
| `/health/ready` or `/-/readiness` | Require HTTP 200 with `database` and `storage` both true. HTTP 503 identifies a failed database query or repository storage write. |
| `/-/health` | A direct loopback request returns `GitLab OK`. Other TCP peers receive 404. |

Check readiness through the public route and on the host. When the deployment sets `GITCRAB_REVISION`, compare the `x-gitcrab-revision` response header with the release commit. For Prometheus, configure separate [Blackbox Exporter](https://github.com/prometheus/blackbox_exporter) probes for readiness and liveness. Disable redirects and alert on non-200 responses and connection failures.

If GitCrab loses its PostgreSQL maintenance connection, the process exits. Restore database access and check GitCrab after restart. For a planned database switch, stop writes and confirm the replica replayed the primary's last flushed WAL position before promotion. Fence the old primary, point `DATABASE_URL` at the new primary and keep the matching repository storage. Check recently acknowledged writes and Git refs before reopening access. An asynchronous replica may lack committed writes.

## Backup and restore

Stop GitCrab and all writers. Keep PostgreSQL running. Use the source instance's `DATABASE_URL` and exact repository directory. Install matching PostgreSQL client tools, including `pg_dump` and `pg_restore`, and Git. Choose a new backup directory outside the repository tree.

```sh
gitcrab backup --repos ./repositories --destination ./backup &&
gitcrab verify-backup --source ./backup --git-fsck
```

Protect snapshots as secrets. They include the database and repositories, plus the SSH host key and CI encryption key when present. Store a protected copy off the host. For an external Container Registry, stop registry writes at the same point, save the registry metadata database and blob storage together, and retain its signing configuration separately.

Restore a trusted snapshot in isolation first. Set `DATABASE_URL` to a new, empty database. Choose a repository directory that does not exist.

```sh
gitcrab restore --source ./backup --repos ./restored-repositories
```

If PostgreSQL rolled back after GitCrab placed the repositories, verify the database is empty and retry with the same snapshot and directory. GitCrab compares the existing files with the snapshot.

```sh
gitcrab restore --source ./backup --repos ./restored-repositories --resume
```

If restoration committed but collecting planner statistics failed, run `ANALYZE` on the restored database and verify its contents before serving requests.

### Restore with Compose

Use a fresh Compose project and free ports. Mount the verified backup volume read-only. The example assumes the named volume `forge-backup` contains `snapshot` and that UID 10001 can read it. The repositories volume already exists at its mount point, so choose a new child directory for both restore and startup. Save this override as `compose.restore.yaml`.

```yaml
services:
  app:
    environment:
      FORGE_REPOS: /var/lib/forge/repositories/restored
```

Run these commands in the checkout matching the original release. Wait for a successful `pg_isready` before restoring. Start the app only after `restore` succeeds.

```sh
docker compose -p forge-fallback -f compose.native.yaml -f compose.restore.yaml up -d --wait db &&
docker compose -p forge-fallback -f compose.native.yaml -f compose.restore.yaml exec -T db \
  pg_isready -h 127.0.0.1 -U forge -d forge &&
docker compose -p forge-fallback -f compose.native.yaml -f compose.restore.yaml build app &&
docker compose -p forge-fallback -f compose.native.yaml -f compose.restore.yaml run --rm --no-deps -T \
  -v forge-backup:/rehearsal-backup:ro app restore \
  --repos /var/lib/forge/repositories/restored --source /rehearsal-backup/snapshot &&
docker compose -p forge-fallback -f compose.native.yaml -f compose.restore.yaml up -d --no-build
```

### Verify an upgrade or recovery

Before upgrading, take a verified offline snapshot and record the release, branch and tag IDs, project IDs and sample permissions. Startup applies database migrations. If the old release cannot use the new schema, restore the pre-upgrade snapshot into separate storage with the old release. Reconcile any writes since the snapshot before switching traffic.

Check readiness, sign-in, Git refs over HTTPS and SSH, and access for an owner, a reader and an outsider. Verify representative LFS objects, attachments, packages and CI artifacts by digest. For an external registry, test pulling by tag and digest and check that unauthorized clients cannot read private images.

## Rotate keys

**Git SSH host key.** Record the trusted fingerprint from `/help/instance_configuration` or authenticated `GET /api/account`. Stop GitCrab and secure the old `.forge-ssh-host-key` from the repository root. Install a new unencrypted Ed25519 private key there, owned by the service user with mode `0600`. Restart GitCrab and verify the new fingerprint through a trusted channel before updating clients' `known_hosts`. Keep strict host key checking enabled. To roll back, stop GitCrab and restore the previous key. A snapshot also restores the host key from its own point in time.

**CI encryption key.** Stop GitCrab, take a verified backup and confirm PostgreSQL has `fsync=on`. Use the same database and repository root.

```sh
gitcrab rotate-ci-variable-key --repos ./repositories
```

The command re-encrypts CI and webhook secrets and commits their key fingerprint before replacing `.forge-ci-variable-key`. Replacing the key file by hand can prevent startup. After an interruption, keep `.forge-ci-variable-key-next` with mode `0600` and repeat the command with `--resume`. After restart, verify readiness and access to the stored values without logging secrets.
