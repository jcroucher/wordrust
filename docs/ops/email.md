# Email and accounts

How outgoing email is configured and delivered (E09b), and the account flows that use it: password reset, registration and invitations (E02-07..09). Code: `crates/cms-core/src/email.rs`, `email/`, `accounts.rs`.

## Transports

| Transport | What it does | When |
|---|---|---|
| `capture` (default) | Renders the email and records it in the `emails` table (subject and bodies kept), without sending. `cms emails` and the admin's **Email** screen list it. | Development, CI, e2e, and any site that hasn't set up SMTP. |
| `smtp` | Sends through lettre 0.11 over rustls: STARTTLS (default, port 587), implicit TLS (`tls`, 465) or plain (`none`, 25; a local relay only). | Production. |

The admin's **Email** screen (`PATCH /api/v1/email/settings`) switches between them and overrides the configured transport (setting `email.transport`). Switching to `smtp` sends to real recipients, so it needs a fresh password step-up and is audited (`email.transport_changed`). The same screen sends a test email (`POST /api/v1/email/test`) and shows the transport's error readably, e.g. *The SMTP server rejected the username or password (535)*.

## Configuration

`cms.toml`:

```toml
[email]
transport = "smtp"            # or "capture"
from = "My Site <hello@example.com>"   # default: noreply@<host of base_url>
smtp_host = "smtp.example.com"
smtp_port = 587               # default by smtp_tls: 587 / 465 / 25
smtp_tls = "starttls"         # starttls | tls | none
smtp_username = "hello@example.com"
smtp_timeout_secs = 15
capture_only = false          # true: never deliver externally (sandbox and CI hosts)
```

Env overrides: `CMS_EMAIL_TRANSPORT`, `CMS_EMAIL_FROM`, `CMS_EMAIL_CAPTURE_ONLY`, `CMS_SMTP_HOST`, `CMS_SMTP_PORT`, `CMS_SMTP_TLS`, `CMS_SMTP_USERNAME`.

**The SMTP password** comes only from the environment: `CMS_SMTP_PASSWORD`, or a file named by `CMS_SMTP_PASSWORD_FILE` (e.g. a Docker secret). `cms.toml` refuses an `smtp_password` key. The password is redacted in `Debug` output, never logged, never returned by the API (only `password_set`), and never part of an error message. [I] When the encrypted secret store (E07-08) lands, the password moves there and the admin can enter it.

## Delivery

