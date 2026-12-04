# E13 MCP

- **Goal.** An MCP server on rmcp exposing registry commands and queries as tools and resources, with annotations.
  - Stage 1: PATs (Claude Code, Cursor, VS Code).
  - Stage 2: an OAuth 2.1 authorization server behind a trait, with security review and MRTR confirmations (ADR-010).
- **Milestones.**
  - M0.5: server, tools from registry, PATs.
  - M4: OAuth AS, CIMD/DCR, scopes, MRTR, rate limits, audit.
- **Dependencies.** E00-13 (S5), E08-02/03/04 (registry), E02-05 (permissions).
- **Effort.** 1–2 wk + 4–6 wk (PLAN §16). Task sums ≈ 6–7 d (stage 1) and ≈ 15–17 d plus external review time (stage 2).
- **Note.** "MRTR" is used in PLAN without being defined. These cards treat it as a confirmation round-trip a destructive tool must complete before it executes [I]. Confirm the term and its spec reference in S5.

---

### E13-01 rmcp server mounted on axum [SK]
**Description:** Mount `StreamableHttpService` at `/mcp`. Support the 2026-07-28 stateless mode and the 2025-11-25 compatibility path. Resource-server auth middleware validates the bearer on every request.
**Acceptance criteria:**
- `initialize`, `tools/list` and `tools/call` work with the rmcp client.
- A missing or invalid bearer gets 401 with `WWW-Authenticate` + resource metadata URL (`error="invalid_token"` when invalid, `scope=` when missing).
- rmcp `allowed_hosts` is set from the site domain; rmcp defaults to loopback only ([S5](../research/spikes/s5-mcp.md)).
- Scope checks: 403 `insufficient_scope` in middleware from the `Mcp-Name` header for 2026-07-28 clients, plus a handler-level check for 2025-11-25 clients.
- Scope-filtered lists stay `CacheScope::Private`.
**Test plan:** Integration tests with the rmcp client crate.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-14 (M0.5 group H): `crates/cms-core/src/mcp/mod.rs`, mounted by `server::app`. Both protocol revisions are tested with the rmcp client. `allowed_hosts` is the `CMS_BASE_URL` host plus loopback. A 403 from the middleware via `Mcp-Name` and a handler check for 2025-11-25 clients are both in place. Lists are sent with `cacheScope: private` and `ttlMs: 0`, set explicitly: rmcp leaves both unset by default, contrary to the S5 note. Docs: [ops/mcp.md](../ops/mcp.md).

