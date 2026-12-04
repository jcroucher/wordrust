# E13-08: security review of the OAuth authorization server

- **Date:** 2026-10-23.
- **Scope:** the authorization server that protects `/mcp`:
  - `oauth-as` 1.0.0, in the paths wordrust uses (authorization code + PKCE, refresh, revocation, metadata);
  - the adapter and endpoints in [`crates/cms-core/src/oauth/`](../../crates/cms-core/src/oauth/);
  - the Postgres store and migration `0053_oauth.sql`;
  - `/mcp` as resource server ([`mcp/mod.rs`](../../crates/cms-core/src/mcp/mod.rs));
  - the admin consent screen (E13-10).
- **Inputs:** the [evaluation](../research/oauth-as-evaluation.md); a provenance check of the crate against its upstream repository; and an independent code review with probe tests against the running stack. The independent pass was given the code and the checklist below, not our conclusions.
- **Reviewers:** internal only. The card's "external reviewer time" hasn't been spent. Whether an outside reviewer is needed before M4 sign-off is the owner's call [I].

## Verdict

**Go: keep `oauth-as`.** No High findings. The three Mediums are fixed with tests, and so are two of the four Lows. The other two Lows are documented behaviour of the crate.

The protocol core holds up:
- PKCE S256 only;
- exact redirect matching;
- single-use codes, with replay revoking what they minted;
- strict refresh rotation with family revocation;
- `iss` on every response;
- RFC 8707 binding;
- the audience check at `/mcp`.

The remaining risk is provenance, not code. Conditions on the Go:

1. Pin `=1.0.0` with default features only (plus `cimd` since E13-11, validation only). Don't enable `jwt-rsa`, which carries RUSTSEC-2023-0071 upstream, or `dpop`, which has a known unreleased fix (see Provenance).
2. Re-run this checklist and the crate's storage conformance harness (`tests/oauth_store.rs`) on any version bump.
3. Keep the Hydra adapter compiling behind `AuthorizationServer` as the exit ([ADR-010](../adr/0010-mcp.md)). If upstream goes quiet for good, or an advisory lands unfixed, switch.

## Checklist

