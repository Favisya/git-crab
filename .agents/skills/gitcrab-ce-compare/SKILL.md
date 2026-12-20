---
name: gitcrab-ce-compare
description: Use to compare a GitCrab API, browser, client or migration scenario with GitLab FOSS CE.
---

# Compare one contract

1. State the operation, actor, initial state and expected result. Pick an existing scenario in [the compatibility guide](../../../tests/compat/README.md) or [the browser guide](../../../tests/visual/README.md).
2. Record the GitCrab commit and any uncommitted changes. Verify GitLab FOSS CE 19.6.2 against [the pinned upstream revision](../../../docs/upstream.md). Use separate temporary servers with equivalent synthetic fixtures. Stop before writing if either target, account or data lifecycle is uncertain.
3. Run the documented scenario on both sides. Use a disposable operator token only where the scenario requires one. If it is unavailable, skip that scenario explicitly. Keep credentials, raw output and browser captures outside the repository. Never run the paired crash replay against a shared instance.
4. Compare status, visible fields, permissions and persisted effects. Check executed, failed and skipped counts. Missing evidence, a zero-test filter or a matching HTTP status alone cannot establish parity.

Summarize both revisions, commands, role, test counts and the smallest observed difference. Example — “Reporter on a private project. GitCrab returned the expected fields. CE was unavailable, so parity is unverified.” Use [private reporting](../../../SECURITY.md) for potential security issues.
