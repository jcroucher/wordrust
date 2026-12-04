# S5 verdict: rmcp MCP server with PATs (E00-13)

- **Date:** 2026-10-13.
- **Code:** [`spikes/s5-mcp/`](../../../spikes/s5-mcp/). It's throwaway. `./run.sh test` runs the automated checks, and `./run.sh` starts the manual-check server.
- **Stack:** rmcp 3.5.1 (`server`, `client`, `transport-streamable-http-server`, `transport-streamable-http-client-reqwest`), axum 0.8.9, Rust 1.98.0.

## Verdict

**Pass on everything that can be automated. The three manual client checks are pending you.**

**rmcp 3.5.1 serves both protocol revisions from one `StreamableHttpService` with no extra code** [V]:
- 2025-11-25 clients use the `initialize` handshake.
- 2026-07-28 clients use `server/discover`, are stateless, and send per-request `_meta`.

**PAT auth fits cleanly as a tower layer in front of `/mcp`.** Scope filtering works in both places it's needed:
- `tools/list` is filtered per token.
- `tools/call` returns HTTP 403 `insufficient_scope` for 2026-07-28 clients. Those clients send `Mcp-Method` and `Mcp-Name` headers, so the middleware decides without parsing the body.
- Older clients get the same refusal as a tool error from the handler.

One spec conflict for stage 1 is recorded below: the protected-resource metadata MUST list an authorization server, and a PAT-only server has none.

## Results