- **Transactional.** `email::enqueue` writes the email row and a `core.email.send` job in the caller's transaction: a rolled-back command sends nothing.
- **Templates.** Rendered at delivery with minijinja, strict undefined: `<name>.subject`, `<name>.txt` and optionally `<name>.html` (auto-escaped). Core ships `core.password-reset`, `core.verify-email`, `core.user-invite`, `core.test` and a default `events.rsvp-confirmation` for the reference events module (`crates/cms-core/templates/email/`). A theme overrides any of them, or provides other module templates, in its `email/` directory: the active release's `theme/` when a release that ships a theme is live (the same theme the public renderer serves; a preview uses its bundle's), else the configured `themes_dir/theme`. Every template gets `site.title` and `site.url`. `core.verify-email` gets no `display_name`: it goes to an address nobody has proved yet, so nothing a registrant typed is echoed to it (theme overrides must not use it either; strict mode fails the release build if they do). `email::templates::check_theme` renders a theme's overrides against sample data, for the release build.
- **Retries.** A transient failure (4xx reply, timeout, refused connection) retries with the job queue's exponential backoff, up to `email::MAX_ATTEMPTS` (8, about ten minutes with the 5 s base). A permanent failure (5xx reply, bad credentials, missing template or variable) dead-letters at once. Either way a dead email has `status = 'dead'` and its last error.
- **Once.** A delivered email is never sent again (the job is deduplicated per email, and delivery skips rows that aren't `queued` or `failed`). The SMTP `Message-ID` is `<email-id@host>`, so a retry after an ambiguous failure can be deduplicated by the receiver. `email::enqueue_with_key` takes an idempotency key: a second enqueue with the same key returns the first email and queues nothing.
- **What is kept.** Sent email keeps its subject but not its body (bodies can hold single-use links). Captured email keeps both: it is the test mailbox.
- **Secrets.** Account emails (reset, verify, invite) carry their link with a live token as a *secret* value (`email::enqueue_secret`, column `emails.secret`), never in `data`. It is merged into the template context at delivery; when the email is delivered (sent or captured) or dead, each secret value is overwritten with `"[redacted]"`. After an SMTP delivery the token therefore exists only in the recipient's inbox (and as a SHA-256 in `account_tokens`). A captured email's body still holds the link, because the capture mailbox is how the link reaches anyone in dev, CI and e2e: `GET /api/v1/dev/emails` shows it, but only for `captured` rows and only while capture is the effective transport. The admin log never shows a body that carried a secret.

## Delivery log and PII

- `GET /api/v1/emails?status=` (admins): recipients masked (`j***@e***.com`), no data, no body.
- `GET /api/v1/emails/{id}` (admins): one email in full, except that an email that carried a secret (an account link) has no body (`body_redacted: true`).
- `GET /api/v1/dev/emails` (admins): the dev/e2e mailbox, see **Secrets** above. e2e reads links from `body_text` (`e2e/tests/helpers/mailbox.ts`).
- `email::deliveries` (the `email.deliveries` contract, [ai-agent.md §5.4](../ai-agent.md#54-diagnose)): filters `since`, `template`, `status` (`queued`, `sent`, `captured`, `failed`, `dead`) and `limit` (≤ 200, default 50); each delivery is `{id, at, module, template, status, attempts, sent_at, error, recipient_hash}`. No address, subject, data or body. `recipient_hash` is an HMAC-SHA256 of the lower-cased address under `data/secrets/recipients.key` (first 16 hex), so repeated sends to one address show as one hash without revealing it; a lost key only changes the hashes.
- Over MCP: the tool `email_deliveries` (same filters, `{deliveries: [...]}`), for admin tokens with the `diagnostics:read` scope ([mcp.md §2](mcp.md#2-tokens)). The builder agent's own tool is E12-13 (M2).
- Error messages are stored and logged with every email address masked (SMTP replies often echo the recipient).
- **Retention.** The nightly core job `core.email.purge` (03:45) deletes finished emails (`sent`, `captured`, `failed`, `dead`) older than the `email.retention_days` setting (default 30; `0` keeps them), 1,000 rows at a time, and writes one `email.purge` audit row. Queued email is never deleted. [I] The setting isn't on the Settings screen or in the settings API yet: it's a row in `settings`.

## Real-recipient guard (E09b-05)

These states always capture, whatever transport is configured or selected:

- change-request previews (core's preview router forces it on every preview state it opens);
- the builder's preview seeding and the sandbox's `test-host` runs;
- any host with `capture_only = true` / `CMS_EMAIL_CAPTURE_ONLY=1`.

`AppState::force_email_capture()` is one-way. The admin's Email screen says when it's in force.

## Accounts

| Flow | Endpoint | Token | Notes |
|---|---|---|---|
| Password reset | `POST /api/v1/auth/password-reset {email}` → link → `POST …/password-reset/confirm {token, password}` | 1 h | Always 202, same body, for unknown, deactivated or unverified addresses. Deactivated and unknown addresses get nothing; an unverified one gets a fresh confirmation link (below). Confirming deletes every session, revokes the user's MCP personal access tokens, kills other pending links and clears the login lockout for the address. |
| Invitation | `POST /api/v1/users` (admin) → link → the same confirm endpoint | 7 days | Inviting an admin needs step-up. |
| Registration | `GET /api/v1/auth/register` (time-trap token) → `POST /api/v1/auth/register` → link → `POST /api/v1/auth/verify-email {token}` | 24 h | Off by default (404). `PUT /api/v1/users/registration {enabled}` turns it on. Creates `subscriber` accounts that can't log in until verified. Honeypot (`website`) and a 3 s–24 h time trap drop bots silently. |

Tokens are 256 random bits; only their SHA-256 is stored (`account_tokens`). Each works once, and a newer link of the same kind replaces older ones.

**Unverified accounts: the mailbox owner wins.** Registering again with an address whose account is still unverified, or asking for a password reset for it, answers exactly as before (202) but also clears the stored password, kills the account's pending links and mails a fresh `core.verify-email` whose link is `/admin/reset-password?token=…&verify=1` (24 h). Following it, the mailbox owner chooses the password, and confirming verifies the address and activates the account. So someone who registers another person's address first (pre-hijacking) can't keep a password on that account once the owner registers or asks for a reset. Audited as `auth.verification_resent`. [I] If the owner instead clicks the *squatter's* original verification link without registering themselves, the account activates with the squatter's password; that needs the owner to act on a sign-up they didn't make, and the email says to ignore it.

**Rate limits** (in-process, 15-minute windows; `CMS_LOGIN_IP_LIMIT=0` turns off all per-IP limits behind a proxy that hides client addresses). Login, step-up and MCP bearer failures share the login limiter; reset requests, registrations and token submissions have their own account limiter, so a flood of cheap reset requests can't fill the login limiter's key map (50,000 keys) and switch lockout off. When the account limiter is full of live keys it evicts the longest-idle key that is still under its limit: a new key is never untracked (which would switch its limit off), keys at their limit survive a flood, and a new key is refused only when every tracked key is at its limit. Registration is also limited per address (3 per window, counting only requests that pass the honeypot and time trap), since re-registering an unverified address cancels its older links; over the limit the answer is the same 202 and nothing is sent.

| What | Per address | Per client IP |
|---|---|---|
| Login | 10 (lockout) | `CMS_LOGIN_IP_LIMIT` failures: 10 by default, 50 in `deploy/compose.yml` |
| Step-up | 10 failures per user | — |
| Reset request | 5 | 10 |
| Reset confirm, verify | — | 20 |
| Registration | — | 10 |

**Subscribers** may use `/api/v1/auth/*` and module `commands`/`queries` (which check their own permissions); every other API route answers 403.

**Users admin** (`/admin/users`, admins only): list, invite, change roles, deactivate and reactivate. Role changes, admin invites, deactivation and reactivation need a fresh step-up. The last active admin can't be demoted or deactivated (an invited admin who hasn't set a password doesn't count as another admin), and nobody can deactivate themselves. `PATCH /users/{id}` changes the display name and role in one transaction: a refused role change leaves the name alone. Deactivation deletes the user's sessions, revokes their MCP tokens and pending links; reactivation restores the status the account had (an unverified account stays unverified) and doesn't bring those back. All of it is audited (`user.invited`, `user.role_changed`, `user.deactivated`, `user.reactivated`).
