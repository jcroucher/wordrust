# Install wizard

Source: [PLAN §13](../PLAN.md#13-ux-flows-wireframe-descriptions-in-docsux), [§14 State and persistence](../PLAN.md#state-and-persistence-rebuilds-must-never-lose-changes-or-uploads-hard-requirement), [C8](../PLAN.md#1-challenges-to-the-brief), [ADR-013](../adr/0013-stateless-images-data-root.md). Related: [admin-shell.md](admin-shell.md), [mcp-tokens.md](mcp-tokens.md). Milestone M1.

## Purpose

The install wizard is the first-run setup after `docker compose up` / `cms init` (C8). It turns a fresh data root into a working site in a few minutes (M1 DoD: a clean install on a 2 GB VPS in ≤ 15 min). The steps are (PLAN §13):

**Site → Admin → Theme → AI provider (optional) → Key backup → Done**

The site is fully usable without AI, and `lite` mode (`cms` + `postgres`) runs on 1 GB. The key backup is **forced**, because the master key is unrecoverable by design.

## Wireframe

```
┌ Set up your site ─────────────────────────────────────────────────────────────┐
│ ① Site ─ ② Admin ─ ③ Theme ─ ④ AI provider (optional) ─ ⑤ Key backup ─ ⑥ Done │
├───────────────────────────────────────────────────────────────────────────────┤
│ ⑤ Back up your encryption key                                                 │
│                                                                               │
│  This key encrypts secrets such as AI and email credentials. If you lose it,  │
│  nobody can recover them, not even us. You would re-enter those credentials.  │
│  Your content is not affected.                                                │
│                                                                               │
│  ┌──────────────────────────────────────────────┐                             │
│  │ ••••••••••••••••••••••••••••  [Show] [Copy]  │   [Download key file]       │
│  └──────────────────────────────────────────────┘                             │
│  To confirm, type the last 6 characters of the key: [______]                  │
│                                                                               │
│                                         [‹ Back]   [I've stored it safely ›]  │
└───────────────────────────────────────────────────────────────────────────────┘
```

**Steps**

1. **Site.** Name, primary URL/domain, locale, timezone. Shows the data root path and that it is a bind mount (`./data/`), so the operator knows where state lives.
2. **Admin.** Email, password (argon2id), with step-up explained ("you'll re-enter this to approve deployments" [I]). Optional SMTP for reset email. It can be set up later, but the wizard warns that password reset emails need it.
3. **Theme.** The default theme and a second theme (WCAG 2.2 AA themes, E6). Or "import from WordPress later", linking to [migration-wizard.md](migration-wizard.md).
4. **AI provider (optional).**
   - Choose Anthropic Messages or an OpenAI-compatible endpoint (OpenAI, Ollama, vLLM, LM Studio).
   - Enter the API key, which is stored encrypted and never placed in model context (PLAN §10.5), and set a budget cap.
   - [Skip], which keeps the site working with the AI panel off.
   - A test call shows the model and its eval score if known.
5. **Key backup.** Forced (PLAN §11, §14). Download or copy the key, then confirm by re-typing a fragment [I]. It can't be skipped.
6. **Done.** Links to the dashboard, "write your first post" and "connect an AI client over MCP" ([mcp-tokens.md](mcp-tokens.md)), plus a backups reminder (nightly `pg_dump` + restic).

## States

| State | What the user sees / can do |
|---|---|
| Fresh, consistent data root | The wizard starts at step 1. |
| **Interlock tripped** | The wizard does **not** run. A full-page error (served by `cms` refusing to initialise) explains which condition tripped: one store is empty while another is populated; `install_id` markers don't match; or the data root isn't a mount. It points to the persistence runbook ([../ops/persistence.md](../ops/persistence.md)) and has no "continue anyway" button (PLAN §14). |
| Already installed | The wizard URL redirects to login. |
| Interrupted mid-wizard | Re-entering resumes at the first incomplete step. The admin account isn't created twice [I]. |
| AI step skipped | Done screen: "AI is off. You can add a provider in Settings." |
| AI test call fails | Inline error (auth, network, model not found). The user can save anyway or skip. |
| Key not confirmed | Continue is disabled. |
| Low memory host (< 4 GB) [I] | AI step note: "AI builds need about 4 GB. Lite mode recommended." (PLAN §14 footprint). |

## Edge cases

- **Wizard exposed on a public IP before an admin exists.** Require a one-time setup token printed by `cms init` to the console [I] so a stranger can't claim the install.
- **Domain entered doesn't match the request host.** Warn, and offer the domain change flow later (M1).
- **Reverse proxy TLS** is optional (Caddy, or `cms` serving TLS itself). Show the detected scheme.
- **Rebuilding the container during the wizard** must not lose completed steps, because state is in the DB and the data root (rebuild-survival rules).
- **Local model endpoint** on `localhost` inside Docker needs the host address. Show a hint [I].

## Accessibility notes (WCAG 2.2 AA)

- **Stepper:** an `ol` with `aria-current="step"`. The optional step is labelled "(optional)" in text.
- **Forms:** visible labels, `autocomplete` attributes (`email`, `new-password`; 1.3.5), and errors linked with `aria-describedby` and summarised at the top on submit.
- **Password:** paste is allowed, and [Show] toggles visibility with a pressed state. No cognitive tests (3.3.8).
- **Key confirmation:** re-typing a fragment is a transcription task, not a memory test [I]. The full key is copyable and downloadable, and its text is in a monospace font with sufficient contrast.
- **The interlock error page** is plain HTML with a clear `h1` and works without JS.
- **Live region** announces the AI test-call result.
- **Target size ≥ 24 px. Reduced motion respected. Reflow at 320 px.**
