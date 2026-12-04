# Security policy

wordrust is a **developer preview**. It is not yet meant to run sites with real users, customer data or payments, but security reports are very welcome now, while the design can still change.

## Reporting a vulnerability

Please **don't open a public issue** for a security problem.

Report it privately through GitHub: go to the repository's **Security** tab and choose **Report a vulnerability**. Include:

- what an attacker can do, and what they need first (an account, a role, network access);
- steps or a proof of concept to reproduce it;
- the commit or version you tested.

You'll get an acknowledgement within a week. Fixes are made in private and released with credit to you, unless you'd rather not be named.

## Scope

In scope: the `cms` server and CLI, the admin, the REST and MCP APIs, OAuth, the module host and its sandboxing, the builder and sandbox containers, the importers, and the Docker deployment in `deploy/`.

Especially interesting:

- a WebAssembly module reaching anything its declared capabilities don't grant;
- code from the AI engineer running outside the sandbox, or the agent getting an approval token;
- cross-site scripting through imported content, media (including SVG) or themes;
- server-side request forgery through imports, media fetches or module egress;
- authentication, session, CSRF or OAuth flaws;
- losing or exposing data in `data/` across rebuilds, backups or restores.

Out of scope: the unsandboxed `BUILDER_SANDBOX=local-unsafe-dev` mode (it runs code as your user by design), the generated test fixtures, and the historical `spikes/`.

## Supported versions

Only the latest commit on `master` is supported during the preview.

The threat model and its known open items are in [`docs/security/threat-model.md`](docs/security/threat-model.md).
