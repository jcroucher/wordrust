# oauth-as 1.0.0 evaluation (E13-07)

- **Date:** 2026-10-21.
- **Code:** [`crates/cms-core/src/oauth/`](../../crates/cms-core/src/oauth/): the `AuthorizationServer` trait, the `oauth-as` adapter (`embedded.rs`) and the Hydra stub (`hydra.rs`). Tests: [`crates/cms-core/tests/oauth.rs`](../../crates/cms-core/tests/oauth.rs).
- **Crate:** `oauth-as` 1.0.0 (2026-09-24, MIT OR Apache-2.0, single author), pinned `=1.0.0` with default features (none). Read from the published package; ADR-010 requirements from [ADR-010](../adr/0010-mcp.md) and [S5](spikes/s5-mcp.md).

Evidence tags: **[V]** checked by our tests, **[S]** read in the crate's source (file:line in the 1.0.0 package), **[I]** inference.

## Verdict

**Adopt `oauth-as` behind the trait, with wordrust writing the parts the crate leaves to the host.** The protocol core is sound and the adapter's tests pass the whole code flow and its refusals. This is a recommendation for the E13-08 review, not its result: the review still decides between this and the Hydra fallback.

Use from the crate: request validation, code issuance, the token endpoint (code and refresh grants), revocation, introspection, metadata and its storage contract.

Write ourselves: the `/authorize` and consent handlers (the crate's router resolves the user synchronously, so it can't read our sessions), consent narrowing, the audience check at `/mcp`, token hashing in a Postgres store, the CIMD fetcher, shared rate limits with 429 + `Retry-After`, and the expiry sweep.

## Against ADR-010

| Requirement | Status | Evidence |
|---|---|---|
| Authorization code + PKCE, S256 only | **Met** | `plain` and a missing challenge are refused with `invalid_request` via redirect [V]. The method enum has only S256 (`authorization.rs:52-58`) [S]; verifier comparison is constant time (`pkce.rs`) [S] |
| Exact redirect URI match | **Met** | A trailing-slash variant is shown to the user, never followed [V]. Loopback port variance (RFC 8252) isn't allowed, so native clients must register the exact port [S] |
| Single-use codes | **Met** | Replaying a redeemed code is `invalid_grant` [V]; replay revokes what the code minted (`server.rs:5009-5085`) [S]. A **wrong verifier doesn't spend the code** [V]; harmless with a 256-bit verifier [I] |
| RFC 9207 `iss` | **Met** | On the success, error and `access_denied` redirects [V]; metadata advertises `authorization_response_iss_parameter_supported` [V] |
| RFC 8707 resource binding | **Met with adapter work** | The crate binds the allowed resource into the token and refuses others at `/authorize` [V]. It has no resource-server check, so `validate` refuses a token whose `resource` lacks the asking resource [V]. A request without `resource` is bound to the site's `/mcp` by the adapter, never left unbound [V] |
| RFC 8414 metadata | **Met with adapter work** | Generated from config [V]. The crate lists the device and client-credentials grants and a device endpoint regardless of clients; the adapter removes them [V] |
| RFC 9728 protected-resource metadata | **Ours** | The crate has the document type only (`resource_metadata.rs`) [S]. We already serve it by hand (`mcp::router`); E13-09 points `authorization_servers` at the real issuer |
| CIMD first | **Partial** | Validation only, with SSRF-aware URL checks (special-use IPs in obfuscated forms, https, size caps, same-origin redirect URIs) (`cimd.rs:465-600`) [S]. **We fetch**: no redirects, pinned DNS, timeouts, caching, the allow/deny gate (E13-11). Targets draft -01 (`cimd.rs:8-29`) [S] |
| DCR fallback | **Available** | Off by default; on with a `RegistrationPolicy` (`registration.rs:382-391`) [S]. The trait's `register` refuses until E13-11 [V] |
| Consent with a scope subset | **Ours** | The crate approves a validated request as it stands, and every field of that request is public and mutable (`authorization.rs:252-313`) [S]. The adapter re-validates the original query on approval, changes only `scope`, and only to a non-empty subset; anything else is refused [V] |
| Refresh rotation, reuse revokes the family | **Met** | Rotation issues a new refresh token; presenting the spent one is `invalid_grant` and revokes the rotated access token too [V] (`server.rs:5650-5668`, barrier `store.rs:1012-1052`) [S] |
| RFC 7009 revocation | **Met** | Revoked tokens stop validating; unknown tokens succeed [V] |
| Rate limits, 429 + `Retry-After` | **Ours** | The crate's limiter is per process, answers a token-endpoint deny as `invalid_client` and an authorize deny as 503, and never sends `Retry-After` (`events.rs:562-622`, `server.rs:3147-3155`) [S]. E13-14 puts our own shared limiter in front |
| Token entropy | **Met** | 256 bits from the OS RNG, hex (`server.rs:1436-1464`) [S] |
| Tokens at rest | **Ours** | Codes, access and refresh tokens reach the store in plaintext as lookup keys, and the consumed-code record keeps the issued tokens (`token.rs:603`, `store.rs:905-958`, `authorization.rs:577-588`) [S]. The Postgres store must key on SHA-256 and never write plaintext (E13-09), like PATs |

