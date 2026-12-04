<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img src="docs/logo-light.svg" alt="wordrust" width="420">
  </picture>
</p>

**Move your WordPress site to a fast, self-hosted Rust CMS, keep your URLs and your users' logins, and extend it with an AI engineer that writes real, tested, sandboxed code you can roll back.**

> [!WARNING]
> **Developer preview. Not production-ready.** wordrust is under active development by a solo maintainer. Expect breaking changes to data formats, APIs and the module contract, missing features, and rough edges. Run it on your own machine or a throwaway server. Don't put a site you care about, real customer data or real payments on it yet. "wordrust" is a working name and may change.

## Why wordrust

wordrust isn't a copy of WordPress. It's a new CMS built to be **easy to move to** and **safe to extend**.

- **Bring your real site, not just its posts.** Import content, media, menus, redirects, custom post types and ACF fields, SEO data, forms, block themes and WooCommerce stores. Dry-run the import, check every old URL in a per-URL report, compare the old and new sites page by page, and cut over gradually while the old site still serves what isn't moved yet.
- **Your users keep their logins.** wordrust verifies every WordPress password-hash format, including the old phpass hashes of long-running sites and WordPress 6.8+ bcrypt, so people sign in with the passwords they already have. No mass password reset.
- **Old URLs keep working.** Permalinks, `?p=` links and `/wp-content/uploads/…` paths redirect to their new homes.
- **Extend it without trusting the extension.** Site features are WebAssembly components that run in a sandbox with only the capabilities they declare. They're installed and swapped live, without recompiling the server or restarting it.
- **An AI engineer you stay in charge of.** Describe a change in chat. The agent plans it, writes a module in a git worktree, builds and tests it in an isolated sandbox, and shows you the diff and a live preview. Nothing ships until a human approves, and every release can be rolled back.
- **Built for traffic.** A Rust core (axum, sqlx/Postgres, minijinja) with page, fragment and query caches, so pages that can't be cached are still fast.
- **Yours, on your server.** One directory holds the site, its code (a git repo) and its data, and survives container rebuilds. Nothing depends on a vendor's cloud, and the site works fully with AI switched off.

### Trade-offs

- **PHP doesn't run.** WordPress plugins and PHP themes don't execute. Their data imports, block themes convert, and plugins can be converted into modules, but that's a conversion, not a drop-in.
- **A new admin.** The admin and editor are wordrust's own, designed to feel familiar to WordPress users, but they aren't wp-admin or Gutenberg.
- **Postgres only,** and a persistent server (a VPS or Docker), not shared PHP hosting or serverless platforms.
- **Early.** It's a developer preview with no release binaries yet; see [Project status](#project-status).

## Contents

