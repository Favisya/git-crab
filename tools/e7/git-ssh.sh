#!/usr/bin/env bash
# Omnibus sshd stays on the Docker bridge. Publish only to the loopback test edge.
set -euo pipefail
ip=$(docker inspect -f '{{.NetworkSettings.Networks.bridge.IPAddress}}' "$E7_CE_CONTAINER")
[[ $ip =~ ^([0-9]+\.){3}[0-9]+$ ]]
docker run -d --rm --name "${E7_SSH_CONTAINER:-e7-test-ssh}" --read-only --cap-drop ALL --user 65534:65534 \
    -p 127.0.0.1:18455:2222 --entrypoint /bin/busybox caddy:2-alpine \
    nc -lk -p 2222 -e /bin/busybox nc "$ip" 22