| Criterion (E00-13) | Result | Evidence |
|---|---|---|
| rmcp `StreamableHttpService` mounted on axum at `/mcp` | **Pass** | `app()` in `src/lib.rs`: `Router::nest_service("/mcp", …)` behind `middleware::from_fn_with_state` |
| PAT validation on the resource-server side | **Pass** | 256-bit random tokens with the prefix `wrpat_`, stored only as SHA-256 digests and scoped (`content:read`, `content:write`). Revoking a token takes effect on the next request |
| Invalid or missing PAT gives 401 with `WWW-Authenticate` | **Pass** | Missing: `Bearer resource_metadata="…/.well-known/oauth-protected-resource/mcp", scope="content:read"`. Invalid: the same plus `error="invalid_token"`. This is the format in the 2026-07-28 authorization spec [V] |
| RFC 9728 metadata | **Pass, with a caveat** | Served at both well-known paths: the path-suffixed one and the root fallback [V]. See [the conflict](#stage-1-conflict-protected-resource-metadata-requires-an-authorization-server) |
| 2 tools and 1 resource; list filtered by scope | **Pass** | `content.search` (read-only, `readOnlyHint=true`) and `content.publish` (`destructiveHint=true`), plus `wordrust://site/info`. The editor token lists both tools; the reader token lists only `content.search` |
| Reader can't publish | **Pass** | 2026-07-28: HTTP **403** with `error="insufficient_scope", scope="content:write"`, which the rmcp client surfaces as "Insufficient scope". 2025-11-25: `CallToolResult` with `isError: true` from the handler, because these clients don't send `Mcp-Name` |
| Both protocol versions served | **Pass** [V] | rmcp client in `Initialize` mode negotiated `2025-11-25`. In `Discover { preferred: [2026-07-28] }` mode it negotiated `2026-07-28`. Every test runs in both modes |
| Claude Code, Cursor and VS Code each list and call both tools | **Pending you** | Run `spikes/s5-mcp/run.sh`. It prints fresh PATs and the exact snippets; no client config is modified. Record a screenshot for each client here |
| Spec delta note written | **Pass** | [Below](#spec-delta-2026-07-28-vs-2025-11-25) |

There are 6 automated tests (`tests/s5.rs`), all passing.

## Design notes from the spike

- **Hashing: SHA-256, not argon2** [I]. The token is 256 bits of CSPRNG output, so a slow KDF adds nothing against brute force. An unsalted digest also doubles as the indexed lookup key, so there's one query per request and no token-id prefix to parse. Argon2 belongs on low-entropy human passwords (E02). Constant-time comparison isn't needed, because lookup is by digest equality inside the store.
- **Principal propagation.** The middleware inserts a `Principal` into the request extensions. rmcp passes the HTTP `Parts` into `RequestContext.extensions` [V], and the handler reads `Parts.extensions.get::<Principal>()`. No global state is needed.
- **Host allow-list.** rmcp checks the inbound `Host` header against `allowed_hosts`, which defaults to loopback only, as a DNS-rebinding defence [V]. M0.5 must set this from the site's configured domain, or every public request fails.
- **Sessions.** `StreamableHttpServerConfig::legacy_session_mode` defaults to `true`, so 2025-11-25 clients get `Mcp-Session-Id` sessions. 2026-07-28 requests are always stateless [V]. That means the multi-node note in PLAN §7 still holds: legacy clients need sticky sessions or a `session_store`. rmcp 3.5.1 has an external session store hook for cross-instance recovery [V].
- **Scope-filtered `tools/list` vs SEP-2567** [I]. 2026-07-28 says list endpoints "no longer vary per-connection". Filtering by the *authenticated principal* isn't per-connection, so it should be fine. But the result must not be cached by shared intermediaries: it needs `cacheScope: "private"`, which is rmcp's default for cacheable results (`CacheScope::Private`) [V] (SEP-2549). Confirm with the spec maintainers' guidance before M4.
- **Tool names with dots** (`content.publish`) were accepted by rmcp and by its client [V]. Whether all three real clients accept them is part of the manual check.

## Stage-1 conflict: protected-resource metadata requires an authorization server

The 2026-07-28 spec says the metadata document "**MUST** include the `authorization_servers` field containing at least one authorization server" [V]. PAT-only stage 1 has no authorization server.

The spike lists the site origin as the future issuer, where the M4 authorization server will live. A client that ignores its configured header and tries OAuth will then fail discovery cleanly ("Abort or use pre-configured values" in the spec's flow [V]).

Options for M0.5 [I]:
1. **(Recommended) Keep this shape.** Clients configured with a static `Authorization` header never see a 401, so they never start discovery.
2. **Omit `resource_metadata` and the metadata documents until M4.** This is non-conformant ("MCP servers MUST implement" the metadata [V]), but honest.

Verify option 1 during the manual client checks: start each client *without* a header once and note what it does.

## Spec delta: 2026-07-28 vs 2025-11-25

Primary sources:
- changelog: https://modelcontextprotocol.io/specification/2026-07-28/changelog
- authorization: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization
- authorization-server discovery: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization/authorization-server-discovery
- client registration: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization/client-registration

All read 2026-10-13 [V].

| Area | 2025-11-25 | 2026-07-28 | Impact on wordrust |
|---|---|---|---|
| **Statelessness** | `initialize` / `notifications/initialized` handshake; `Mcp-Session-Id` sessions; list endpoints could vary per connection | Handshake removed. Every request carries `io.modelcontextprotocol/protocolVersion` and `clientCapabilities` in `_meta`. Sessions and `Mcp-Session-Id` are removed. A new **`server/discover`** RPC is **MUST** (SEP-2567, SEP-2575) | Stateless serving is multi-node friendly. Keep sticky sessions only for 2025-11-25 clients (ADR-010 compatibility path). rmcp implements `server/discover` |
| **Notifications** | GET SSE stream; `resources/subscribe` | One `subscriptions/listen` POST stream with opt-in per type. `ping`, `logging/setLevel` and roots-changed are removed; log level is per-request `_meta` (SEP-2575) | Our list-changed notifications move to `subscriptions/listen`. Not needed in M0.5 |
| **Resumability** | SSE `Last-Event-ID` redelivery | Removed. A broken stream loses the request, and the client re-issues it (SEP-2575) | Commands must be idempotent or keyed. Matches our command design |
| **MRTR** | Server-initiated `elicitation/create`, `sampling/createMessage`, `roots/list` | The server returns `InputRequiredResult` (`resultType: "input_required"`) carrying `inputRequests`, and the client retries the original request with `inputResponses`. All results carry `resultType` (SEP-2322). The URL-elicitation completion notification is removed | The M4 "destructive tools need confirmation" flow is an MRTR round trip. rmcp has `CallToolResponse::InputRequired` and a client MRTR loop [V] |
| **Standard headers** | none | `Mcp-Method` and `Mcp-Name` are required on Streamable HTTP POSTs (SEP-2243) | Lets the auth middleware make 403 scope decisions without parsing the body (shown in this spike) |
| **Caching** | — | `ttlMs` and `cacheScope` are required on list and read results (SEP-2549) | Set `cacheScope: "private"` on scope-filtered lists |
| **Client registration** | DCR (RFC 7591) common; CIMD present | **CIMD is SHOULD; DCR is deprecated** (PR #2858). Priority: pre-registered → CIMD (if the AS advertises `client_id_metadata_document_supported`) → DCR → manual. DCR clients **MUST** send `application_type` (SEP-837) | The M4 authorization server must support CIMD first. DCR is only for backward compatibility. This changes ADR-010's "CIMD + DCR fallback" wording to "CIMD; DCR deprecated, optional" |
| **Issuer validation** | — | The AS **SHOULD** send `iss` (RFC 9207). Clients **MUST** validate a present `iss` (SEP-2468). Credentials are keyed by issuer (SEP-2352) | Our M4 AS must emit `iss` and advertise `authorization_response_iss_parameter_supported` |
| **Resource indicators** | RFC 8707 | Unchanged. The `resource` parameter is required, and the server **MUST** validate audience and **MUST NOT** pass tokens through [V] | PATs are minted for this site only. OAuth tokens must be audience-bound to the canonical `/mcp` URI |
| **Error codes** | `-32002` resource not found | `-32602`. New codes are in the range `-32020`…`-32099` | rmcp handles this per negotiated version [V] |
| **Deprecations** | — | Roots, Sampling, Logging, HTTP+SSE transport, DCR | Don't build on any of them |

## Open

1. **Manual checks (you).** Run `spikes/s5-mcp/run.sh`. Then, with each of Claude Code, Cursor and VS Code:
   - add the server with the printed snippet;
   - list tools;
   - call `content.search` and `content.publish`;
   - repeat with the reader PAT and confirm only `content.search` is listed;
   - once, start the client without the header and note its 401 behaviour.

   Record the client version and a screenshot here.
2. **Cursor and 2026-07-28.** The earlier research ([mcp.md](../mcp.md)) found Cursor rejects 2026-07-28-only servers. This server also serves 2025-11-25, so Cursor should connect via `initialize`. The manual check confirms it.
