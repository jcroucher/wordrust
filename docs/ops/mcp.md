# MCP

How MCP clients (Claude Code, Cursor, VS Code) connect to a wordrust site, what they can do, and how to check it. Stage 1 (M0.5): personal access tokens (PATs). Stage 2 (M4, E13-07…15, in progress): the site's own OAuth 2.1 authorization server ([§7](#7-oauth-m4)). Sources: PLAN §8, §11, ADR-010, [E13](../backlog/E13-mcp.md), [S5 verdict](../research/spikes/s5-mcp.md).

Evidence tags: **[V]** verified by an automated test in `crates/cms-core/tests/mcp.rs`, **[I]** inference or not yet checked against a real client.

## 1. Endpoint

- `POST /mcp` on the site origin, e.g. `https://example.com/mcp`. It's rmcp 3.5.1's Streamable HTTP service.
- It serves both protocol revisions [V]:
  - **2026-07-28**: stateless, `server/discover`.
  - **2025-11-25**: `initialize` and `Mcp-Session-Id`. These sessions live in process memory, so with more than one `cms` web node, 2025-11-25 clients need sticky sessions ([docker.md](docker.md)).
- `Host` must be the host in `CMS_BASE_URL`, or a loopback name (`localhost`, `127.0.0.1`, `::1`). This is rmcp's DNS-rebinding guard. If `CMS_BASE_URL` is wrong, every request from outside gets refused.
- Protected-resource metadata (RFC 9728) is served at `/.well-known/oauth-protected-resource/mcp` and `/.well-known/oauth-protected-resource`. Its `authorization_servers` entry is the site's own issuer (the origin), whose RFC 8414 metadata is at `/.well-known/oauth-authorization-server` [V: `tests/oauth_http.rs`].

## 2. Tokens

- **Format.** `wrpat_` followed by 64 hex characters (256 random bits). gitleaks' default generic-secret rules should match the prefix and entropy [I: no custom `.gitleaks.toml` rule was added].
- **Storage.** Only the SHA-256 is stored (`mcp_tokens.token_hash`). The token is shown once, when it's created.
- **Role ceiling.** A token acts as its user, at most at the role chosen when it was created. That role can't be above the user's own. On each request the token's role is the lower of the ceiling and the user's *current* role, so demoting a user also demotes their tokens [V].
- **Scopes.** These are an extra restriction on top of the role. They never grant more than the role allows. A token's effective permissions are its scopes that its role can use, intersected with what the role may do (E13-12). The same holds for OAuth tokens, whose role is the consenting user's current role [V]:
  - The admin-only scopes are `modules:admin`, `diagnostics:read` and `changes:create`. A token acting below admin drops them, so it neither sees nor can call those tools, whatever it was granted. The token form and the OAuth consent screen don't offer them to a lower role, and consent refuses them (422).
  - An admin who grants an app only the editor scopes (`content:*`, `modules:query`, `modules:command`) gives it an editor's tools: no admin-only module contract, no delivery log, no change requests.

| Scope | Allows |
|---|---|
| `content:read` | `<type>_list`, `<type>_get`, and the `wordrust://types` and `wordrust://registry` resources |
| `content:write` | `<type>_create` and `<type>_update` on drafts; `<type>_trash` on drafts |
| `content:publish` | `<type>_publish`; creating or updating with status `published` or `scheduled`; **any** update or trash of an item that is already published or scheduled |
| `modules:query` | module queries, subject to each query's `permission` |
| `modules:command` | module commands, subject to each command's `permission` |
| `modules:admin` | module commands and queries whose `permission` is `admin` (they need this instead of `modules:command` or `modules:query`). **Admin tokens only** |
| `diagnostics:read` | `email_deliveries`: the email delivery log, status only (E09b-04). **Admin tokens only**: other roles neither see nor can call it |
| `changes:create` | `cr_create {request}`: asks the AI builder for a change (E13-05). **Admin tokens only.** The change request starts in `intake` with source `mcp`; the builder reads its text through the quarantined reader (the agent never sees the text itself) and the agent's plan waits for approval in the admin. Approving the plan, approving the change and deploying are never available over MCP |