### E13-02 Tools and resources generated from the registry [SK]
**Description:** Every command becomes a tool and every query becomes a tool and/or resource, with JSON schemas from the registry. Annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`). Content CRUD (create/publish) is exposed via first-party commands.
**Acceptance criteria:**
- `tools/list` matches the registry 1:1 (excluding deploy/approval, which never exist as tools).
- The annotations are correct for fixtures.
**Test plan:** A snapshot test of `tools/list` vs the registry.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-14 for the M0.5 scope (`mcp/tools.rs`). The tools cover content CRUD and publish for each type, plus every non-reserved command and query, with annotations. A 1:1 test against the registry is in place (an explicit list comparison, not an `insta` snapshot). Contract input schemas are open objects until manifests carry schemas [I]. Reserved contract names (deploy, approve, release, user, token, …) never become tools.

### E13-03 PATs: create, scope, revoke [SK]
**Description:** Admin UI + API for scoped PATs (`mcp_tokens`: hashed, stored as SHA-256 digests, prefix `wrpat_` plus 256 random bits so secret scanners catch leaks (S5) ([S0](../research/spikes/s0-emdash.md)), expiry, role/scopes). Revoke. Last-used tracking.
**Acceptance criteria:**
- An editor PAT can create and publish a post, cannot call any deploy/approval path, and cannot read users (M0.5 DoD).
- A revoked PAT gets a 401 immediately.
**Test plan:** e2e `mcp/pat-editor.spec` using the rmcp client. Manual check with Claude Code.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-14 (`mcp/tokens.rs`, migration `0008_mcp.sql`, `/api/v1/tokens`, `cms token create|list|revoke`, admin **Access tokens**). The token has a role ceiling and scopes; it expires and can be revoked. Creating one needs a step-up. A PAT is never accepted by REST. The automated part of the test plan is `crates/cms-core/tests/mcp.rs` rather than a Playwright `mcp/pat-editor.spec`. The manual Claude Code check is pending the owner ([ops/mcp.md §6](../ops/mcp.md#per-release-checklist-manual-also-s5--dod-057)).

### E13-04 MCP audit log [SK]
**Description:** Every MCP call is audited with token id, tool, arguments hash [I] and outcome.
**Acceptance criteria:** N calls produce N audit rows.
**Test plan:** Integration test.
**Priority:** P0 · **Effort:** 0.5 d
**Assumptions:** —
**Status:** done 2026-10-14. Every `tools/call` writes one `mcp.call` audit row. That includes scope refusals from the middleware, unknown tools and errors. Each row records the tool, token id, user, outcome, duration and an argument hash. Admins see the rows at `GET /api/v1/mcp/calls` and in the admin.

### E13-05 Change-request creation over MCP (no approval)
**Description:** A `cr.create` tool lets MCP clients start a change request. Approval is never available over MCP (C11).
**Acceptance criteria:**
- A change request created via MCP appears in the admin as awaiting plan approval.
- No MCP path mints an approval token.
**Test plan:** Integration test + a negative test across all tools.
**Priority:** P1 · **Effort:** 1 d · **Milestone:** M2
**Assumptions:** —
**Status:** done 2026-10-19 ([ops/mcp.md §2](../ops/mcp.md#2-tokens)). [V] Scope `changes:create` and tool `cr_create {request}` (admin tokens only; others neither see nor can call it) create a change request in `intake` with source `mcp`, a placeholder title, and the builder's agent queued. The builder passes the text through the quarantined reader (E12-10) and gives the agent only the reader's structured reading; the change request's title becomes the reader's summary (titles reach later changes' context). The plan then waits for approval in the admin like any other. Tests: `crates/cms-core/tests/mcp.rs` `cr_create_starts_a_change_and_nothing_over_mcp_approves_one` (visibility by role and scope; the request queued for the agent; across every tool an all-scopes admin token sees, none approves, deploys, releases, merges or touches tokens; no approval is minted), `crates/builder/tests/agent_tools.rs` `an_mcp_request_reaches_the_agent_only_through_the_reader` (an injected request reaches the agent only as the reader's envelope; the change ends `planned`). The admin's token form offers the scope.

### E13-06 Client compatibility docs and checks
**Description:** Documented setup for Claude Code, Cursor and VS Code with PATs. A scripted compatibility smoke where possible.
**Acceptance criteria:** Each client connects using the documented steps (manual checklist).
**Test plan:** A manual check recorded per release.
**Priority:** P1 · **Effort:** 0.5–1 d
**Assumptions:** —
**Status:** docs and smoke done 2026-10-23 ([ops/mcp.md §6](../ops/mcp.md#6-connect-a-client-e13-06)); the manual checklist runs are pending the owner [I]. Setup for Claude Code, Cursor and VS Code (syntax from vendor docs, [S]). Scripted smoke `tests/mcp_smoke.rs`: ignored against a live site (`WR_MCP_URL`, `WR_MCP_TOKEN`), and run in CI against an in-process site [V]. Open: whether VS Code supports elicitation, and so confirmations [I]. The M4 DoD e2e specs `e2e/tests/mcp/compat-2025-11-25.spec.ts`, `mrtr-confirm.spec.ts` and `audit.spec.ts` (DoD 4.2–4.4) pass against the e2e server [V], using a raw-wire client (`e2e/tests/helpers/mcp.ts`).

---

## Stage 2 (M4)

### E13-07 `AuthorizationServer` trait and `oauth-as` evaluation
**Description:** Define the trait boundary (authorize, token, introspect/validate, metadata, client registration). Prototype `oauth-as` 1.0 behind it. Write the evaluation.
**Acceptance criteria:**
- The trait compiles with an `oauth-as` adapter and a stub Hydra adapter.
- The evaluation doc lists gaps vs ADR-010 requirements.
**Test plan:** Adapter unit tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-21. [V] `cms_core::oauth::AuthorizationServer` (object safe; speaks the wire: query and form pairs in, redirect locations and JSON out) with `embedded::Embedded<S: oauth_as::Storage>` on `oauth-as =1.0.0` and a `hydra::Hydra` stub that publishes Hydra's metadata and refuses the rest. The adapter re-validates the original request on approval and only narrows `scope`; refuses tokens whose `resource` lacks the asking resource; binds a request without `resource` to the site's `/mcp`; trims the crate's metadata to the grants the site serves. Tests (`crates/cms-core/tests/oauth.rs`, both adapters as `dyn`): the whole code flow, consent narrowing, audience, refresh rotation and reuse revoking the family, revocation, plain/missing PKCE, inexact redirect, unknown client, foreign resource, single-use code, metadata. Evaluation: [research/oauth-as-evaluation.md](../research/oauth-as-evaluation.md) (recommends adopting the crate; lists what the host must write: authorize/consent handlers, token hashing in the Postgres store, CIMD fetching, shared rate limits). The store is still the crate's in-memory one.

### E13-08 Security review of the AS
**Description:** Structured review of the chosen implementation: PKCE enforcement, redirect URI matching, token entropy and storage, refresh rotation, issuer (RFC 9207), resource indicators (RFC 8707). Decide between `oauth-as` and the Hydra fallback.
**Acceptance criteria:**
- A written review with findings and a go/no-go.
- All high findings fixed or Hydra chosen.
**Test plan:** The review checklist, plus OAuth conformance tests [I: e.g. an OpenID conformance-style suite where applicable].
**Priority:** P0 · **Effort:** 2 d (plus external reviewer time [I])
**Assumptions:** —
**Status:** done 2026-10-23 ([review](../security/oauth-as-review.md)). [V] **Go on `oauth-as`**, on these conditions: pinned `=1.0.0` with default features only, the checklist and conformance harness re-run on any bump, and Hydra kept as the exit. No High findings. Three Mediums fixed with tests:
- refresh chains now end after 90 days, absolute, and a user's grants end on deactivation or password reset (`PgStore::revoke_subject` records consent barriers);
- a deactivated user can no longer refresh;
- `/admin` can't be framed.

Lows: revocation authenticates the client first, and a plaintext client secret is refused (both fixed). Concurrent-refresh loss and the 60 s replay window are accepted and documented. Export bundles now leave OAuth grants out. Provenance: the published 1.0.0 matches its tag, and the project holds an OpenID FAPI 2.0 self-certification; but there is one maintainer and almost no other users. [I] The card's external reviewer time hasn't been spent; the review was internal, with an independent pass.

### E13-09 Authorization endpoints with PKCE and RFC 9728 metadata
**Description:** Authorization code + PKCE (S256 only). Protected-resource metadata (RFC 9728) and AS metadata. Issuer parameter (RFC 9207). Resource parameter binding (RFC 8707).
**Acceptance criteria:**
- A plain PKCE challenge is rejected.
- A token for another resource is rejected by `/mcp`.
- The metadata documents validate.
- The `authorization_servers` entry points at the real AS, replacing the stage-1 same-origin placeholder ([S5](../research/spikes/s5-mcp.md)).
**Test plan:** Integration tests.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** —
**Status:** done 2026-10-22 ([ops/mcp.md §7](../ops/mcp.md#7-oauth-m4)). [V] Postgres store `oauth::store::PgStore` (migration `0053_oauth.sql`): codes and tokens keyed by SHA-256 and never written in plaintext, `SERIALIZABLE` writes retried on conflict, instants in nanoseconds; it passes the crate's storage conformance harness on a multi-threaded runtime with one expected deviation (a consumed code reads back with `sha256:` references to what it minted). Device grants stay in an in-process delegate because the device flow isn't served. Endpoints `oauth::http`: RFC 8414 metadata, `/oauth/authorize` (error page for untrusted clients or redirects, else on to `/admin/oauth/consent`), `/oauth/token` and `/oauth/revoke` (HTTP Basic or form credentials, `no-store`), and the session consent API `/api/v1/oauth/consent|deny` that E13-10's page will call. `/mcp` accepts OAuth access tokens bound to its own resource, as the consenting user's current role with the granted scopes; the RFC 9728 document names the real issuer. The adapter passes only 64-hex secrets to the store. Sweep job `core.oauth.sweep` (10 min). Tests: `crates/cms-core/tests/oauth_store.rs` (harness; no plaintext at rest), `crates/cms-core/tests/oauth_http.rs` (whole flow into `/mcp` with a `content:read` grant seeing reads only, refresh, revocation, consent audit; plain and missing PKCE; an unregistered redirect never followed; staff-only consent; no scope beyond the request; `access_denied` with `iss`; hash-shaped and garbage tokens refused; a token for `https://other.example/mcp` refused by `/mcp`; a deactivated user's token refused; both metadata documents). Clients are still inserted by hand until E13-11.

