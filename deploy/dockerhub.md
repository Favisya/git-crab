# Run GitCrab from Docker Hub

The [Docker Hub workflow](../.github/workflows/dockerhub.yml) publishes the same GitCrab version for Linux amd64 and arm64. Check the [published tags](https://hub.docker.com/r/ruthercode/gitcrab/tags) before installing. Docker picks the matching architecture. You need Docker with Compose, curl and OpenSSL.

## Start a new test instance

Run these commands in a new directory. The Compose file starts GitCrab and PostgreSQL on the same machine. The database stays on the internal network. GitCrab listens on the loopback interface.

```bash
curl -fsSLo compose.yaml https://raw.githubusercontent.com/git-rust/git-crab/main/compose.hub.yaml
(umask 077; set -C; printf 'GITCRAB_DB_PASSWORD=%s\n' "$(openssl rand -hex 32)" > .env)
docker compose up -d --wait
curl -fsS http://127.0.0.1:3030/health/ready
docker compose exec app gitcrab create-user alice
read -rs -p 'Browser password (at least 12 characters) ' password
printf '\n'
printf '%s\n' "$password" | docker compose exec -T app gitcrab set-password alice
unset password
```

Store the API token printed by `create-user` securely. Open [GitCrab](http://127.0.0.1:3030/users/sign_in) and use the browser password. If the port is taken, add `GITCRAB_HTTP_PORT=3031` to `.env` before startup. Behind an HTTPS proxy, set `GITCRAB_PUBLIC_URL` to your public origin.

Compose stores PostgreSQL and Git repositories in separate named volumes. Keep the project directory, project name and database password stable. `docker compose down` preserves the volumes. The `--volumes` option deletes them. Follow the [backup and restore guide](../docs/operations.md) before upgrades. To pin a tested revision, set `GITCRAB_IMAGE=ruthercode/gitcrab:sha-<full-commit-id>` in `.env`. Run `docker compose pull` and `docker compose up -d --wait` to apply the selected revision.

The image includes the GitLab CE frontend and stores its notices under `/usr/share/doc/gitcrab`. To mount an external asset package, follow the [CE asset guide](../docs/ce-assets.md) and add the [read-only override](../compose.ce-assets.yaml).

## Publish

Run **Docker Hub** manually from `main`. Pull requests can build and test images without registry credentials. The release job uses the `production` environment and the existing `DOCKER_PASSWORD` secret for Docker Hub user `ruthercode`. Give the token write access to the project repository without deletion rights. Approve publication only after reviewing the commit and both platform tests.

For each architecture the runner starts the actual image, creates a user and a project, pushes a commit over HTTP, replaces the containers and verifies the exact commit through Git. Only those tested images reach the publish job. It checks the source revision and architecture, requires a passing Quality run and publishes the SHA tag. Before promoting it to `latest`, the job reads the public manifests without credentials and compares each image ID with the one tested. It then checks that both tags have the same manifest.