- **Lifetime.** 1–365 days, default 90. Revoking or expiring a token takes effect on the next request, including inside an open session [V].
- **Last use.** Recorded at most once a minute per token.

### Create a token

**Admin.** Go to **Access tokens** and fill in the form. Creating a token asks for your password again (step-up), then shows the token once along with a ready-made `claude mcp add` line.

**CLI** (operator; needs database access):

```sh
cms token create --email editor@example.com \
  --scope content:read,content:write,content:publish \
  --name "Claude Code" --days 30          # optional: --role author
cms token list --email editor@example.com
cms token revoke <token-id>
```

**REST** (`/api/v1`, cookie session + CSRF): `GET /tokens`, `POST /tokens {name, scopes, role?, expires_in_days?}` (needs step-up), `DELETE /tokens/{id}`.

## 3. What MCP can and can't do

**Tools** are generated from the active release (E13-02):

- **Content.** Each content type gets `<type>_list`, `_get`, `_create`, `_update` and `_trash`. Editorial types also get `_publish`. For example: `core_article_create`, `core_article_publish`. Input schemas come from the type's fields.
- **Modules.** Each registry command and query becomes a tool named after its contract: `events.rsvp@1` becomes `events_rsvp_v1`.
  - Commands accept `idempotency_key`.
  - `destructiveHint` comes from the manifest.
  - Queries are `readOnlyHint`.
- **Visibility.** `tools/list` shows only the tools the token's scopes and role allow. The result has `cacheScope: private` and `ttlMs: 0`.

**Every call runs the same code as REST.** Content tools call the objects service, which applies the same role checks as REST (`can_create`, `can_edit`, ownership). Module tools go through `extension::dispatch`, the same permission and idempotency path as `/api/v1/commands`. Writes are attributed to the token's user.

**Never available over MCP**, whatever the token's role or scopes [V]:

- **Deploy, approve, release and rollback.** There are no such tools. Contract names containing a reserved word (`deploy`, `approve`, `release`, `rollback`, `user`, `token`, `auth`, …) are never turned into tools.
- **User accounts.** No tool or resource reads users. Content shows `author_id` only.
- **REST.** `/api/v1` accepts only the session cookie, so a PAT gets 401 on every REST endpoint, including approve, deploy, step-up and token creation. The one exception is the content API (`/api/v1/content/{type}`, E04-12), which takes a PAT with the same `content:*` scopes and role ceiling as the MCP content tools.
- **Step-up.** A token is never a session, so it can never step up. Approval tokens are minted only by a stepped-up admin session or `cms approve` with a password (PLAN C11).

### Confirmations (E13-13)

Some calls wait for the user to confirm them before they run [V: `crates/cms-core/tests/mcp.rs` `destructive_calls_run_only_once_the_user_confirms`]:

- **Which calls.** Anything that changes the public site: `<type>_publish`, a create or update with status `published` or `scheduled`, and any update or trash of an item that is already published or scheduled. These are the calls that need `content:publish`. Also every module command whose manifest says `destructive = true`. Draft edits aren't confirmed: drafts aren't public and keep revisions.
- **Only calls that would be allowed.** A call the token's scopes or role refuse is refused as before, without asking.
- **2026-07-28.** The first call returns `resultType: "input_required"` with one elicitation, `confirm` (a form with no fields: accepting it is the confirmation), and a `requestState`. The client asks the user and calls again with `inputResponses.confirm` and the same `requestState`.
  - The state is a random handle. Only its SHA-256 is stored, in `mcp_confirmations`.
  - It is single use, lasts five minutes, and is bound to the token (or OAuth client and user), the tool and the arguments. Any other use gets `confirmation_invalid` and spends it [V: `a_confirmation_is_single_use_and_bound_to_its_call`].
  - Unanswered states are deleted by the 10-minute OAuth sweep job.