| Item | Result |
|---|---|
| PKCE | S256 only; `plain` and a missing challenge are refused [V]. Verifier compare is constant time [S]. A wrong verifier puts the code back unspent. That's acceptable at ≥ 43-character verifier entropy and a 60 s code [V, I] |
| Code single use and replay | Replaying a code revokes its access token and refresh family [V]. Concurrent redemption is closed by compare-and-swap [S] |
| Redirect URIs | Exact string match. An unknown client or URI gets an escaped error page, never a redirect [V]. No loopback port relaxation (stricter than RFC 8252 §7.3; native clients register each URI) |
| Token entropy and storage | 32 bytes from `getrandom`, hex. Stored under SHA-256 with the record's own copy blanked; consumed codes keep `sha256:` references only [V]. Hash-shaped input is refused [V]. Export bundles leave grants out [V] |
| Refresh rotation | Every store write is `SERIALIZABLE` with retry. A 12-way concurrent refresh produced exactly one winner [V]. Reuse revokes the family [V]. Chains end after 90 days ([M1](#findings)) |
| Issuer (RFC 9207) | `iss` on success, error and deny redirects [V] |
| Resource binding (RFC 8707) | A request without `resource` is bound to `{origin}/mcp`. A foreign resource gets `invalid_target`. `/mcp` requires an exact audience [V] |
| Consent | Session + CSRF header, staff only, user from the session. Grants are a non-empty subset of the request [V]. The screen can't be framed ([M3](#findings)) |
| Client auth and revocation | HTTP Basic is form-decoded; credentials sent both ways, or mismatched, are refused [V]. Revocation authenticates the client first ([L1](#findings)). `no-store` on every response [V] |
| Ending access | Deactivation and password reset end every grant ([M2](#findings)). Client deletion cascades and records a barrier [V]. `/mcp` also checks the user is active and uses their current role [V] |
| Sweep | Expired codes, tokens and barriers go every 10 minutes [V] |

## Findings

| ID | Severity | Finding | Status |
|---|---|---|---|
| M1 | Medium | Refresh chains never expired (`refresh_token_ttl` unset), and nothing could revoke a user's grants. A leaked refresh token worked indefinitely | **Fixed.** `REFRESH_CHAIN` = 90 days, absolute (rotation doesn't extend it). `PgStore::revoke_subject` deletes a user's codes and tokens and records a consent barrier per client in one `SERIALIZABLE` transaction, so an issuance in flight can't survive it. Test: `oauth_http.rs` `grants_end_with_the_user_and_refresh_chains_have_an_end` |
| M2 | Medium | A deactivated user could still refresh (200 with new tokens). `/mcp` refused them, but the grant survived reactivation | **Fixed** by M1's `revoke_subject`, called from `users::deactivate` (again on a repeat call, in case the first stopped early) and `accounts::confirm_reset`. Same test |
| M3 | Medium | No `X-Frame-Options` or `frame-ancestors` on `/admin`. A site could frame the consent screen and borrow a staff user's click (CSRF tokens don't help) | **Fixed.** `/admin` sends `X-Frame-Options: DENY` and `Content-Security-Policy: frame-ancestors 'none'`. Test: `the_admin_refuses_to_be_framed` |
| L1 | Low | `/oauth/revoke` answered 200 for a non-token value before authenticating the client (RFC 7009 §2.1) | **Fixed.** The value goes on as a never-issued token, so the crate authenticates the client first. Test: `revocation_authenticates_first_and_client_secrets_stay_hashed` |
| L2 | Low | A `ClientAuth::ConfidentialSecret` client would be stored with its secret in the jsonb record | **Fixed.** `put_client` and `compare_and_swap_client` refuse one; only `ConfidentialSecretHash` is stored. Same test |
| L3 | Low | Parallel refreshes of one token leave the client with no grant: one wins, one trips reuse detection, and the family is revoked | **Accepted.** This is RFC 9700 strict rotation, and the crate's retry window stays off because its records carry plaintext. Documented for client authors in [ops/mcp.md §7](../ops/mcp.md#7-oauth-m4) |
| L4 | Low | Consumed codes are swept at code expiry (60 s), so a later replay is just `invalid_grant` and doesn't revoke | **Accepted.** The crate's design; a replay after 60 s can't redeem anything |

Notes for later cards:
- **E13-11 (done 2026-10-23):** once CIMD lets anyone register, an error redirect to a registered URI needs no click, so that URI works as an open redirector (RFC 9700 §4.11.2). **Accepted.**
  - A CIMD client's redirect URIs must be on its document's own origin, so the redirect lands only where its owner could link anyway.
  - DCR is limited per address and overall.
  - Either kind can be refused with `[oauth] deny`, or held to `allow`.
  - E13-11 also enables the crate's `cimd` feature. It's validation only: it adds no dependencies and makes no network calls. The fetch is ours (`egress::get`). So the Go conditions now read "default features plus `cimd`".
- **E13-14 (done 2026-10-23):** a user-facing "connected apps" list with revoke ([ops/mcp.md §7.3](../ops/mcp.md#73-connected-apps)), our own 429 + `Retry-After` limits in front of the crate (per token, per client, and `/oauth/token` per address), and pruning of unused DCR clients.

## Provenance

Checked against https://github.com/MattJackson/oauth-as on 2026-10-23:

- **Source matches.** Tag `v1.0.0` (f38d3d7) matches the crates.io package byte for byte (`crates/oauth-as/src`). No library source has changed on `main` since [V].
- **Safety basics.** No `build.rs`; `#![forbid(unsafe_code)]`. Small dependency set: no process spawning, HTTP client or raw sockets in the library [V].
- **Conformance.** The OpenID Foundation lists "Matthew Jackson / oauth-as 1.0.0" as certified for FAPI 2.0 Security Profile + Message Signing. The public plan shows 43 passed, 4 review, 2 warning, 1 skipped, 0 failed. This is self-certification, which the Foundation doesn't verify [V].
- **Harness.** A conformance crate exists and runs in CI [V]. "Written by an author who couldn't see the source" can't be checked: one author made every commit to it [V].
- **Mutation testing.** Not in CI since 0.9.1, and no results are published [V].
- **Known issues.** The 1.0.0 README overstated its conformance results and was corrected the same day (b723532). That commit also admits a DPoP `htu` default-port bug, fix "scheduled for 1.0.1", which hasn't shipped. wordrust doesn't enable `dpop` [V]. Upstream's own `cargo deny` job has failed since 2026-10-19 on rustls advisories, from a non-library dependency [V, I].
- **Advisories.** None in GitHub or RustSec [V].
- **People and adoption.**
  - Repo created 2026-08-08; 231 commits, 224 by one maintainer; last push 2026-10-03 [V].
  - One reverse dependency [V].
  - Its 31,846 downloads of 1.0.0 are mostly mirrors and bots [I].

  So nobody but its author has looked at it closely. That's the reason for the Go conditions above.

## Decisions on the evaluation's open items

1. **README claims:** checked above.
2. **Loopback redirect ports:** no variance. URIs match exactly, so a native client registers the URIs it uses.
3. **CIMD -01 vs -02:** moved to E13-11, where the fetcher is written.
4. **Spending a code on a failed PKCE check:** not done. The crate restores the code, which is acceptable at PKCE's entropy with a 60 s code.