- [Why wordrust](#why-wordrust)
- [Project status](#project-status)
- [Features](#features)
- [Quick start (local)](#quick-start-local)
- [Running with Docker Compose](#running-with-docker-compose)
- [Importing a WordPress site](#importing-a-wordpress-site)
- [The AI engineer](#the-ai-engineer)
- [Connecting AI clients over MCP](#connecting-ai-clients-over-mcp)
- [Commerce and Stripe](#commerce-and-stripe)
- [Configuration](#configuration)
- [Command-line reference](#command-line-reference)
- [Extending wordrust](#extending-wordrust)
- [Operations: data, backups, releases](#operations-data-backups-releases)
- [Security notes](#security-notes)
- [Known limitations](#known-limitations)
- [Repository layout](#repository-layout)
- [Development and tests](#development-and-tests)
- [Documentation](#documentation)
- [Contributing, security reports and licence](#contributing-security-reports-and-licence)

## Project status

Every milestone of the plan is built, but none has passed all of its acceptance criteria yet. The open items are mostly runs on real infrastructure (Linux benchmark hardware, live AI-provider runs, Stripe test mode with real keys, claude.ai on a public domain). The per-milestone detail is in [`docs/definition-of-done.md`](docs/definition-of-done.md), and the task cards in [`docs/backlog/`](docs/backlog/README.md).

| Area | State in this preview |
|---|---|
| Content: pages, posts, custom types, media, menus, redirects, revisions, scheduling, previews | Built and tested |
| Themes, public rendering, caching, feeds, sitemaps, search | Built and tested; two bundled themes |
| WordPress import (WXR, REST, media, users, T0 plugin data) and the migration wizard | Built and tested against generated WordPress fixtures |
| Block-theme conversion | Built; tested on Twenty Twenty-Five |
| Design-from-URL | CLI only (`cms theme design`); the admin flow needs a capture service that isn't built |
| AI engineer (change requests, sandbox, checks, approval, release, rollback) | Built; tested with recorded model responses. **Live runs against real models haven't been evaluated yet.** |
| Plugin conversion | Pipeline built; the scoring command (`cms plugins eval`) is not; live conversions not yet evaluated |
| Commerce (products, cart, checkout, Stripe, WooCommerce import) | Built; tested against a local Stripe stand-in, **not yet against real Stripe test mode** |
| MCP endpoint with personal access tokens and OAuth 2.1 | Built; tested with Claude Code. claude.ai remote connection not yet verified |
| Docker Compose deployment | Ran in CI; not yet verified end to end on a fresh Linux host |
| Performance targets | Measured on macOS only; the Linux baseline is still to do |
| Release binaries and published images | **None yet.** Build from source |

## Features

### Content and site

- **Schema-driven content.** Object types are TOML files (`schemas/core/` ships article, page, category and tag). Add your own types and fields; the database migrations are generated and expand-only.
- **Editor:** Tiptap rich text and section-based page bodies, autosave, revisions with restore, scheduling, trash with auto-purge, sticky posts, and signed preview links.
- **Visual editor** (`/admin/design`): layers, styles and design tokens, with "Ask AI" scoped to a selection.
- **Media:** content-addressed uploads, responsive variants on demand (320–2560 px, WebP plus the original format; AVIF behind a build feature), EXIF stripping, SVG sanitising, private media with signed URLs, and an integrity job.
- **Taxonomies, menus** (theme locations, up to three levels), **redirects** (automatic on slug changes and imports; manual exact and prefix rules with loop checks), **permalinks**.
- **Forms:** a builder, submissions, honeypot and rate limits, file uploads, mail templates and retention.
- **Feeds and SEO:** RSS and Atom, XML sitemaps, Open Graph tags, `noindex`.
- **Search** at `/search?q=` (and WordPress-style `/?s=`).
- **Users and roles:** admin, editor, author; registration, email verification and password reset; argon2id passwords.
- **Email:** captured to a log by default; SMTP when configured.
- **Caching:** a page cache with stale-while-revalidate, a fragment cache and a query cache, invalidated by tag through Postgres `NOTIFY`.
- **Themes:** minijinja templates, sections, layouts and `tokens.json`. Two bundled themes: `default` (calm, readable) and `ledger` (bold, editorial). Island JavaScript ships with SRI under a strict Content Security Policy.

### Admin

A Vue 3 single-page app at `/admin/`: dashboard, content, taxonomies, menus, redirects, forms, store (orders, coupons, settings), plugins, media, import and the migration wizard, AI change requests, releases, access tokens, users, email, appearance (themes, theme import), the visual editor, developer pages (health, logs, jobs, module contracts, performance) and settings (permalinks, modules, git remote). It targets WCAG 2.2 AA, checked with axe in the test suite.

### Migration from WordPress

- **WXR import** of posts, pages, terms, menus and users, including WordPress password hashes so people can sign in with their old passwords.
- **Media** from a copy of `wp-content/uploads`, or fetched from the old site (public addresses only).
- **REST source:** build an export over the WordPress REST API with an application password.
- **Plugin data importers:** Custom Post Type UI and ACF, Yoast and Rank Math, Redirection, Contact Form 7 and Flamingo.
- **Migration wizard:** an inventory, type mapping, a dry run into a staging schema, a per-URL report, then commit.
- **Old URLs:** old permalinks, `?p=` links and `/wp-content/uploads/…` paths redirect to the new ones.
- **Parity crawl** (`cms import parity`) compares the old and new sites page by page.
- **Themes:** convert a block theme (`cms theme convert`), or generate one from a captured design.
- **WooCommerce:** catalogue, settings, customers and orders, from an SQL dump (HPOS and legacy storage).
- **Plugin conversion:** upload a plugin; a licensing gate decides between source-informed conversion (GPL), a spec-only clean room, or declining; the AI engineer converts it into a module with golden tests.
- **Cutover:** a Caddy "strangler" config serves migrated URLs from wordrust and the rest from the old site while you move ([`docs/ops/cutover.md`](docs/ops/cutover.md)).

### Commerce

Products and variants as content, carts and checkout that work without JavaScript, coupons, inventory, tax rates, shipping zones, customers, orders (cancel, fulfil, refund) and order emails. Money is integer cents; the pricing pipeline is checked against WooCommerce's totals on 50 carts. Payments use Stripe Checkout with signed, idempotent webhooks.

## Quick start (local)

This runs wordrust on your machine for trying it out. Expect the first build to take several minutes.

### Prerequisites

| Tool | Version | Notes |
|---|---|---|
| [rustup](https://rustup.rs) | — | The toolchain (Rust 1.98.0) and the `wasm32-wasip2` target are pinned in [`rust-toolchain.toml`](rust-toolchain.toml) and install themselves on the first build |
| PostgreSQL | 17 or 18 | The server, plus `psql` and `createdb` on your `PATH` |
| Node.js | 20.19 or newer | Builds the admin |
| git | any recent | The site's code lives in a git repo |
| Docker | optional | Only for the AI engineer's sandbox and the Compose deployment |

**If you installed Rust with Homebrew,** its `rustc` can't build WebAssembly. Put rustup's toolchain first: `export PATH="$HOME/.cargo/bin:$PATH"`.

**If you installed `postgresql@17` with Homebrew,** it doesn't put `psql` on your `PATH`: `export PATH="/opt/homebrew/opt/postgresql@17/bin:$PATH"`.

### Run it

```sh
git clone https://github.com/jcroucher/wordrust.git
cd wordrust
scripts/dev.sh
```

`scripts/dev.sh`:

1. creates the `wordrust_dev` database if it's missing;
2. builds the admin when it's missing or out of date;
3. builds `cms`, runs the migrations and `cms init` (the `./data` directory and the site's git repo);
4. on the first run only, creates an admin user (`admin@example.com`, or set `CMS_ADMIN_EMAIL`) and **prints its password once**; save it;
5. serves the site on <http://127.0.0.1:8080> and the admin on <http://127.0.0.1:8080/admin/>.

By default the script connects to Postgres over the Unix socket in `/tmp` as your user, which is how Postgres.app and Homebrew set it up on macOS. **On Linux** (or any other setup), create the database yourself and point the script at it:

```sh
createdb wordrust_dev
CMS_DATABASE_URL=postgres://me:secret@localhost/wordrust_dev scripts/dev.sh
```

`dev.sh` doesn't start the AI engineer, so the admin shows the AI as offline. Everything else works. See [The AI engineer](#the-ai-engineer) to turn it on.

## Running with Docker Compose

The Compose stack runs `cms` and Postgres as read-only containers with fixed UIDs; all state lives in a bind-mounted data root that survives rebuilds, `down -v` and image upgrades. No images are published yet, so Compose builds them from source.

```sh
cp deploy/env.example deploy/.env        # set POSTGRES_PASSWORD (and read the rest)
docker compose -f deploy/compose.yml up -d --build
docker compose -f deploy/compose.yml run --rm site-init
```

Then create the first admin, in one of two ways:

- **The install wizard.** On a fresh install, `cms` writes a one-time setup code to `data/secrets/install.token` and logs it (`docker compose -f deploy/compose.yml logs cms`). Open `/admin/install`, enter the code, and follow Site → Admin → Theme → AI provider (optional) → key backup. The last step hands you the master key that seals stored secrets: keep it somewhere safe.
- **The CLI:** `docker compose -f deploy/compose.yml run --rm cms user create --email you@example.com --role admin` prints a generated password.

Compose profiles add optional services:

| Profile | Services | Use |
|---|---|---|
| (default) | `data-root`, `cms`, `postgres` | The site |
| `init` | `site-init` | Creates the site's git repo (run once) |
| `ops` | `ops` | Import, restore and reset as root; wrapped by [`deploy/wordrust`](deploy/wordrust) |
| `ai` | `builder`, `sandbox`, `pg-preview` | The AI engineer and its sandbox |

[`deploy/wordrust`](deploy/wordrust) wraps the common host operations (`rebuild`, `upgrade`, `import`, `restore`, `reset`), each with a pre-flight backup first. To upgrade, run `git pull`, then `deploy/wordrust upgrade`: it backs up, rebuilds the images from your checkout and restarts. Details: [`docs/ops/docker.md`](docs/ops/docker.md) and [`docs/ops/persistence.md`](docs/ops/persistence.md).

## Importing a WordPress site

1. In WordPress: **Tools → Export → All content**. Optionally zip `wp-content/uploads`.
2. In wordrust: **Import → WordPress** (`/admin/import`). Upload the export and the uploads zip, or tick "fetch media from the original site". For a fuller migration with a dry run and a per-URL report, use **Migrate** (`/admin/migrate`).
3. Read the report: counts, items that need review (unsupported blocks or shortcodes), redirects, and the authors who need a password reset.

**Keeping users' passwords.** A WordPress export file doesn't contain password hashes. To carry them over, also give wordrust a database dump (from `mysqldump`; it's read as data, never run) or a CSV with `user_login,user_email,user_pass,role`. Without one, users are imported and asked to reset their passwords.
4. Open your old URLs on wordrust: they redirect to the new ones.

From the command line:

```sh
target/debug/cms import wxr export.xml --uploads path/to/wp-content/uploads --users wordpress-dump.sql
```

Try it with the bundled fixture, a generated WordPress 7.1.3 export: `fixtures/wp/basic-site.xml` with `--uploads fixtures/wp/uploads`.

Migration guides: [site](docs/migration/site.md), [themes](docs/migration/themes.md), [plugins](docs/migration/plugins.md), [commerce](docs/migration/commerce.md), [cutover](docs/ops/cutover.md).

## The AI engineer

The AI engineer turns a request ("add an events calendar with RSVPs") into a WebAssembly module in your site's git repo, through a lifecycle a human controls:

1. **Chat and plan.** The agent asks up to three questions and proposes a plan. You approve it.
2. **Implement.** The builder creates a git worktree and a preview database, then loops edit → build → test in the sandbox.
3. **Checks.** fmt, clippy, tests, a migration dry run, `cargo-deny`, gitleaks and a performance budget.
4. **Review.** You see the diff and a live preview at `/preview/<change-request>/…`.
5. **Approve.** An admin approves with a password step-up. The agent can never approve its own work, and approval isn't reachable over MCP.
6. **Release.** The module is sealed into a release, merged and swapped in without a restart.
7. **Watch and roll back.** For ten minutes the release is watched and rolled back automatically on regressions; you can roll back any recent release by hand.

### Turning it on

The AI engineer runs in the `builder` service, with untrusted builds in the `sandbox` service. The supported way to run them is the Compose `ai` profile:

```sh
# in deploy/.env
CMS_LLM_PROVIDER=anthropic          # anthropic | openai | openai-compatible
CMS_LLM_API_KEY=...                 # or CMS_LLM_API_KEY_FILE, ANTHROPIC_API_KEY, OPENAI_API_KEY
# CMS_LLM_MODEL=claude-opus-5-5     # default for anthropic; gpt-6.1-sol for openai
# CMS_LLM_BASE_URL=http://host:11434/v1   # openai-compatible (Ollama, vLLM, LM Studio) also needs CMS_LLM_MODEL

docker compose -f deploy/compose.yml --profile ai up -d --build
```

Things to know before you turn it on:

- **It sends your site's code and content to the model provider you choose,** and costs money. Each change request is capped at **$10 or 5 million tokens** by default (`BUILDER_AGENT_BUDGET_USD`, `BUILDER_AGENT_BUDGET_TOKENS`). There is no monthly cap yet.
- **Untrusted code runs only in the sandbox:** a read-only container with no capabilities, no secrets, no Docker socket and only an internal network. `BUILDER_SANDBOX=local-unsafe-dev` (with `BUILDER_ALLOW_UNSAFE_LOCAL=1`) runs AI-written code **as your own user with no sandbox**; it exists for core development only.
- **Live-model quality hasn't been evaluated in this preview.** The lifecycle is tested with recorded responses.
- **When the AI is offline** (no provider, the builder isn't running, or the last call failed) the admin says why and disables sending. The site itself never depends on it.

Details: [`docs/ai-agent.md`](docs/ai-agent.md), [`docs/ops/releases.md`](docs/ops/releases.md).

## Connecting AI clients over MCP

wordrust serves [MCP](https://modelcontextprotocol.io) at `/mcp`. Tools cover content (list, get, create, update, publish, trash per type), module commands and queries, email deliveries, and opening a change request. Approval, deploy and release are never exposed.

1. In the admin, open **Access tokens**, choose scopes (`content:read`, `content:write`, `content:publish`, `modules:query`, `modules:command`, `modules:admin`, `diagnostics:read`, `changes:create`) and create a token. The page shows a ready-made command:

   ```sh
   claude mcp add --transport http wordrust http://127.0.0.1:8080/mcp \
     --header "Authorization: Bearer <token>"
   ```

2. Remote clients can also use OAuth 2.1 (PKCE, client ID metadata documents and dynamic registration), with consent by a signed-in staff member. Limit which clients may register with `CMS_OAUTH_ALLOW` / `CMS_OAUTH_DENY`.

Details, including Cursor and VS Code: [`docs/ops/mcp.md`](docs/ops/mcp.md).

## Commerce and Stripe

Add products under **Store**, then set your Stripe secret key and webhook secret in **Store → Settings → Payments** (they're sealed with the master key). Point a Stripe webhook at `https://<your-site>/commerce/webhooks/stripe`. Payment is confirmed by the webhook, by a check on the return page, and by a sweep every ten minutes that also picks up refunds. **This preview hasn't been run against real Stripe test mode yet; use test keys only.** Details: [`docs/ops/payments.md`](docs/ops/payments.md), [`docs/migration/commerce.md`](docs/migration/commerce.md).

## Configuration

`cms` reads `./cms.toml` if present (or the file named by `--config` / `CMS_CONFIG`); environment variables override it. The most useful settings:

| Variable | Default | Purpose |
|---|---|---|
| `CMS_DATABASE_URL` | `postgres:///wordrust?host=/tmp` | Postgres connection |
| `CMS_DATA_DIR` | `./data` | The data root: uploads, the site repo, releases, secrets, backups |
| `CMS_BIND` | `127.0.0.1:8080` | Listen address |
| `CMS_BASE_URL` | `http://127.0.0.1:8080` | Public URL. An `https://` URL turns on `Secure` cookies; **set it behind a TLS proxy** |
| `CMS_THEME` | `default` | Active theme at first start |
| `CMS_LOGIN_IP_LIMIT` | `10` | Failed sign-ins per IP per window. Behind a proxy every client shares one IP; see [Security notes](#security-notes) |
| `CMS_UPDATE_CHECK` | on | Admins see a notice when a newer release exists (asks GitHub at most every 12 h). `off` for no outbound request |
| `CMS_EMAIL_TRANSPORT` | `capture` | `smtp` to send mail; see [`docs/ops/email.md`](docs/ops/email.md) |
| `CMS_SMTP_HOST`, `_PORT`, `_TLS`, `_USERNAME`, `_PASSWORD` / `_PASSWORD_FILE` | — | SMTP settings |
| `CMS_LLM_PROVIDER`, `CMS_LLM_MODEL`, `CMS_LLM_API_KEY` / `_FILE`, `CMS_LLM_BASE_URL` | off | The AI engineer's model (builder only) |
| `CMS_OAUTH_ALLOW`, `CMS_OAUTH_DENY`, `CMS_OAUTH_CIMD`, `CMS_OAUTH_DCR` | open | Which OAuth clients may connect to MCP |
| `CMS_MCP_TOKEN_RATE`, `CMS_MCP_CLIENT_RATE`, `CMS_OAUTH_TOKEN_RATE` | 300, 1200, 60 | MCP rate limits per minute |
| `CMS_BACKUP_NIGHTLY` | on | Nightly backups into `data/backups` |
| `CMS_BACKUP_RESTIC_REPOSITORY` | — | Optional off-host backup copy with restic |

<details>
<summary>All other settings</summary>

- **Paths:** `CMS_SCHEMAS_DIR` (`./schemas`), `CMS_THEMES_DIR` (`./themes`), `CMS_ADMIN_DIR` (`./admin/dist`), `CMS_SITE_TEMPLATE_DIR` (`./templates/site`), `CMS_MODULES_DIR`, `CMS_REQUIRE_MOUNT` (refuse to start unless the data root is a mount point), `CMS_FIX_OWNERSHIP`.
- **Database pool:** `CMS_DB_POOL_MAX` (16), `CMS_DB_POOL_MIN` (2), `CMS_DB_ACQUIRE_TIMEOUT_MS` (5000), `CMS_DB_IDLE_TIMEOUT_S` (600), `CMS_DB_STATEMENT_CACHE` (512), `CMS_PREVIEW_DATABASE_URL`.
- **Caches:** `CMS_PAGE_CACHE` (on), `CMS_PAGE_CACHE_MB` (32), `CMS_PAGE_CACHE_TTL` (300), `CMS_PAGE_CACHE_SWR` (60), `CMS_PAGE_CACHE_MAX_AGE` (0); `CMS_FRAGMENT_CACHE` (on), `CMS_FRAGMENT_CACHE_MB` (16), `CMS_FRAGMENT_CACHE_PER_USER` (2000); `CMS_QUERY_CACHE` (on), `CMS_QUERY_CACHE_MB` (16).
- **Forms:** `CMS_FORM_RATE` (10), `CMS_FORM_SITE_RATE` (60).
- **Releases:** `CMS_RELEASE_WATCH_SECS` (600), `CMS_RELEASE_CHECK_SECS` (5), `CMS_RELEASE_MIN_SAMPLES` (20), `CMS_ROLLBACK_WINDOW` (10), `CMS_PURGE_GRACE_DAYS` (7).
- **Backups:** `CMS_BACKUP_RESTIC_PASSWORD_FILE` (`secrets/restic.password`), `CMS_RESTIC_BIN` (`restic`), `CMS_BACKFILL_BATCH` (1000).
- **Module egress:** `CMS_EGRESS_PROXY`, `CMS_EGRESS_RESOLVE`, `CMS_EGRESS_PRIVATE_HOSTS`.
- **Email:** `CMS_EMAIL_FROM`, `CMS_EMAIL_CAPTURE_ONLY`.
- **Git:** `CMS_GIT_LOCAL_REMOTES`.
- **Updates:** `CMS_UPDATE_FEED`.
- **LLM:** `CMS_LLM_EFFORT`, `CMS_LLM_TIMEOUT_SECS` (600).
- **Builder:** `BUILDER_SANDBOX` (`remote` | `docker` | `local-unsafe-dev`), `BUILDER_SANDBOX_URL`, `BUILDER_SANDBOX_IMAGE`, `BUILDER_SANDBOX_NETWORK`, `BUILDER_SANDBOX_DATABASE_URL`, `BUILDER_STEP_TIMEOUT_SECS` (900), `BUILDER_PERF_BUDGET`, `BUILDER_GITLEAKS`, `BUILDER_CARGO_DENY`, `BUILDER_CLONE_DRY_RUN`, `BUILDER_CLONE_DATABASE_URL`, `BUILDER_CLONE_MAX_BYTES`, `BUILDER_CRATE_MIRROR`, `BUILDER_CRATES_INDEX_URL`, `BUILDER_CRATES_DOWNLOAD_URL`, `BUILDER_CRATES_API_URL`, `BUILDER_OSV_URL`, `BUILDER_PREVIEW_MASKED_ROWS`, `BUILDER_AGENT_CONTEXT_TOKENS` (60000), `BUILDER_AGENT_BUDGET_USD` (10), `BUILDER_AGENT_BUDGET_TOKENS` (5000000), `BUILDER_LLM_PRICES`.
- **Compose only** (`deploy/.env`): `POSTGRES_PASSWORD`, `PREVIEW_DB_PASSWORD`, `CMS_PUBLISH` (`127.0.0.1:8080`), `DATA_ROOT`.

</details>

## Command-line reference

`cms` is one binary for the server and every operation. Run `cms <command> --help` for flags.

| Command | What it does |
|---|---|
| `serve [--role all\|web\|jobs]` | Run migrations, then serve the site, admin and APIs and/or run the job worker |
| `migrate`, `init`, `healthcheck` | Apply migrations; create the data root and site repo; probe `/healthz` |
| `user create --email … [--role admin\|editor\|author]` | Create a user (prints a generated password unless you give one) |
| `token create\|list\|revoke` | Personal access tokens for MCP and the REST API |
| `oauth client-add\|client-delete` | Pre-register OAuth clients |
| `import wxr <file> [--uploads DIR] [--fetch-media] [--users …]` | Import a WordPress export |
| `import rest --url … --user … --app-password …` | Build an export over the WordPress REST API |
| `import parity --old … --new …` | Compare the old and new sites page by page |
| `import <bundle.zip>` / `export [--out]` | Restore or create a full export bundle |
| `backup create\|list\|verify\|prune\|restore\|scrub\|purges\|purge-cancel` | Backups (database, site repo and uploads) and their checks |
| `reset`, `upgrade --postgres --target URL` | Reset the install; move to a new Postgres major version |
| `approve --cr …` | Approve a change request from the terminal (password step-up) |
| `release activate\|list` | Activate a release directory; list releases |
| `module list`, `module retention <module> keep\|purge` | Installed modules; what happens to a removed module's data |
| `contracts diff` | Breaking-change check between module contract versions |
| `codegen`, `codegen-ts` | Generate Rust / TypeScript types from the site's schemas |
| `theme convert\|generate\|design` | Convert a WordPress block theme; build a theme from a captured design |
| `domain change --from URL`, `domain status` | Move the site to a new domain, rewriting links and redirecting the old host |
| `emails` | Show captured outgoing email |
| `perf seed`, `perf plan-gate` | Seed data for load tests; check query plans |

Two more binaries ship in the workspace: `builder` (`serve`, `checks`, `mirror-sync`, `sandbox-agent`, `eval run`) and `test-host`, which runs a module's scenarios, golden tests and performance checks.

## Extending wordrust

### Object types

Add a TOML file under your site's `schemas/` (or a module's `schemas/`). wordrust validates it, generates expand-only database migrations, and `cms codegen` generates Rust types for modules. Format: [`docs/module-theme-formats.md`](docs/module-theme-formats.md) and [`docs/data-model.md`](docs/data-model.md).

### Modules

Modules are synchronous Rust compiled to WebAssembly components. They declare capabilities in `module.toml` and can only reach the host functions those grant (objects, types, email, jobs, HTTP egress, settings, logging).

```rust
use cms_sdk::prelude::*;

/// A command: a named, permissioned write, exposed as REST, an admin action and an MCP tool.
#[cms::command("events.rsvp@1", permission = "authenticated")]
pub fn rsvp(input: RsvpInput, ctx: &Ctx) -> Result<RsvpOutput> { /* … */ }

/// A query: a read on a read-only snapshot.
#[cms::query("events.attendees@1", permission = "events.manage")]
pub fn attendees(input: AttendeesInput, ctx: &Ctx) -> Result<AttendeesOutput> { /* … */ }
```

Modules can also subscribe to events (`#[cms::on]`), run background jobs (`#[cms::job]`), intercept saves (`#[cms::interceptor]`), transform values (`#[cms::filter]`) and hook lifecycle phases (`#[cms::lifecycle]`).

- SDK guide: [`crates/cms-sdk/SDK.md`](crates/cms-sdk/SDK.md); host contract: [`wit/`](wit/); full spec: [`docs/extension-api.md`](docs/extension-api.md).
- Examples in [`examples/modules/`](examples/modules/): `events` (the reference module), `toc-plus`, `press-titles`.
- Build and test:

  ```sh
  cargo build --manifest-path examples/Cargo.toml --target wasm32-wasip2 --release
  cargo test --manifest-path examples/Cargo.toml
  ```

### Themes

A theme is a directory of minijinja templates, sections, layouts, snippets and `tokens.json` with a `theme.toml`. Start from [`themes/default`](themes/default) or [`themes/ledger`](themes/ledger). Format: [`docs/module-theme-formats.md`](docs/module-theme-formats.md).

## Operations: data, backups, releases

- **One data root.** Everything stateful lives under `data/` (or `CMS_DATA_DIR`): `site/` (the site's git repo), `uploads/`, `releases/`, `cache/`, `secrets/`, `backups/`, `imports/`. Containers are stateless and read-only. On every start `cms` checks that the database, uploads and site repo belong to the same install and refuses to start if one is missing or from another install. **Never commit `data/`.**
- **Back up `data/secrets/master.key`.** It seals stored secrets such as Stripe and SMTP credentials.
- **Backups:** nightly by default (keeps 7 daily, 4 weekly, 6 monthly), verified by restoring into a scratch database; optional off-host copies with restic. [`docs/ops/backups.md`](docs/ops/backups.md)
- **Releases:** every module change is a sealed release you can roll back. [`docs/ops/releases.md`](docs/ops/releases.md)
- **Git remote:** push the site repo to GitHub or anywhere else over HTTPS or SSH. [`docs/ops/git-remote.md`](docs/ops/git-remote.md)
- **Email and media:** [`docs/ops/email.md`](docs/ops/email.md), [`docs/ops/media.md`](docs/ops/media.md).

## Security notes

- **Default bind is `127.0.0.1`.** Compose publishes on `127.0.0.1:8080` too. To expose wordrust, put a TLS reverse proxy (Caddy, nginx) in front.
- **Behind a proxy:** set `CMS_BASE_URL=https://your.domain` (or session cookies won't be marked `Secure`), and add HSTS at the proxy. wordrust doesn't read `X-Forwarded-For` yet, so every client appears to come from the proxy: set `CMS_LOGIN_IP_LIMIT=0`. That turns off per-IP limits; per-account lockout (10 failures per 15 minutes) still applies.
- **No two-factor sign-in yet.** Use long, unique passwords.
- **OAuth client registration is open by default** (consent still needs a signed-in staff member). Restrict it with `CMS_OAUTH_ALLOW`.
- **Outbound requests:** the update check (GitHub, `CMS_UPDATE_CHECK=off` to disable), media fetches during import, the AI provider, Stripe and SMTP when you configure them. No telemetry.
- The threat model and its open items: [`docs/security/threat-model.md`](docs/security/threat-model.md).

To report a vulnerability, see [`SECURITY.md`](SECURITY.md). Please don't open a public issue.

## Known limitations

- **Comments** are counted during import but not imported or displayed; there is no comments feature yet.
- **No multilingual support.**
- **WordPress widgets** aren't migrated; the `more`, `nextpage`, `archives`, `calendar` and `latest-comments` blocks are dropped (and listed in the import report).
- **WooCommerce:** product categories and tags aren't imported; grouped and external products, postcode/city tax rates and shipping methods beyond the built-in ones aren't supported.
- **Design-from-URL** works from the CLI only.
- The update notice doesn't verify signatures yet; there are no signed images or SBOMs.
- Tested on macOS and in Linux CI. Windows is not supported.

## Repository layout

| Path | What's there |
|---|---|
| `crates/cms` | The `cms` binary (CLI and server entry point) |
| `crates/cms-core` | The server library: config, database, auth, content, routes, media, REST, MCP, OAuth, commerce, imports, ops |
| `crates/cms-theme` | The minijinja theme engine and public renderer |
| `crates/cms-richtext` | Tiptap JSON → HTML, byte-compatible with `@tiptap/html` |
| `crates/cms-schema` | TOML type schemas: validation, DDL, the expand-only diff, codegen |
| `crates/cms-host` | The Wasmtime module host |
| `crates/cms-sdk`, `cms-sdk-macros` | The guest SDK for modules |
| `crates/cms-llm` | LLM providers: Anthropic, OpenAI, OpenAI-compatible, recorded fixtures |
| `crates/builder` | The AI engineer: site repo, worktrees, sandbox, checks, merges, agent loop, evals |
| `crates/test-host` | Module scenario, golden and performance runner |
| `crates/cms-release`, `cms-deploy` | Building, sealing and loading releases |
| `crates/cms-wp` | WordPress formats: WXR, blocks, shortcodes, PHP serialisation, password hashes |
| `crates/cms-themeconv` | Theme conversion and design-from-URL |
| `crates/cms-plugconv` | Plugin intake, licence detection, conversion planning |
| `crates/cms-commerce` | Money and the pricing pipeline |
| `admin/` | The Vue 3 + Vite admin |
| `schemas/` | Core and commerce object types |
| `themes/` | Bundled themes |
| `templates/site/` | The template for a new site repo |
| `wit/` | The host–module contract (WIT) |
| `examples/` | Example modules and generated site types |
| `deploy/` | Dockerfile, Compose file, env example, Caddy configs, the `wordrust` host script |
| `e2e/` | Playwright end-to-end tests |
| `fixtures/` | Generated WordPress sites, themes, plugins and recorded LLM sessions for tests |
| `scripts/` | Dev server, e2e, perf, rebuild-survival and fixture scripts |
| `tools/oracle/` | The plugin-behaviour oracle used for conversion goldens |
| `spikes/` | The early technical spikes (historical) |
| `docs/` | Plan, ADRs, specs, ops guides, backlog |

## Development and tests

| Suite | Command | Needs |
|---|---|---|
| Rust unit and integration tests | `cargo test --workspace` | Postgres (`CMS_TEST_DATABASE_URL`; default: `/tmp` socket as `$USER`, database `wordrust_test`) |
| Lint | `cargo fmt --check`, `cargo clippy --workspace --all-targets` | — |
| Example modules | see [Modules](#modules) | the `wasm32-wasip2` target |
| Admin | `cd admin && npm ci && npm test` (Vitest + axe), `npm run typecheck`, `npm run build` | Node 20.19+ |
| End to end | `scripts/e2e.sh` (Playwright; builds the admin and `cms`, creates `wordrust_e2e`, starts a Stripe stand-in) | Postgres, Node, `zip` |
| Supply chain | `cargo deny check`, `gitleaks git` | cargo-deny, gitleaks |
| Docker | `scripts/rebuild-survival.sh`, `scripts/strangler-test.sh`, `scripts/wp-fixture-live.sh` | Docker, Linux for rebuild-survival |
| Performance | `scripts/perf/run.sh` | Postgres, [oha](https://github.com/hatoo/oha) |

CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs the Rust, admin, image, e2e, supply-chain and Docker jobs on pull requests; nightly and perf workflows run on demand. CI replays recorded model responses and never calls a live provider.

## Documentation

- [`docs/README.md`](docs/README.md): the documentation index; [`docs/PLAN.md`](docs/PLAN.md): the master plan; [`docs/adr/`](docs/adr/README.md): decision records.
- Specs: [data model](docs/data-model.md), [extension API](docs/extension-api.md), [module and theme formats](docs/module-theme-formats.md), [AI agent](docs/ai-agent.md), [performance](docs/performance.md), [content features](docs/content-features.md).
- [Architecture](docs/architecture/overview.md), [threat model](docs/security/threat-model.md), [roadmap](docs/roadmap.md), [definition of done](docs/definition-of-done.md), [maintainer notes](docs/maintainers.md).
- [`AGENTS.md`](AGENTS.md): instructions for AI coding agents working on this repo.

## Contributing, security reports and licence

- **Contributing:** issues and discussion are welcome. See [`CONTRIBUTING.md`](CONTRIBUTING.md) before opening a pull request.
- **Security:** report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).
- **Licence:** use it, change it, ship it. Almost everything is [Apache-2.0](LICENSE), a permissive licence. The exceptions, listed in [`NOTICE`](NOTICE):
  - **`crates/cms-wp`** is GPL-2.0-or-later, because parts of it are ported from WordPress. The `cms` binary links it, so if you **distribute** a `cms` binary (not just run it), the combined program falls under the GPL (version 3, since Apache-2.0 and GPLv2 don't combine): pass on the source. Running wordrust for your own sites, including as a hosted service, has no such obligation.
  - The Twenty Twenty-Five theme fixture and the `toc-plus` / `press-titles` example modules are GPL-2.0-or-later; the theme's fonts are OFL-1.1.
  - Modules the AI engineer converts from WordPress plugins are GPL-2.0-or-later and stay in your site's repo.
- **Trademarks:** wordrust is not affiliated with or endorsed by the WordPress Foundation, Automattic or WooCommerce. WordPress® and WooCommerce® are trademarks of their respective owners and are used here only to describe compatibility.