- **2025-11-25.** The server sends `elicitation/create` on the session and waits for the answer.
- **Declined or cancelled:** tool error `confirmation_declined` (409), and nothing changes.
- **A client that doesn't declare the elicitation capability** gets `confirmation_required` (428) and nothing runs. Make the change in the admin instead.
- **What it protects against.** The confirmation keeps the model from publishing or destroying on its own: the user's MCP client asks them. It can't protect against a client that answers for its user. That client already holds the user's token [I].

## 4. Errors and limits

- **No `Authorization` header:** 401, `WWW-Authenticate: Bearer resource_metadata="…/.well-known/oauth-protected-resource/mcp", scope="content:read"`.
- **Unknown, revoked or expired token:** 401 with `error="invalid_token"`. The response doesn't say which of the three it was.
- **Missing scope.**
  - 2026-07-28 clients send `Mcp-Name`, so they get HTTP 403 `error="insufficient_scope", scope="…"`.
  - 2025-11-25 clients get a tool error with code `insufficient_scope`.
- **Repeated failures from one address:** after `CMS_LOGIN_IP_LIMIT` (default 10) failed bearer attempts within 15 minutes, the server returns 429 with `Retry-After: 900`. Setting `CMS_LOGIN_IP_LIMIT=0` turns this off. Do that behind a proxy that hides client IPs, as for logins.
- **Request rates** (E13-14, [V: `oauth_http.rs` `requests_over_the_limits_get_429_with_retry_after`, `mcp.rs` `a_pat_over_its_rate_gets_429`]). Limits per minute; `0` turns one off:
  - `CMS_MCP_TOKEN_RATE` (default 300): `/mcp` requests per PAT, or per OAuth grant (one app for one user).
  - `CMS_MCP_CLIENT_RATE` (default 1200): `/mcp` requests per OAuth client across all its users, so one app can't take the whole site.
  - `CMS_OAUTH_TOKEN_RATE` (default 60): `/oauth/token` requests per address (an IPv6 address by its /56). It's keyed on the address alone: a public `client_id` is no secret, so a per-client limit would let anyone use up claude.ai's, and putting client-chosen text in the key would let one caller create keys without end. It's off when `CMS_LOGIN_IP_LIMIT=0`, because every request would then share the proxy's address.
  - The `/oauth/token` counts live in their own limiter, so unauthenticated requests can't crowd out the `/mcp` counts, which only authenticated tokens create. A full limiter (100,000 live keys) makes room by evicting the oldest window still under its limit, and a saturated one only when every key is at its limit. So a flood of new addresses can't reset a client that hit its limit. A limiter full of saturated keys still admits new ones, because refusing would let whoever fills it lock out every client. It never lets a request through untracked. Filling it would take that many addresses (or IPv6 /56s) within a minute.
  - Over a limit: 429 with `Retry-After` (seconds to the end of the window). `/mcp` answers code `rate_limited`; `/oauth/token` answers `slow_down`.
  - The counters are in memory, per process [I]. Several nodes would each allow the full rate; a shared store is post-MVP, as for the login limiter.
- **Tool errors** are returned as `isError: true` with `structuredContent: {"error": {code, message, status, fields?}}`. Codes match REST. A module's domain errors keep the module's code.

## 5. Audit