## The storage contract

- `Storage` is async (`impl Future + Send`), not object safe, used as a generic: the adapter is `Embedded<S: Storage>`, and the trait object is `dyn AuthorizationServer` on top [V].
- **Atomicity the Postgres store must give** [S]: `take_*` as one remove-and-return (`DELETE … RETURNING`); `put_token`/`put_refresh_token` check the revocation barrier in the same statement; `revoke_token_family` removes and writes the barrier together, indexed on `family_id`; `rotate_refresh_token` all or nothing; serialization failures (`40001`) retried inside the store; no panics.
- The `test-util` feature ships a storage conformance harness; the Postgres store should pass it (E13-09).
- `sweep_expired` needs a timer: a job on our queue.
- Cargo feature unification can add trait methods (`store.rs:370-380`) [S]: keep the feature list in the workspace manifest only.

## The trait

`cms_core::oauth::AuthorizationServer` speaks the wire, so the endpoints stay thin and both adapters are tested the same way:

| Method | In | Out |
|---|---|---|
| `metadata` | — | RFC 8414 JSON |
| `authorize` | `/authorize` query | `Consent` (client, its claimed name, scopes, resource) or `AuthorizeError::{Direct, Redirect}` |
| `approve` | original query, user, granted scopes | redirect `Location` with `code`, `state`, `iss` |
| `deny` | original query | `Location` with `access_denied` |
| `token` | form | token JSON or `OAuthError` |
| `revoke` | form | `()` |
| `validate` | access token, resource | `Grant` (user, client, scopes, expiry) or none |
| `register` | DCR metadata | refuses by default |

Client secrets arrive as form fields; the token endpoint will turn HTTP Basic into them (E13-09).

## Hydra, the fallback

`oauth::hydra::Hydra` compiles behind the same trait and publishes Hydra's metadata (`/oauth2/auth`, `/oauth2/token`, `/oauth2/revoke`); every other call is a 503 `temporarily_unavailable` [V]. A real adapter maps `authorize`/`approve`/`deny` onto Hydra's login and consent challenges (admin API accept/reject), `validate` onto admin introspection plus our `aud` check, and `register` onto Hydra's DCR or admin client creation [I]. Cost: a Go sidecar and its database in the deployment, against the in-process crate.

## Since the evaluation

- **E13-09 (2026-10-22).** The Postgres store is written (`oauth/store.rs`) and passes the `test-util` conformance harness with one deviation: a consumed code's state reads back with `sha256:` references to the tokens it minted, because those tokens aren't stored in plaintext. Replay containment still works, since the store resolves references in `get_refresh_token` and `delete_token`, and the adapter keeps any non-64-hex value from reaching the store from the wire. `refresh_retry_window` stays zero: a retry record carries reissued tokens in plaintext, so the store refuses one.

## Open for E13-08

All four are settled in the [E13-08 review](../security/oauth-as-review.md#decisions-on-the-evaluations-open-items).


1. Check the README's claims (FAPI 2.0 plan passing, the independent harness, mutation testing) against the upstream repo: `CHANGELOG.md`, `SECURITY.md` and the conformance crate aren't in the published package.
2. Native clients and loopback redirect ports (RFC 8252 §7.3): decide whether to allow port variance in our own pre-check.
3. CIMD draft -01 vs -02 differences.
4. Whether a failed PKCE check should spend the code (OAuth 2.1 doesn't require it).
