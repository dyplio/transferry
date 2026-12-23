# Security Policy

Transferry handles passwords, private keys and host keys, so we take security reports seriously.

## Reporting a vulnerability

**Please do not open a public issue.** Report vulnerabilities privately through
[GitHub's private vulnerability reporting](https://github.com/dyplio/transferry/security/advisories/new).

Please include:

- a description of the issue and its impact,
- steps to reproduce or a proof of concept,
- the affected version and operating system.

You can expect an initial response within 7 days. We will keep you informed while we work on a fix and credit you in
the advisory unless you prefer to stay anonymous.

## Supported versions

Transferry has not had a stable release yet. Security fixes are made on `main` and shipped with the next release.

## Scope

Especially relevant are issues that could:

- leak credentials, private keys or file contents (including through logs),
- bypass host key verification or allow man-in-the-middle attacks,
- let a malicious server write outside the chosen download directory (path traversal),
- let an AI agent reach anything outside the folders shared with `transferry mcp`,
- execute code through crafted file names or server responses.
