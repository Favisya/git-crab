# GitCrab security policy

## Report a vulnerability privately

[Open a private vulnerability report on GitHub](https://github.com/git-rust/git-crab/security/advisories/new). Use this route for suspected access bypasses, exposed data, unsafe imports and other security issues. Keep reproduction details and proposed fixes out of public issues and pull requests while the report is under review.

Please include what you can safely share.

- GitCrab commit or image digest, installation method and affected component.
- The minimum account role and configuration needed to see the problem.
- Steps using your own disposable instance and synthetic projects, the expected result and the observed impact.
- Redacted logs or request IDs if they help locate the problem.

Keep tokens, passwords, cookies, SSH keys, private repository contents and database backups out of the report. If a credential was exposed, revoke it promptly. Avoid further testing on shared services or other people's data.

## Versions

GitCrab is experimental. Report problems on any revision and identify the affected build. Maintainers investigate against current `main`. Older images have no guaranteed backport schedule. See the [compatibility checklist](docs/compatibility.md) before evaluating a migration.

For ordinary bugs and setup questions, see [support](SUPPORT.md).
