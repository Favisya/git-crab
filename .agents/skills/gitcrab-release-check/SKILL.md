---
name: gitcrab-release-check
description: Use for a read-only review of a GitCrab release candidate, its CI evidence and published image metadata.
---

# Review release evidence

Take the full candidate SHA and the intended installation path. Read [the Docker Hub guide](../../../deploy/dockerhub.md), [image workflow](../../../.github/workflows/dockerhub.yml) and [compatibility checklist](../../../docs/compatibility.md). Keep this review read-only.

1. Compare the candidate with the current main commit. Find a successful Quality push run for that exact SHA. A PR run or an older passing commit cannot substitute for it.
2. Check the image test results for Linux amd64 and arm64. Look for readiness, sign-in, a Git push and retrieval of the same commit after container replacement. Confirm the Dockerfile and image test include the applicable upstream notices.
3. For an already published image, inspect `docker buildx imagetools inspect ruthercode/gitcrab:sha-<full-commit-id>` after replacing the placeholder. Record the index and platform digests. Compare each platform with the tested image metadata. For a candidate awaiting publication, mark public verification pending.
4. List missing evidence and unresolved recovery or migration risks. Never dispatch a workflow, push an image, create a tag or deploy as part of this check.

Example report — “Blocked. Quality passed for the candidate, but the arm64 test is missing. No publication attempted.”