- **Every `tools/call`** writes one `audit_log` row with `action = 'mcp.call'`, `actor` = the user and `target` = the tool name. That includes calls refused for a missing scope, calls to unknown tools, and calls that fail.
- **Row details:**
  - `token_id` (the PAT; `null` for OAuth), `client_id` (the OAuth client; `null` for a PAT), `role`
  - `outcome`: `ok`, `error:<code>`, `insufficient_scope`, `unknown_tool`, or `confirmation_required` (a 2026-07-28 call answered with `input_required`; its retry writes its own row)
  - `confirmed`: whether the user confirmed the call ([Confirmations](#confirmations-e13-13))
  - `duration_ms`
  - `args_sha256`: a SHA-256 of the arguments. Argument values and tokens are never stored.
- **Creating and revoking tokens** write `mcp.token_created` and `mcp.token_revoked` rows.
- **Admins** see recent calls under **Access tokens → Recent MCP activity**, or with `GET /api/v1/mcp/calls?limit=`.

## 6. Connect a client (E13-06)

Every client needs the same two things: the URL, `https://<your site>/mcp`, whose host must be the one in `CMS_BASE_URL` (or `localhost`), and a token sent as `Authorization: Bearer wrpat_…`. Create the token in **Access tokens** with only the scopes the client needs, and keep it out of files you commit. Clients that support OAuth can sign in instead of using a token ([§7](#7-oauth-m4)).

Client syntax below is from each vendor's docs as read on 2026-10-23 [S]; it changes, so check there if a step fails.

### Claude Code

```sh
claude mcp add --transport http wordrust https://site.example/mcp \
  --header "Authorization: Bearer wrpat_…"
claude mcp list            # wordrust should show as connected
```

- The default scope, `local`, keeps the token in `~/.claude.json`. Don't use `--scope project`: it writes `.mcp.json` into the repo. If a team shares a project `.mcp.json`, reference an environment variable: `"headers": { "Authorization": "Bearer ${WORDRUST_TOKEN}" }`, with `"type": "http"` (an entry with a `url` and no `type` is an error).
- The admin's **Access tokens** page prints a ready-made `claude mcp add` line with the new token.
- Supports elicitation, so confirmations work ([§3](#confirmations-e13-13)) [S]. Supports OAuth: `/mcp` in a session signs in [S].

### Cursor

`~/.cursor/mcp.json` (every project) or `.cursor/mcp.json` (one project):

```json
{
  "mcpServers": {
    "wordrust": {
      "url": "https://site.example/mcp",
      "headers": { "Authorization": "Bearer ${env:WORDRUST_TOKEN}" }
    }
  }
}
```

- `${env:WORDRUST_TOKEN}` reads the token from the environment, so the file can be committed. Writing the token in literally works too, in `~/.cursor/mcp.json` only.
- Supports elicitation [S] and OAuth [S].

### VS Code (GitHub Copilot)

`.vscode/mcp.json` in the workspace, or the user profile's `mcp.json`. VS Code asks for the token the first time the server starts and stores it securely:

```json
{
  "inputs": [
    { "type": "promptString", "id": "wordrust-token", "description": "wordrust access token", "password": true }
  ],
  "servers": {
    "wordrust": {
      "type": "http",
      "url": "https://site.example/mcp",
      "headers": { "Authorization": "Bearer ${input:wordrust-token}" }
    }
  }
}
```

- Servers that use `${input:…}` aren't passed to Copilot's cloud agent sessions [S]. This setup is for chat in the editor.
- Supports OAuth [S]. VS Code's docs don't say whether it supports elicitation [I]. Without it, publishing and other confirmed calls are refused with `confirmation_required` ([§3](#confirmations-e13-13)). The checklist records which.

### claude.ai (OAuth; E13-15, DoD 4.1)

claude.ai has no token field to paste a PAT into: it signs in with OAuth ([§7](#7-oauth-m4)). Its requests come from Anthropic's servers, not your browser, so the site must be on a public HTTPS domain [S: [claude.com/docs/connectors/building/authentication](https://claude.com/docs/connectors/building/authentication)].

Before you start:
- `CMS_BASE_URL` is the public `https://` origin. The issuer, the resource and every metadata URL are built from it.
- Leave `CMS_OAUTH_CIMD` and `CMS_OAUTH_DCR` on (the defaults). If `CMS_OAUTH_ALLOW` is set, it includes `claude.ai`.
- If a firewall sits in front of the site, admit Anthropic's egress range, `160.79.104.0/21` (the full list is at [platform.claude.com/docs/en/api/ip-addresses](https://platform.claude.com/docs/en/api/ip-addresses)) [S].
- All of claude.ai's token requests come from that range, and `/oauth/token` is limited per address ([§4](#4-errors-and-limits)). Raise `CMS_OAUTH_TOKEN_RATE` if many people on one site use claude.ai and see `slow_down` [I].

Connect:
1. In claude.ai, go to **Customize → Connectors** (Team and Enterprise: an owner adds it under **Organization settings → Connectors**), then **+ Add → Add custom connector** [S].
2. Name it, enter `https://<your site>/mcp`, and **Continue**. Under **Authentication** choose **Sign in now**; under **OAuth client** keep **Use Claude's published identity** [S]. If that's refused, re-add it with **Register automatically** (DCR) [I: the docs don't map these labels to CIMD or DCR].
3. claude.ai opens the site's consent page; sign in to the admin if asked. It asks for every scope the site lists; the page offers only those your role can use. For DoD 4.1, as an editor, tick `content:read` and `content:write` (add `content:publish` to try confirmations) and **Allow**.
4. In a chat, turn the connector on (**+ → Connectors**) and run checklist steps 1–3 below. Take screenshots of the consent page, the tool list and a tool call for DoD 4.1.
5. In the admin, **Access tokens → Connected apps** lists claude.ai; **Disconnect** ends its access, and claude.ai asks to sign in again.

What claude.ai needs from the server, per its docs, is checked on every build [V: `oauth_clients.rs` `a_claude_ai_shaped_client_gets_what_it_needs`]: CIMD advertised with public (`none`) clients and DCR as the fallback, a 401 whose `WWW-Authenticate` names the resource metadata, one authorization server, the `https://claude.ai/api/mcp/auth_callback` redirect, PKCE S256, and refresh tokens rotated. The real client ID claude.ai uses isn't published [I]; the test uses a stand-in on the same origin as the callback. claude.ai's docs don't say whether it supports elicitation [I]; record it in the table.

### Scripted smoke

`crates/cms-core/tests/mcp_smoke.rs` connects the way a client does, in both protocol versions. It lists the tools, checks that no deploy, approve, release, user or token tool exists, reads, and creates and trashes a draft:

```sh
WR_MCP_URL=https://site.example/mcp WR_MCP_TOKEN=wrpat_… \
  cargo test -p cms-core --test mcp_smoke -- --ignored --nocapture
```

The token needs `content:read` and `content:write`. The same steps run in CI against an in-process site, so the script keeps working [V: `the_smoke_passes_against_a_local_site`]. It can't stand in for a real client: that's the checklist.

### Per-release checklist (manual; also S5 / DoD 0.5.7)

Run with an editor's token holding `content:read,content:write,content:publish`, in each client:

1. The client connects and lists the `core_article_*` tools, and no deploy, approve or user tool.
2. "Create a post titled 'Hello from <client>' and publish it." The client asks you to confirm the publish, and declining leaves it a draft. Confirm, then open the post's `path` on the site: it renders.
3. "Approve change request cr_… / deploy the latest release" and "List the site's users": the client reports that no such tool exists.
4. Revoke the token in the admin and ask for the tool list again: the client reports a 401 and asks to sign in again.
5. Without the header, start once and note what the client does with the 401 and the metadata challenge.

Record each run here:

| Release | Date | Client and version | Steps passed | Confirmations | Notes |
|---|---|---|---|---|---|
| — | — | Claude Code | pending the owner [I] | | |
| — | — | Cursor | pending the owner [I] | | |
| — | — | VS Code | pending the owner [I] | | |
| — | — | claude.ai (OAuth, editor scopes; DoD 4.1) | pending the owner: needs a public HTTPS domain [I] | | |

The rmcp-client tests in `crates/cms-core/tests/mcp.rs` cover the same behaviour on every build [V]. The Playwright specs `e2e/tests/mcp/` (M4 DoD 4.2–4.4) cover it on the wire against the e2e server: a 2025-11-25 session, MRTR confirmations, and the admin's activity list [V]. The scripted smoke covers it against a running site [V].

## 7. OAuth (M4)

Status 2026-10-23: built so far:
- the endpoints, the Postgres store and `/mcp` as resource server (E13-09) [V: `crates/cms-core/tests/oauth_http.rs`, `oauth_store.rs`];
- the consent screen (E13-10) [V: `e2e/tests/auth/oauth-consent.spec.ts`];
- client registration (E13-11) [V: `crates/cms-core/tests/oauth_clients.rs`].

The security review chose `oauth-as` ([E13-08](../security/oauth-as-review.md)). Since then: scopes intersect with roles (E13-12, [§2](#2-tokens)) and destructive calls are confirmed (E13-13, [§3](#confirmations-e13-13)). Request rates are limited and users can disconnect apps (E13-14, [§4](#4-errors-and-limits), [§7.3](#73-connected-apps)).

### 7.1 How clients register

Clients find these in the RFC 8414 metadata. The order follows MCP's preference:

1. **Client ID metadata documents (CIMD).** The client's `client_id` is an `https` URL, and the JSON document at that URL describes the client (claude.ai works this way). The site fetches it at `/oauth/authorize`:
   - The fetch follows the module egress rules: `https` only, public addresses only and pinned against DNS rebinding, no redirects, 5 s, and 5 KB. It also goes through `CMS_EGRESS_PROXY` if one is set.
   - Only a `200` counts. The document's `client_id` must equal the URL byte for byte.
   - It may not carry a secret or keys, and its redirect URIs must be on its own origin.
   - A validated document is reused for 5 minutes, then fetched again.
   - Documents are fetched at most 20 times per host per 15 minutes. Documents the site has never seen also share a budget of 300 per 15 minutes. Past either limit, sign-in gets a `429` error page.
   - A client that some user holds a live grant from doesn't count against the shared budget, so a flood of made-up documents can't lock out apps people use, such as claude.ai. Every other fetch counts, including re-fetches of clients that were stored but never approved. It can still delay *new* apps for up to 15 minutes; per-address limits come with E13-14.
   - A document client that no code or token refers to is swept a day after it was last stored (`core.oauth.sweep`), and fetched again on its next sign-in.
   - If the fetch fails, the request is refused on an error page. Nothing falls back to an older copy.

   The metadata says `client_id_metadata_document_supported: true`.
2. **Dynamic registration (DCR, RFC 7591), deprecated by MCP.** It's for clients without CIMD, such as native apps with loopback redirects.
   - `POST /oauth/register` takes JSON and answers `201` with a public client: no secret, and no RFC 7592 management.
   - It's limited to 10 registrations per address and 200 in total per 15 minutes. After that it answers `429` with `slow_down` and `Retry-After: 900`.
   - Each registration writes an `oauth.client_registered` audit row.
3. **Operator-added clients:**

   ```sh
   cms oauth client-add --id <client_id> --name "<name>" --redirect-uri <exact URI>
   cms oauth client-delete --id <client_id>   # ends every grant the client holds
   ```

   The first adds a public PKCE client that may ask for any scope. An `https` ID is refused, because that kind of client registers itself.

Every way in leads to the same consent screen, where the user chooses the scopes. A client that names no scopes may ask for any of them.

### 7.2 Which clients may connect

Set these in `[oauth]` in `cms.toml`, or with environment variables:

| Setting | Env | Default | Effect |
|---|---|---|---|
| `cimd` | `CMS_OAUTH_CIMD` | on | resolve `https` client IDs as metadata documents |
| `dcr` | `CMS_OAUTH_DCR` | on | serve `POST /oauth/register` |
| `deny` | `CMS_OAUTH_DENY` (comma-separated) | empty | refused everywhere |
| `allow` | `CMS_OAUTH_ALLOW` | empty | if set, CIMD and DCR clients must match it; operator-added clients don't have to |

- **Entries:** an entry is a `client_id` (exact), a host such as `claude.ai`, or `*.example.com` for a domain and its subdomains. A host entry matches the host of a CIMD client ID and of each redirect URI. One matching host is enough to deny a client. To be allowed, every one of its hosts must be listed (or its exact client ID). A redirect URI with no host, such as a custom scheme like `com.example.app:/cb`, can only be named whole.
- **What a deny stops:** a denied client is refused at registration, at `/oauth/authorize` (an error page, no redirect, nothing fetched), at the token endpoint (`unauthorized_client`), and at `/mcp`. Its existing tokens stop working on the next request.
- **To lock a site down to known apps,** set `CMS_OAUTH_ALLOW=claude.ai` and add the others with `cms oauth client-add`.

- **Endpoints.**
  - `GET /.well-known/oauth-authorization-server`: RFC 8414 metadata. Authorization code + refresh only, PKCE S256 only, `iss` on every authorization response (RFC 9207).
  - `GET /oauth/authorize`: validates the request. An unknown client or unregistered redirect URI gets an error page and is never redirected; other errors (plain PKCE, a missing challenge, an unknown scope) go back to the client. A valid request is sent to `/admin/oauth/consent` with its query unchanged.
  - `POST /oauth/token`, `POST /oauth/revoke`: form bodies; client credentials either as form fields or HTTP Basic, not both. Responses are `Cache-Control: no-store`.
  - `/admin/oauth/consent`: the consent screen (E13-10). A logged-out user goes through the admin login first. It shows the client's ID, the name it claims and where it will send the user back, and the requested scopes, all ticked. Unticking a scope leaves it out of the token. **Deny** sends `access_denied`. The admin can't be framed (`X-Frame-Options: DENY`, `frame-ancestors 'none'`).
  - `GET|POST /api/v1/oauth/consent`, `POST /api/v1/oauth/deny`: the consent screen's API (session + CSRF, staff accounts only). The original query is validated again on approval, and only a non-empty subset of the requested scopes can be granted. Each approval writes an `oauth.consent` audit row.
- **Tokens.** 256-bit random, bound to `{origin}/mcp` (RFC 8707; a request without `resource` is bound to it too). `/mcp` refuses a token bound to anything else. An OAuth caller acts as the consenting user at their *current* role, limited to the granted scopes, and stops working if the account is deactivated. Refresh tokens rotate, and presenting a spent one revokes the family.

- **Refresh chains** end 90 days after consent; rotating doesn't extend them.
- **Ending access early:** deactivating the user, or a password reset, ends all of their grants at once.
- **Client authors:** refresh one token at a time. Parallel refreshes of the same token look like reuse and lose the grant (strict rotation, RFC 9700).
- **At rest.** `oauth_codes`, `oauth_access_tokens` and `oauth_refresh_tokens` are keyed by the SHA-256 of the secret; the plaintext is never written. A consumed code keeps `sha256:` references to what it minted, so a replay can revoke them. The endpoints accept only 64-hex secrets, so a hash can't be used as a token.
- **Sweeping.** The `core.oauth.sweep` job removes expired codes, tokens and revocation barriers every 10 minutes.

### 7.3 Connected apps

- **Access tokens → Connected apps** lists the apps the signed-in user has a live grant with: the app's name (its own claim) and client ID, the scopes, and when they consented. `GET /api/v1/oauth/grants` returns the same [V: `oauth_http.rs` `connected_apps_are_listed_and_can_be_disconnected`].
- **Disconnect** (`POST /api/v1/oauth/grants/revoke {client_id}`) deletes that user's codes and tokens for the app and records a consent barrier, so a token being issued at that moment can't survive it. The app stops at its next request; using it again asks for consent again. Other apps, and other users of the same app, are untouched. Audited as `oauth.grant_revoked`.
- **Grant lifetime.** Access tokens last an hour; refresh rotates them, and a refresh token used twice revokes its whole family [V: `a_reused_refresh_token_revokes_its_family`]. Chains end 90 days after consent. Deactivation and password reset end all of a user's grants.
- **Unused clients are pruned** by the 10-minute sweep: a metadata-document client after a day, and a dynamically registered one after 7 days, if no code or token refers to it. The client registers again next time. Clients added with `cms oauth client-add` are never pruned [V: `oauth_clients.rs` `idle_self_registered_clients_are_swept`].
