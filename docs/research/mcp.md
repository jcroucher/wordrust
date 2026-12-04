# MCP (Model Context Protocol) research

> **Update 2026-10-13:** the spec delta table (2026-07-28 vs 2025-11-25: CIMD, DCR, statelessness, MRTR, headers, caching, `iss`) and the rmcp findings are in the [S5 verdict](spikes/s5-mcp.md).

Researched 2026-10-13.

Tags:
- **[V]** verified against a primary source
- **[S]** secondary source
- **[I]** inference

## Spec: 2026-07-28 (latest)

Released 28 Jul 2026 and described by the project as its biggest revision since launch [V].

- https://modelcontextprotocol.io/specification/2026-07-28
- https://blog.modelcontextprotocol.io/posts/2026-07-28/

### Stateless core

- The `initialize` handshake and the `Mcp-Session-Id` header are gone.
- Each request carries its protocol version, client info and capabilities in `_meta`.
- Servers can therefore sit behind a plain round-robin load balancer.

### MRTR (multi round-trip requests)

1. The server replies with `resultType: "input_required"` and a list of `inputRequests` (for example, an elicitation form).
2. The client retries with `inputResponses` plus an opaque `requestState`.

This replaces server-to-client requests over a held-open stream. **We use MRTR to confirm destructive actions.**

### Routing and caching

- `Mcp-Method` and `Mcp-Name` headers let gateways route requests.
- `x-mcp-header` mirrors a tool parameter into an `Mcp-Param-*` header.
- `tools/list`, `prompts/list`, `resources/list` and `resources/read` return `ttlMs` and `cacheScope`.
- Tool ordering should stay stable between calls.

### Transports

- Streamable HTTP and stdio.
- The old HTTP+SSE two-endpoint transport is formally deprecated.

### Authorization

- OAuth 2.1, protected resource metadata (RFC 9728) and resource indicators (RFC 8707) all remain.
- Issuer validation (RFC 9207) is now required.
- Dynamic Client Registration is reported as **formally deprecated in favour of Client ID Metadata Documents (CIMD)** [V per the research agent].
  - A reviewer noted that CIMD (SEP-991) already appeared in 2025-11-25.
  - **Spike S5 re-verifies exactly what changed.**
- The tool list may vary with the caller's granted scopes.

### Tools

- `outputSchema` plus `structuredContent`. Servers should also return the JSON as text.
- Tool annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`) are untrusted unless the server is trusted.
- Tools can now have icons.

### Extensions and deprecations

- Tasks became the extension `io.modelcontextprotocol/tasks` (`tasks/get`, `tasks/update`). MCP Apps is also an extension.
- Roots, Sampling and Logging are deprecated with at least 12 months' notice. There is now a formal deprecation policy.

## SDKs

| SDK | Version | Status |
|---|---|---|
| **rmcp (Rust)** | 3.5.1, 2026-10-05, Apache-2.0, 35M downloads [V] | **Tier 1 since 2026-08-21** (67/67 server, 50/50 client conformance) [S]. Implements 2026-07-28 and stays compatible with 2025-11-25 [V]. Streamable HTTP is a Tower service. Built-in OAuth is client-side. |
| TypeScript | v2.3.1 (2026-10-05), split into `@modelcontextprotocol/server`, `/client` and `/core` (Apache-2.0); v1 `@modelcontextprotocol/sdk` 1.32.1 (MIT) [V] | Tier 1 |

Conflict in the sources: the official 2026-07-28 blog post listed Rust as "beta". The tier promotion came later (2026-08-21) [S].

## Client compatibility

| Client | Status |
|---|---|
| Claude (Desktop, Code, claude.ai) | Supports the modern protocol [S] |
| ChatGPT | "Connectors" became "apps" in Dec 2025, and the directory became a "plugin directory" in Jul 2026. Full custom MCP with write actions needs Developer Mode on Business, Enterprise or Edu plans; Pro is read/fetch only [S] |
| **Cursor** | Supports 2024-11-05 through 2025-11-25. **No timeline for 2026-07-28, and it rejects servers that only speak the new protocol** [S] https://forum.cursor.com/t/mcp-client-cannot-connect-to-modern-only-2026-07-28-streamable-http-servers-legacy-initialize-rejected/172536 |
| VS Code / Copilot | Remote HTTP and OAuth supported. Support for 2026-07-28 not confirmed [S] |

## Design consequences (ADR-010)

### Protocol support

- Implement 2026-07-28 **and** keep the 2025-11-25 `initialize`/session path (needed for Cursor).
- That compatibility path is stateful, so it needs sticky sessions or a single node.

### Authentication

- **Stage 1:** scoped personal access tokens.
- **Stage 2:** an OAuth AS with PKCE, RFC 9728/8707/9207, and CIMD with DCR as a fallback.

### Tools

- Generate tools and resources from the commands/queries registry.
- Annotate every tool.
- Confirm destructive tools with MRTR elicitation.

### Deployment and limits

- MCP can create change requests, but **never** approve or deploy them.
- Rate limits and an audit log on every call.

## Other sources

- GitHub MCP server adoption: https://github.blog/changelog/2026-07-23-github-mcp-server-supports-the-next-mcp-specification/
- Vercel: https://vercel.com/changelog/vercel-mcp-now-supports-the-2026-07-28-mcp-specification
- Cloudflare: https://developers.cloudflare.com/changelog/post/2026-07-28-cloudflare-mcp-servers-mcp-2026-07-28/
- WordPress MCP adapter v0.7.0 (2026-10-02, GPL-2.0) exposes WordPress Abilities as MCP tools [V]: https://github.com/WordPress/mcp-adapter
