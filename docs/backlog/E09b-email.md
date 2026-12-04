# E09b Email

- **Goal.** A reliable email subsystem: lettre transports, minijinja templates, delivery through the job queue, dead-letter handling, and a delivery log.
- **Milestone.** M1. M0.5 uses the E09-07 log transport.
- **Dependencies.** E08-01 (job queue), E06-01 (minijinja), E07-08 (secret settings).
- **Effort.** 1 wk (PLAN §16). Task sum 4.5–5.5 d (≈ 0.9–1.1 wk).

---

### E09b-01 Transports: SMTP and capture
**Description:** lettre 0.11 SMTP (STARTTLS/TLS, auth from encrypted secrets). A file/capture transport for dev and CI. Selected in settings. A test-send button.
**Acceptance criteria:**
- Test-send through SMTP to a Mailpit container [I] succeeds.
- An invalid credential yields a readable error in settings.
- Credentials never appear in logs.
**Test plan:** Integration test with a Mailpit service. A log redaction test.
**Priority:** P0 · **Effort:** 1–1.5 d
**Assumptions:** Provider HTTP APIs (SES, Postmark) are post-MVP modules [I].

**Status:** done 2026-10-14 ([ops/email.md](../ops/email.md)). lettre over rustls (STARTTLS, implicit TLS, or plain for a local relay), `[email]` config + `CMS_SMTP_*` env, transport chosen by the `email.transport` setting (switching to SMTP needs step-up), `POST /api/v1/email/test` with readable errors. Tests run against an in-process fake SMTP server rather than a Mailpit container (`crates/cms-core/tests/email.rs`), including a log-and-response redaction test for the password. [I] The password comes from `CMS_SMTP_PASSWORD`/`_FILE` until the encrypted secret store (E07-08) exists.

### E09b-02 Email templates
**Description:** minijinja HTML + text templates per message (reset, verify, RSVP confirmation, ...). Theme-overridable. Optional MJML via `mrml`.
**Acceptance criteria:**
- Each template renders HTML and plain text.
- A missing variable fails at release build (strict undefined).
- A theme override takes precedence.
**Test plan:** Snapshot tests.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

**Status:** done 2026-10-14. Built-ins `core.password-reset`, `core.verify-email`, `core.user-invite`, `core.test` (insta snapshots); theme `email/` overrides win per file; strict undefined; core also ships a default `events.rsvp-confirmation` for the reference events module (in core, not the default theme, so `cms init` site repos stay unchanged). `Theme::load` runs `email::templates::check_theme`, so an override with an undefined variable fails the release build. MJML (`mrml`) not done. 2026-10-16 (security review): overrides come from the active release's theme when one is live (`Extensions::theme_dir`), else the configured theme; `core.verify-email` no longer gets `display_name`.

### E09b-03 Queue-backed delivery with retries and dead-letter
**Description:** `email.send` enqueues a job. The worker sends with backoff and dead-letters after N attempts. Idempotency key per message.
**Acceptance criteria:**
- A transient SMTP failure retries and eventually delivers once.
- A permanent failure dead-letters.
- Duplicates are suppressed.
**Test plan:** Integration test with a fault-injecting SMTP fixture [I].
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

**Status:** done 2026-10-14. Transient failures retry with the queue's backoff (8 attempts), permanent ones dead-letter at once; `emails.status = 'dead'`; Message-ID = email id; `email::enqueue_with_key` suppresses duplicates. Fault-injection tests in `crates/cms-core/tests/email.rs`.

### E09b-04 Delivery log
**Description:** Record status per message (queued, sent, failed, dead) with recipient hashed or masked per PII flags. Exposed to the admin and to the agent's `email.deliveries` (status only).
**Acceptance criteria:**
- The agent tool returns status with no body or full address.
- The admin shows full detail to admins only.
**Test plan:** API tests per role.
**Priority:** P1 · **Effort:** 1 d
**Assumptions:** 30-day retention [I].

**Status:** done 2026-10-16 ([ops/email.md](../ops/email.md#delivery-log-and-pii)). Since 2026-10-14: `GET /api/v1/emails` (masked recipients) and `/emails/{id}` (full, but no body for emails that carried a secret account link) for admins only, and the admin **Email** screen. [V] Finished: `email::deliveries` follows the `email.deliveries` contract ([ai-agent.md §5.4](../ai-agent.md#54-diagnose)): `since`/`template`/`status`/`limit`, returning `{at, template, status, attempts, error, recipient_hash}` with the recipient an HMAC (`data/secrets/recipients.key`) and every address in errors masked; MCP tool `email_deliveries` behind a new `diagnostics:read` scope, admin tokens only (`crates/cms-core/tests/mcp.rs`: no address, subject, data or body in the output; editors and scope-less tokens neither see nor call it); 30-day retention as the nightly core job `core.email.purge` (`email.retention_days`, `0` keeps everything; never deletes queued email; audited). API tests per role: `crates/cms-core/tests/email.rs`. [I] The builder agent's own `email_deliveries` tool is E12-13 (M2, with the other diagnose tools); it will call `email::deliveries`.

### E09b-05 "Real recipients" guard for preview and agent
**Description:** In preview DBs and sandbox runs, the transport is forced to capture. Sending to real recipients needs approval (§10.7).
**Acceptance criteria:** A change-request preview never delivers externally, even with SMTP configured.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 0.5–1 d
**Assumptions:** —

**Status:** done 2026-10-14. `AppState::force_email_capture()`, called by core's preview router on every preview state, the builder's preview seeding and `test-host`; plus `CMS_EMAIL_CAPTURE_ONLY`. Test: `crates/cms-core/tests/preview.rs` `a_preview_never_delivers_email_even_with_smtp_configured`.