### E13-10 Consent screen and admin login integration
**Description:** OAuth consent in the admin session showing the client and requested scopes, with the user choosing a subset.
**Acceptance criteria:**
- Denial returns `access_denied`.
- The granted subset is reflected in the token.
**Test plan:** Playwright.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-23 ([ops/mcp.md §7](../ops/mcp.md#7-oauth-m4)). [V] The admin route `/oauth/consent` (`OAuthConsentView.vue`) passes the `/oauth/authorize` query back unchanged. It shows the client's ID, its claimed name, where it redirects, and the requested scopes, ticked. **Allow** grants the ticked subset (none ticked: disabled); **Deny** returns `access_denied`. A logged-out user goes through the admin login and comes back. Operators register clients with `cms oauth client-add` until E13-11. Tests: `e2e/tests/auth/oauth-consent.spec.ts` (Playwright against `cms serve`: login → consent → unticked `content:write` → the token's `scope` is `content:read`; denial gives `access_denied` with `iss` and `state`; axe clean), `admin/tests/oauth-consent.test.ts` (raw query kept, subset posted with CSRF, redirect followed, refused and non-staff states, axe).

### E13-11 Client registration: CIMD first, DCR fallback
**Description:** Client ID Metadata Documents. DCR is deprecated in 2026-07-28 and kept only for backward compatibility ([S5](../research/spikes/s5-mcp.md)). Client allow/deny policy.
**Acceptance criteria:**
- A CIMD client registers without DCR.
- A DCR client works when CIMD is unavailable.
- Blocked clients are refused.
**Test plan:** Integration tests with fixture clients.
**Priority:** P0 · **Effort:** 2 d
**Assumptions:** Precedence confirmed in S5.
**Status:** done 2026-10-23 ([ops/mcp.md §7.1–7.2](../ops/mcp.md#71-how-clients-register)). [V]
- **CIMD** (`oauth::cimd`): an `https` `client_id` is fetched with `egress::get` (https, public addresses pinned, no redirects, 5 s, 5 KB, `200` only), validated by the crate's `cimd` module (byte-equal `client_id`, no secrets or keys, same-origin redirects), cached 5 minutes, and stored as a public client. A failed fetch refuses the request on the error page. Advertised as `client_id_metadata_document_supported`.
- **DCR:** `POST /oauth/register` gives public clients only, no RFC 7592. It's limited to 10 per address and 200 overall per 15 minutes (429, `Retry-After`) and audited as `oauth.client_registered`.
- **Policy** (`oauth::policy`, `[oauth]` / `CMS_OAUTH_*`): `cimd` and `dcr` switches. `deny` covers everyone; `allow`, when set, covers only self-registered clients. Entries are client IDs, hosts or `*.domain`. A denied client is refused at registration, authorize (before any fetch), token and `/mcp`.
- **CLI:** `cms oauth client-delete`. `client-add` refuses `https` IDs.
- **Tests:** `crates/cms-core/tests/oauth_clients.rs`, with fixture clients:
  - a CIMD client registers and signs in without DCR, is fetched once, refreshes, and reaches `/mcp`; unfetchable or cross-origin documents get the error page;
  - with CIMD off, a DCR native client completes the flow, and bad metadata gets RFC 7591 codes;
  - the throttle;
  - a blocked CIMD client (nothing fetched), a blocked DCR redirect host, and a denied existing client refused at authorize, token and `/mcp`;
  - an allow list that leaves operator clients alone;
  - the env settings.

  Unit tests: `oauth::cimd` (document refusals, no caching of failures, private addresses never fetched) and `oauth::policy`.

Follow-ups from the commit's security review (2026-10-23):
- the allow list needs every redirect URI to match, and hostless ones must be listed whole;
- new document fetches are budgeted (20 per host and 300 overall per 15 minutes, then 429);
- idle document clients are swept after a day.

Tests: `oauth::policy` and `oauth::cimd` unit tests, and `idle_document_clients_are_swept`.

Deviation from S5: DCR registrations don't have to send `application_type` (SEP-837). The crate ignores the member, and native apps work without it.

### E13-12 Scopes ↔ permissions mapping
**Description:** OAuth scopes map onto role permission sets (e.g. `content:write`, `content:publish`, `objects:read`). The effective permissions are the intersection of the user's role and the scopes.
**Acceptance criteria:** An editor-scoped token held by an admin can't call admin-only tools.
**Test plan:** A matrix test.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-23 ([ops/mcp.md §2](../ops/mcp.md#2-tokens)). [V] A token's scopes are cut to those its role can use (`tokens::effective`), for PATs and OAuth tokens alike. New admin-only scope `modules:admin` for contracts whose permission is `admin`, so an admin's editor-scoped token reaches no admin-only tool. Consent offers and accepts only the user's usable scopes. Tests: `mcp.rs` `scopes_and_roles_intersect_across_the_matrix`, `oauth_http.rs` `consent_offers_only_what_the_role_can_use_and_grants_intersect`.

### E13-13 MRTR confirmations for destructive tools
**Description:** Tools annotated destructive require a confirmation round-trip before executing (see the MRTR note above).
**Acceptance criteria:** A destructive tool call without confirmation doesn't execute. With confirmation it does, and both are audited (M4 DoD).
**Test plan:** Integration test with the rmcp client.
**Priority:** P0 · **Effort:** 1.5 d
**Assumptions:** The confirmation is an `InputRequiredResult` round trip (MRTR, per S5).
**Status:** done 2026-10-23 ([ops/mcp.md §3](../ops/mcp.md#confirmations-e13-13)). [V] Calls that change the public site (the ones needing `content:publish`) and `destructive` module commands are confirmed. 2026-07-28 clients get `input_required` with a single-use `requestState` bound to the caller, tool and arguments (`mcp_confirmations`, migration 0054). 2025-11-25 clients get `elicitation/create` on the session. A client that can't elicit gets `confirmation_required` and nothing runs. Each outcome is audited with `confirmed`. Draft edits are not confirmed: the destructive annotation on `_update` covers live content, and drafts keep revisions [I: a judgement call on "annotated destructive"]. Tests: `mcp.rs` `destructive_calls_run_only_once_the_user_confirms`, `a_confirmation_is_single_use_and_bound_to_its_call`.

### E13-14 Rate limits and token lifecycle
**Description:** Per-token and per-client rate limits. Refresh token rotation with reuse detection. Revocation endpoint.
**Acceptance criteria:**
- A reused refresh token revokes the token family.
- Exceeding the limit returns 429 with `Retry-After`.
**Test plan:** Integration tests.
**Priority:** P1 · **Effort:** 1.5 d
**Assumptions:** —
**Status:** done 2026-10-23 ([ops/mcp.md §4](../ops/mcp.md#4-errors-and-limits), [§7.3](../ops/mcp.md#73-connected-apps)). [V] `/mcp` limits each PAT or OAuth grant (`CMS_MCP_TOKEN_RATE`, 300/min) and each OAuth client (`CMS_MCP_CLIENT_RATE`, 1200/min). `/oauth/token` limits each address (`CMS_OAUTH_TOKEN_RATE`, 60/min, in its own limiter). Over a limit is 429 with `Retry-After`. Refresh reuse revokes the family, tested over HTTP on the Postgres store. Users list and disconnect their connected apps. Unused DCR clients are pruned after 7 days. In-memory, per process [I]. Tests: `oauth_http.rs` `a_reused_refresh_token_revokes_its_family`, `requests_over_the_limits_get_429_with_retry_after`, `connected_apps_are_listed_and_can_be_disconnected`; `mcp.rs` `a_pat_over_its_rate_gets_429`; `oauth_clients.rs` `idle_self_registered_clients_are_swept`.

### E13-15 claude.ai and 2025-11-25 client verification
**Description:** Connect claude.ai via OAuth with an editor scope. Verify a 2025-11-25 client on the compatibility path (sticky sessions noted).
**Acceptance criteria:** Both connect and list/call tools (M4 DoD).
**Test plan:** A manual check with screenshots, plus an automated 2025-11-25 rmcp client test.
**Priority:** P0 · **Effort:** 1 d
**Assumptions:** A public HTTPS test domain is available [I].

**Status:** automated parts done 2026-10-23; the claude.ai session is pending the owner [I] (needs a public HTTPS domain). [V] What claude.ai's connector docs require of a server is tested on a claude.ai-shaped CIMD client: `oauth_clients.rs` `a_claude_ai_shaped_client_gets_what_it_needs`. The 2025-11-25 path is covered by the rmcp client in `mcp.rs` and e2e `mcp/compat-2025-11-25.spec.ts`. Sticky sessions for 2025-11-25 clients are noted in [ops/mcp.md §1](../ops/mcp.md#1-endpoint) and [docker.md](../ops/docker.md). Runbook: [ops/mcp.md §6, claude.ai](../ops/mcp.md#claudeai-oauth-e13-15-dod-41).
