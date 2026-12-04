# E02 Auth and users

- **Goal.** Secure first-party auth: argon2id passwords, DB sessions, real CSRF, step-up re-auth, roles and permission sets, reset and registration. Also verifiers for WordPress password hashes so imported users keep their passwords.
- **Milestones.**
  - M0.5: password login, sessions, CSRF, step-up, minimal roles.
  - M1: reset, registration, permission sets, users admin.
  - M5: WP hash verifiers. They could land earlier; they don't block anything before M5 [I].
- **Dependencies.**
  - E01.
  - E03-01 (core tables) for `users`, `sessions`, `roles`, `grants`.
  - E09b for reset and verification emails (M1).
- **Effort.** 2–3 wk (PLAN §16). Task sum 11.5–13 d (≈ 2.3–2.6 wk).

---

### E02-01 Users, sessions tables and argon2id passwords [SK]
**Description:** Create the `users` and `sessions` tables. Hash passwords with argon2id (argon2 0.6). `cms user create --role admin` CLI for bootstrap.
**Acceptance criteria:**
- The stored hash is PHC-format argon2id.
- The CLI creates an admin.
- Duplicate email is rejected (case-insensitive).
**Test plan:** Unit tests for hash/verify. A CLI integration test.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** Argon2 params m=19 MiB, t=2, p=1 (OWASP baseline) [I].

### E02-02 Login, logout, DB sessions [SK]
**Description:** Login and logout endpoints. Session cookie: `HttpOnly`, `Secure`, `SameSite=Lax`, opaque ID, only a hash stored in the DB. Idle and absolute expiry. A session cache in moka.
**Acceptance criteria:**
- Valid login sets the cookie, and `/admin` API calls succeed.
- Logout invalidates the session server-side.
- The cookie value is not stored in the DB.
- An expired session gets a 401.
**Test plan:** Integration tests covering the cookie flags, expiry (clock injection), and a DB check that only a hash is stored.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** Idle 2 h, absolute 14 d [I].

### E02-03 CSRF tokens [SK]
**Description:** Synchroniser tokens bound to the session for all state-changing admin and API requests that use cookie auth. PAT/bearer requests are exempt.
**Acceptance criteria:**
- A POST without a token or with a wrong token gets a 403.
- A valid token passes.
- Bearer-auth requests don't need a token.
**Test plan:** Integration tests over a sample of mutating routes. A route-table test asserting every non-GET cookie route is CSRF-guarded [I].
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** —

### E02-04 Step-up re-auth [SK]
**Description:** Re-enter the password to get a short-lived elevated flag on the session. Used for approvals and the PLAN §10.7 "always human + step-up" actions. Exposes `require_step_up()` for handlers.
**Acceptance criteria:**
- Without step-up, approve-and-deploy returns 403 `step_up_required`.
- After step-up, it succeeds within the window and fails after it.
- Every step-up is audited.
**Test plan:** Integration tests with clock injection. An audit row assertion.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** The step-up window is 5 min [I].

**Status:** done 2026-10-14. `POST /auth/step-up`, `sessions.stepped_up_at`, `require_step_up()`; failures count against the login limiter; audited (`auth.step_up`).

### E02-05 Roles and permission sets in `site.toml` [SK]
**Description:** Roles in config (Git): the 5 WordPress-like roles (admin, editor, author, contributor, subscriber) mapped to permission strings (e.g. `events.manage`, `content.publish`, `users.read`, `releases.deploy`). Resource-scoped `grants` table. A `can(user, perm, resource)` API used by E03's predicates.
**Acceptance criteria:**
- An editor can publish content but not deploy or read users. This is needed by the M0.5 MCP check.
- A role change in `site.toml` takes effect on release.
**Test plan:** Table-driven permission tests (role × permission matrix).
**Priority:** P0 · **Effort:** 1.5–2 d
**Assumptions:** The M0.5 skeleton uses the defaults. Custom roles come in M1.

### E02-06 Login rate limits and lockout
**Description:** Per-IP and per-account limits on login, reset and step-up. Generic error messages.
**Acceptance criteria:**
- The 11th failed attempt in 15 min from one IP gets a 429 [I numbers].
- Responses don't reveal whether the account exists.
**Test plan:** Integration test loop. A timing check that the unknown-user path still runs a dummy hash.
**Priority:** P1 · **Effort:** 1 d
**Assumptions:** In-process limiter (moka). Multi-node via Valkey is post-MVP.

