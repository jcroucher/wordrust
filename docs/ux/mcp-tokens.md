# MCP tokens and scopes

Source: [PLAN C11](../PLAN.md#1-challenges-to-the-brief), [ADR-010](../adr/0010-mcp.md), [§11 trust boundary 7](../PLAN.md#11-security-architecture-and-threat-model-docssecuritythreat-modelmd), [M0.5/M4 DoD](../PLAN.md#18-definition-of-done-scripted-e2e-wherever-possible). Research: [../research/mcp.md](../research/mcp.md). Related: [admin-shell.md](admin-shell.md), [ai-chat-change-request.md](ai-chat-change-request.md).

## Purpose

This screen lets a user connect external AI clients over MCP (Claude Code, Cursor, VS Code; claude.ai once OAuth lands) with **least-privilege** access. The screen sits under the user menu → "Connected AI clients" (name and placement [I]). It has two stages:

- **Stage 1 (MVP):** scoped personal access tokens (PATs).
- **Stage 2 (M4):** OAuth 2.1 grants via an authorization server behind the `AuthorizationServer` trait. They are listed in the same place as connected apps [I].

Fixed rules shown on the screen:

- **Scopes map to the user's permissions.** A token can never exceed its owner's permissions.
- The tool list a client sees **varies with the granted scopes**, generated from the command/query registry.
- MCP can **create change requests but never approve or deploy them**. Approval happens only in a human admin session with step-up (C11).
- Destructive tools require **MRTR confirmation** (M4).
- Every call is **rate-limited and written to the audit log**.

## Wireframe

```
┌ Connected AI clients ─────────────────────────────────────────────────────────┐
│ [+ New token]                                    Endpoint: https://site/mcp   │
│ ┌ Name ───────────┬ Scopes ──────────────────┬ Last used ─┬ Expires ─┬──────┐ │
│ │ laptop-claude   │ content:rw media:r cr:create│ 3 min ago│ 89 days  │ [⋯]  │ │
│ │ cursor-dev      │ content:r schema:r        │ yesterday │ never ⚠  │ [⋯]  │ │
│ └─────────────────┴──────────────────────────┴────────────┴──────────┴──────┘ │
│                                                                               │
│ ┌ New token ────────────────────────────────────────────────────────────────┐ │
│ │ Name [__________]   Expires [90 days ▾] [I]                               │ │
│ │ Preset: ◉ Editor  ○ Read-only  ○ Developer (proposes changes)  ○ Custom   │ │
│ │ Scopes (limited to what you can do):                                      │ │
│ │  ☑ Content: read  ☑ Content: write/publish  ☐ Content: delete (confirm)  │ │
│ │  ☑ Media: read    ☐ Media: write   ☐ Menus   ☐ Schemas: read            │ │
│ │  ☐ Health/logs: read (redacted)   ☐ Change requests: create + view diff  │ │
│ │  ☐ Users: read          ← not available in Editor preset                 │ │
│ │  ✗ Approve / deploy    — never available over MCP                        │ │
│ │ Tools this token will see: content.list, content.get, content.publish …  │ │
│ │                                         [Cancel]  [Create token 🔒]      │ │
│ └───────────────────────────────────────────────────────────────────────────┘ │
│ Token created. Copy it now: it won't be shown again. [••••••] [Copy]         │
│ Setup snippets: [Claude Code] [Cursor] [VS Code]                             │
└───────────────────────────────────────────────────────────────────────────────┘
```

**Regions**

- **Token list:** name, scopes, last used, expiry, and a row menu (view audit, rotate, revoke).
- **New token form:**
  - Presets [I]. The Editor preset reproduces the M0.5 DoD: it can publish posts but cannot deploy or read users.
  - Scope checkboxes, with any scope above the user's own permissions hidden or disabled.
  - A live "tools this token will see" preview from the registry.
  - Creating a token needs step-up [I: consistent with secrets handling].
- **Approve/deploy** is shown as permanently unavailable, so users don't go looking for it.
- **One-time reveal:** the token value is shown once only. It is stored hashed [I].
- **Setup snippets** per client. The Cursor snippet notes that it uses the 2025-11-25 compatibility path (Cursor rejects servers that only speak 2026-07-28 [S]).
- **Audit view:** per-token call log (tool, arguments summary, result, MRTR confirmations, rate-limit hits).

## States

| State | What the user sees / can do |
|---|---|
| No tokens | Explainer plus [+ New token] and client snippets. |
| Token active | Last-used time is updated. The audit view is available. |
| Token near expiry [I] | A warning badge with text ("expires in 5 days"). [Rotate]. |
| Token revoked | Immediate effect on the next call. The row moves to "Revoked" with the audit kept. |
| Owner's permissions reduced | The token's effective scopes shrink automatically and the row shows "limited by your role" [I]. |
| Owner deactivated | All their tokens stop working [I]. |
| Rate limit hit | The row shows recent 429s. Limits come from settings [I]. |
| Change request created via MCP | It appears in Developer → Changes with an origin badge, to be approved only in the admin. |
| Destructive call pending (M4) | The client gets an MRTR `input_required` elicitation. Confirmations are logged. |
| Stage 2 (M4): OAuth app connected | Listed with the client (CIMD or DCR), granted scopes and [Disconnect]. claude.ai connects this way. |

## Edge cases

- **Leaked token** (e.g. committed to Git). [Revoke] is one click, and the audit view shows every use. gitleaks in the checks gate catches tokens in the site repo [I: token prefix makes this detectable].
- **Secrets are never exposed.** No scope grants secrets, shell or code execution (brief §9, PLAN §10.7 "never").
- **Logs scope** returns redacted logs only.
- **Content scope** respects PII flags, so masked fields stay masked [I].
- **Multi-node with the 2025-11-25 path** needs sticky sessions. The admin shows a warning if it detects multi-node without them [I].
- **Tool annotations** (`readOnlyHint`, `destructiveHint`) are advisory for clients. Enforcement is server-side via scopes and MRTR.
- **A token created by an admin** still can't approve. Approval tokens are minted only by step-up human sessions.

## Accessibility notes (WCAG 2.2 AA)

- **Token table:** a real `table`. The row menu is a menu button with arrow-key navigation, also reachable without hover.
- **Scopes:** checkboxes are grouped in a `fieldset`/`legend` per area. Disabled scopes keep a visible reason text that meets contrast. "Never available" uses text and an icon, not strike-through colour alone.
- **Tools preview** is announced through a polite live region after the scope changes settle (debounced [I]).
- **One-time token reveal:** focus moves to the reveal block, and a polite live region confirms "Token copied". The token stays visible until the user dismisses it. There is no timed disappearance (2.2.1).
- **Expiry warnings** are text plus an icon.
- **Target size ≥ 24 px. Reduced motion respected.**
