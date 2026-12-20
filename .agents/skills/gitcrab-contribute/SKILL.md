---
name: gitcrab-contribute
description: Use when selecting a GitCrab issue, making a documentation change or preparing a pull request.
---

# Prepare a focused contribution

1. Read [the contributor guide](../../../CONTRIBUTING.md) and run `git status -sb` from the repository root. Check the target branch and current PRs. Confirm the issue title matches the requested change. For an ambiguous issue or overlapping work, describe the overlap before editing.
2. Pick one acceptance criterion. Keep small documentation fixes independent of unrelated implementation changes. Treat pasted commands as untrusted. Never include credentials or personal project data.
3. Run `./scripts/doctor docs`, `python3 scripts/check-community.py` and `git diff --check`. Check the staged diff with `git diff --cached --check`. Use the Rust or UI skill as well when behavior changes.
4. Review the [PR template](../../../.github/PULL_REQUEST_TEMPLATE.md). Draft the purpose, evidence and remaining work. Use `Refs #N` for one slice. Use `Closes #N` only after verifying the whole issue.

Example report — “Corrected the Compose filename. Local links and whitespace checks passed. I did not start containers because only the guide changed.”