**Status:** done 2026-10-14. The per-IP login limit defaults to 10 (`CMS_LOGIN_IP_LIMIT`), so with the default the 11th failed login from one address in 15 min gets a 429; `deploy/compose.yml` sets `CMS_LOGIN_IP_LIMIT=50`, so a compose deployment answers 429 from the 51st. Per-address and per-IP limits on reset, token submissions and registration ([ops/email.md](../ops/email.md#accounts)). 2026-10-16 (security review): reset, registration and token submissions use their own limiter (when full, evicting the longest-idle key still under its limit; registration is also limited per address, silently), so they can't fill the login limiter and switch lockout off. Deactivated accounts answer like a wrong password. Tests: `crates/cms-core/tests/accounts.rs` (IP loop, timing check of the dummy-hash path). [I] The limiter is still the in-process map, not moka.

### E02-07 Password reset
**Description:** Single-use reset token (only its hash stored) with 1 h expiry [I], sent through E09b. Reset invalidates all sessions.
**Acceptance criteria:**
- The token works once.
- An expired token fails.
- Other sessions are revoked.
- The email lands in the test mailbox.
**Test plan:** e2e `auth/reset.spec` with a Mailpit-style capture [I].
**Priority:** P0 · **Effort:** 1 d · **Milestone:** M1
**Assumptions:** E09b is available.

**Status:** done 2026-10-14. `POST /auth/password-reset` (always 202), `POST /auth/password-reset/confirm`; hashed single-use tokens (`account_tokens`), 1 h expiry, a newer link voids older ones, all sessions revoked; admin screens `/admin/forgot-password`, `/admin/reset-password`. e2e `e2e/tests/auth/reset.spec.ts` with the capture transport. 2026-10-16 (security review): confirming a reset also revokes the user's MCP PATs, kills other pending links and clears the login lockout for the address; the link is a secret email value, redacted after delivery and never in `emails.data` or the admin log (e2e reads it from the captured body).

### E02-08 Optional registration with email verification
**Description:** Setting-gated public registration. Honeypot + time-trap. Verification email. Unverified accounts can't log in. Per-IP limits.
**Acceptance criteria:**
- With registration disabled, the endpoint returns 404.
- The honeypot field filled is rejected silently.
- Login before verification is refused.
**Test plan:** e2e `auth/register.spec`. Unit tests for the time-trap.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** Captcha is an optional module (later).

**Status:** done 2026-10-14. Setting `auth.registration` (admin toggle `PUT /users/registration`); `GET /auth/register` hands out an HMAC-signed time-trap token (3 s–24 h); honeypot `website`; new accounts are `subscriber` + `unverified` until `POST /auth/verify-email`. Roles widened expand-only (`0009_accounts_email.sql`: admin, editor, author, contributor, subscriber); subscribers get 403 on every API route but `/auth/*`, `/commands/*`, `/queries/*`. e2e `e2e/tests/auth/register.spec.ts`; time-trap unit test in `accounts.rs`. 2026-10-16 (security review): an unverified address that registers again, or asks for a reset, gets its password cleared and a fresh link that confirms the address and lets the mailbox owner choose the password (anti pre-hijacking, [ops/email.md](../ops/email.md#accounts)); the verification email no longer includes the display name. Tests in `crates/cms-core/tests/accounts.rs`.

### E02-09 Users admin and role assignment
**Description:** Admin screens to list, invite, edit and deactivate users and assign roles. Role changes require step-up (§10.7).
**Acceptance criteria:**
- Assigning admin without step-up fails.
- Deactivating a user revokes their sessions and PATs.
**Test plan:** e2e `admin/users.spec`.
**Priority:** P1 · **Effort:** 1–1.5 d · **Milestone:** M1
**Assumptions:** Uses generated CRUD from E07 where possible.

**Status:** done 2026-10-14. `GET/POST /users`, `PATCH /users/{id}`, `POST /users/{id}/deactivate|reactivate`, admin screen `/admin/users`. Role changes, admin invites and (de)activation need step-up; the last active admin can't be demoted or deactivated; deactivation revokes sessions, PATs and pending links; all audited. e2e `e2e/tests/admin/users.spec.ts`. 2026-10-16 (security review): reactivation restores the previous status (`users.status_before_deactivation`), invited admins without a password don't count toward "another active admin", and `PATCH /users/{id}` writes name and role in one transaction. Hand-written, not E07 generated CRUD.

### E02-10 WordPress hash verifiers (`$wp$2y$`, `$P$`, `$2y$`) with rehash
**Description:** Verify WP 6.8+ `$wp$2y$` (bcrypt over `base64(HMAC-SHA384(pw, 'wp-sha384'))`), phpass `$P$` (own ~60-line implementation), and plain `$2y$` (bcrypt 0.19). Rehash to argon2id on successful login.
**Acceptance criteria:**
- Real-hash fixtures produced by WordPress 7.1.3 (all three formats) verify.
- Wrong passwords fail.
- After login the stored hash is argon2id.
**Test plan:** Fixtures generated from a Docker WordPress run [I] and committed with plaintexts. A fuzz test for parser robustness.
**Priority:** P0 · **Effort:** 1.5 d · **Milestone:** M5
**Assumptions:** The fixtures carry no licence issue (they're generated data).
**Status:** done 2026-10-20.
- **Login wired up.** `cms-wp` had the verifiers (content slice); login didn't use them, so an imported WordPress user couldn't sign in. `auth::password::check` now accepts argon2id and every format WordPress 7.1 accepts: `$wp$2y$`, phpass `$P$`/`$H$`, bcrypt `$2y$`, and legacy MD5, which WordPress still takes.
- **Rehash.** A WordPress-format match makes login and step-up store argon2id at once (only if the hash is still the one checked), and audits `auth.password_rehashed`.
- **Tests with real hashes.** `crates/cms-core/tests/wp_passwords.rs` uses the M5 fixture's hashes, made by WordPress 7.1.3 in all four formats (`fixtures/wp-site/site.sql`, plaintexts in `users.json`). Each verifies, a wrong password fails and leaves the hash alone, login succeeds and leaves argon2id, a second login works, the rehash is audited once, and step-up rehashes too.
- **Found by the property test.** The work factor is read from the stored hash, and imported hashes are untrusted: a hash claiming bcrypt cost 31 or 2^30 phpass rounds would hold a login for hours (the new proptest never finished). Costs above bcrypt 14 / phpass 2^16 now never verify; WordPress writes 10 / 2^8. The property test (`tests/fuzz.rs`) now runs in 0.1 s.
