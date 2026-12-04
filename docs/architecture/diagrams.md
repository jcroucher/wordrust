# Architecture diagrams

Mermaid diagrams for the architecture in [`../PLAN.md`](../PLAN.md). The prose lives in [`overview.md`](overview.md). Every diagram here is checked with `npx @mermaid-js/mermaid-cli` (PLAN §19 step 4).

Evidence tags follow the plan: **[V]** verified, **[S]** secondary source, **[I]** inference. A diagram only draws what the plan says. Where a diagram has to commit to a detail the plan leaves open, the explanation tags it [I].

Contents:

- [(a) Components and trust boundaries](#a-components-and-trust-boundaries)
- [(b) Docker Compose deployment topology](#b-docker-compose-deployment-topology)
- [(c) Request/render data flow with caching tiers](#c-requestrender-data-flow-with-caching-tiers)
- [(d) AI change lifecycle](#d-ai-change-lifecycle)
- [(e) Deployer and release state machine](#e-deployer-and-release-state-machine)
- [(f) MCP auth and tool-call flow](#f-mcp-auth-and-tool-call-flow)
- [(g) WordPress site migration pipeline](#g-wordpress-site-migration-pipeline)
- [(h) Plugin conversion pipeline](#h-plugin-conversion-pipeline)

---

## (a) Components and trust boundaries

Source: PLAN §11 "Trust boundaries", §14 "Compose services", C14.

The numbered edge labels (TB1–TB7) match the seven trust boundaries in PLAN §11. Each subgraph is a trust zone:

- **Untrusted:** the internet, MCP clients, the LLM provider.
- **Production:** the `cms` host process and its Wasmtime guests. Guests are a zone of their own *inside* the process. They can reach the host only through the WIT imports their manifest declares (TB2).
- **Build:** `builder`, which holds the site repo read-write but never executes repo code.
- **Untrusted execution:** `sandbox`, which runs everything unvalidated (`build.rs`, proc-macros, tests, Playground). It has no secrets and talks only to the preview database and the egress proxy.

`cms` and `builder` talk only through the job queue in Postgres (TB3). `cms` has no repo write access and no Docker socket.

```mermaid
flowchart LR
  subgraph untrusted["Untrusted"]
    internet["Internet / browsers"]
    mcpc["MCP clients<br/>Claude Code, Cursor, VS Code"]
    llm["LLM provider<br/>Anthropic / OpenAI-compatible"]
  end

  subgraph edge["Edge"]
    proxy["proxy<br/>Caddy: TLS, strangler rules"]
  end

  subgraph prod["Production zone"]
    subgraph cmsproc["cms process (Rust)"]
      host["Host: router, auth, object engine,<br/>render, REST, MCP, jobs, deployer"]
      subgraph guests["Wasmtime guests"]
        mod1["module A (.wasm)"]
        mod2["module B (.wasm)"]
      end
    end
    pg[("postgres<br/>production DB + job queue")]
  end

  subgraph build["Build zone"]
    builder["builder<br/>agent loop, git2<br/>owns /data/site rw"]
  end

  subgraph sbx["Untrusted execution zone"]
    sandbox["sandbox<br/>cargo, test-host, Playwright,<br/>k6/oha, Playground"]
    pgp[("preview DBs")]
  end

  egress["egress<br/>allow-list proxy"]

  internet -->|"TB1"| proxy --> host
  mcpc -->|"TB7: /mcp with PAT, later OAuth"| proxy
  host <-->|"TB2: declared WIT imports only"| guests
  host <-->|"data + TB3 job queue"| pg
  builder <-->|"TB3"| pg
  builder -->|"TB4: sandbox jobs, no secrets"| sandbox
  sandbox --> pgp
  builder -->|"TB6"| egress
  host -->|"TB5: http-egress"| egress
  sandbox -->|"TB5: crate mirror only"| egress
  egress -->|"TB5"| internet
  egress -->|"TB6"| llm
```

Notes:

- Whether builder → LLM traffic passes through `egress` is drawn as yes, because PLAN §11 says "Everything → egress proxy → internet" [I on the exact routing].
- Crates reach the sandbox only from the allow-listed mirror (PLAN §10.2). The diagram routes that through `egress`; whether the mirror is a separate service is open [I].

---

## (b) Docker Compose deployment topology

Source: PLAN §14 "Compose services" and "State and persistence", ADR-013. Operational detail: [`../ops/docker.md`](../ops/docker.md), [`../ops/persistence.md`](../ops/persistence.md).

Six services on one node. Every container runs read-only with `tmpfs` for `/tmp`, and all state lives in one bind-mounted data root (`./data/`). The arrows from services to the data-root folders show which service mounts which path. The read-write and read-only split per service is [I]: the plan fixes only that `builder` owns `data/site` read-write, that `.cwasm` is host-only, and that `data/secrets` is 0600.

```mermaid
flowchart TB
  subgraph host["Docker host"]
    subgraph netpub["public network"]
      proxy["proxy (Caddy)<br/>:80 / :443"]
      cms["cms<br/>--role web / jobs"]
    end
    subgraph netint["internal network"]
      pg[("postgres<br/>major version pinned")]
      builder["builder"]
      egress["egress"]
    end
    subgraph netsbx["sandbox network"]
      sandbox["sandbox<br/>no secrets"]
      pgprev[("preview DBs<br/>ephemeral")]
    end

    subgraph data["./data/ (bind mount, not a named volume)"]
      dpg["postgres/"]
      dup["uploads/<br/>originals/ variants/ .incoming/"]
      dsite["site/<br/>Git repo + .worktrees/"]
      drel["releases/&lt;sha&gt;/"]
      dcache["cache/<br/>cwasm/ crates/ target/"]
      dsec["secrets/ (0600)"]
      dbak["backups/"]
    end
  end

  proxy --> cms
  cms --> pg
  builder --> pg
  builder --> sandbox
  sandbox --> pgprev
  sandbox --> egress
  cms --> egress
  builder --> egress

  pg -.-> dpg
  cms -.-> dup
  cms -.-> drel
  cms -.-> dcache
  cms -.-> dsec
  cms -.-> dbak
  builder -.-> dsite
  builder -.-> drel
  sandbox -.-> dcache
```

Notes:

- The plan says the sandbox network is limited to `pg-preview` and `egress`, while the services table lists one `postgres` for "production and preview databases". The diagram shows preview DBs as their own ephemeral store on the sandbox network [I]. See [`../ops/docker.md`](../ops/docker.md).
- `sandbox` mounting `data/cache/{crates,target}` follows from the warm per-site `target/` directory in PLAN §10.2 [I]. It must never mount `cache/cwasm`.

---

## (c) Request/render data flow with caching tiers

Source: PLAN §7 "Request path" and "Caching tiers". Detail: [`../performance.md`](../performance.md).

A request falls through four cache tiers. Each tier is tagged by object and type, and invalidated by Postgres `LISTEN/NOTIFY` (or Valkey pub/sub when multi-node). Anonymous traffic usually ends at the full-page cache. A logged-in page skips that tier but reuses the `public` fragments and renders only the `per-role`, `per-user` or `none` sections.

```mermaid
flowchart TD
  req["HTTP request"] --> axum["tokio / axum"]
  axum --> route["Route lookup<br/>compiled radix trie from routes table"]
  route --> mw["render.page.before<br/>route middleware: redirects, headers, cache tags"]
  mw --> auth["Auth + session (cached)"]
  auth --> anon{"Anonymous?"}
  anon -->|"yes"| fpc{"T1 full-page cache hit?<br/>moka / Valkey"}
  fpc -->|"hit"| resp
  fpc -->|"miss or stale"| plan
  anon -->|"no"| plan["Query planner<br/>declared queries batched into 1-2 round-trips"]
  plan --> qc{"T4 query result cache hit?"}
  qc -->|"miss"| db[("Postgres<br/>prepared statements")]
  db --> sections
  qc -->|"hit"| sections["Section render loop"]
  sections --> frag{"T2 fragment cache hit?<br/>public / per-role / per-user"}
  frag -->|"hit"| assemble
  frag -->|"miss"| tpl["minijinja template<br/>compiled per release, fuel-limited"]
  tpl --> filt["Filters in Wasmtime<br/>10 ms deadline"]
  filt --> rt{"T3 rich-text HTML cache hit?<br/>per field + version"}
  rt -->|"miss"| rich["cms-richtext<br/>Tiptap JSON to HTML"]
  rich --> assemble
  rt -->|"hit"| assemble["Assemble page"]
  assemble --> resp["Response<br/>ETag, Cache-Control, Surrogate-Key"]

  notify(["LISTEN / NOTIFY<br/>tag invalidation"]) -.-> fpc
  notify -.-> qc
  notify -.-> frag
  notify -.-> rt
  notify -.-> route
```

Notes:

- On a stale full-page entry, the plan says stale-while-revalidate: the stale copy is served and re-rendered in the background. The diagram simplifies this to "miss or stale".
- Where `render.page.before` sits relative to auth is [I]. The plan lists the request path as route → auth → planning → render without placing the middleware.
- The rich-text cache sits inside section rendering because rich text appears only in section settings and `richtext` fields (ADR-005).

---

## (d) AI change lifecycle

Source: PLAN §10.1, §10.2, §10.7, §11 "Releases". Detail: `../ai-agent.md`, [`../ops/releases.md`](../ops/releases.md).

The two human gates are **approve plan** and **approve + deploy with step-up**. Only the second one mints an approval token. The builder can't mint one, so a compromised builder can't self-approve. The deployer checks the token and the artifact hash before it does anything.

```mermaid
sequenceDiagram
  autonumber
  actor U as Site owner
  participant A as cms admin + AI panel
  participant B as builder (agent loop)
  participant L as LLM provider
  participant S as sandbox
  participant P as preview DB
  participant D as deployer (in cms)

  U->>A: chat request
  A->>B: create change request (job queue)
  B->>L: intake, up to 3 focused questions
  B-->>U: questions via AI panel
  U-->>B: answers
  B->>L: context build + PLAN
  B-->>A: plan with impact, files, schema diff, capabilities, cost
  U->>A: Approve plan
  A->>B: plan approved
  B->>B: worktree cr/id
  B->>P: preview DB with schema + synthetic seed
  loop implement, at most 8 iterations
    B->>L: next edit
    B->>B: repo.edit in worktree
    B->>S: sandbox job - check, clippy, native tests, wasm build, integration tests
    S-->>B: results
  end
  B->>S: checks gate - clippy, tests, contracts, migration dry-run, deny/audit, gitleaks, axe, perf budget
  S-->>B: gate report
  B-->>A: preview URL, plain-language diff, test and perf report, migration class, capability diff
  U->>A: Approve and deploy
  A->>U: step-up re-auth
  U-->>A: credentials
  A->>A: mint approval token bound to commit + artifact hash
  A->>B: approval token
  B->>B: merge commit with trailers Change-Request, Agent, Model, Tests
  B->>D: release request with token
  D->>D: verify token + hash, migrate, compile, shadow checks, swap
  D-->>A: release live
  D->>D: monitor 10 min
  alt health or error-rate regression
    D->>D: auto-rollback of the code pointer
    D-->>A: rolled back, data not rolled back
  end
```

Notes:

- The plan says MCP can create change requests (C11). An MCP-originated change enters at step 2 in the same way. Approval still comes only from a human admin session.
- Who builds the release artifact (builder or a sandbox job) and writes `data/releases/<sha>/` isn't stated in the plan. The diagram has the builder hand the release to the deployer [I].

---

## (e) Deployer and release state machine

Source: PLAN §14 "Releases" and "Core upgrades", §6.3 "Mechanics", §10.1, ADR-009. Detail: [`../ops/releases.md`](../ops/releases.md).

A release moves from verified to active through the eight deployer steps in PLAN §14. Steps 2–5 are journalled in `migration_runs`. If `cms` crashes, the deployer resumes or rolls back a half-applied release at startup, and **never activates an incomplete one** (§6.3). Migrations are expand-only, so a rollback only moves the code pointer. The schema stays where it is.

```mermaid
stateDiagram-v2
  [*] --> Requested
  Requested --> Verifying
  Verifying --> Rejected : bad token or hash mismatch
  Verifying --> Migrating : token and hash OK
  Migrating --> Compiling : expand migrations applied
  Migrating --> Failed : migration error
  Compiling --> ShadowCheck : InstancePre built
  Compiling --> Failed : compile or link error
  ShadowCheck --> Swapping : smoke and health pass
  ShadowCheck --> Failed : checks fail
  Swapping --> Active : pointer swapped in DB tx, ArcSwap via NOTIFY
  Active --> Monitoring
  Monitoring --> Stable : 10 min clean
  Monitoring --> AutoRollback : health or error-rate regression
  AutoRollback --> RolledBack : pointer back to previous release
  Stable --> Superseded : newer release active
  Superseded --> Retired : outside rollback window
  Superseded --> Swapping : manual roll back
  Failed --> [*]
  Rejected --> [*]
  RolledBack --> [*]
  Retired --> [*]

  state "Crash recovery at startup" as Recovery
  Migrating --> Recovery : process crash
  Compiling --> Recovery : process crash
  ShadowCheck --> Recovery : process crash
  Recovery --> Migrating : resume from journal
  Recovery --> Failed : roll back half-applied steps
```

Notes:

- "Superseded" covers both N-1, which stays loaded so jobs and events recorded against it can still run, and older releases inside the rollback window. Unloading N-1 once no job references it is [I].
- A failed release never touches the active pointer, so the previous release keeps serving throughout.
- "Roll back half-applied steps" means the release is abandoned. Applied expand migrations are additive and stay in place (§6.3). Code rollback never needs DB rollback.
- A crash during `Swapping` is safe because the swap is one DB transaction. On restart, every node loads whatever the pointer says [I].

---

## (f) MCP auth and tool-call flow

Source: ADR-010, PLAN §7 "Scale-out", §10 C11, §11, M4 definition of done, [`../research/mcp.md`](../research/mcp.md).

Stage 1 (MVP) uses scoped PATs. Stage 2 (M4) adds an OAuth 2.1 authorization server behind an `AuthorizationServer` trait. In both stages, `cms` acts as the resource server and validates tokens itself, because rmcp's built-in OAuth support is client-side only [V]. Tools come from the command and query registry, filtered by the caller's scopes. Destructive tools need an MRTR confirmation (`resultType: "input_required"`). No tool can approve or deploy.

```mermaid
sequenceDiagram
  autonumber
  participant C as MCP client
  participant M as cms /mcp (rmcp)
  participant AS as OAuth AS (oauth-as or Hydra)
  participant R as registry + permissions
  participant DB as Postgres (audit_log)

  rect rgb(235, 242, 250)
  note over C,M: Stage 1 - PAT (MVP)
  C->>M: request with Authorization Bearer PAT
  M->>DB: look up mcp_tokens (hash, scopes, expiry)
  DB-->>M: token valid, scopes = editor
  end

  rect rgb(240, 248, 236)
  note over C,AS: Stage 2 - OAuth 2.1 (M4)
  C->>M: request without a token
  M-->>C: 401 + WWW-Authenticate pointing to protected resource metadata
  C->>M: GET /.well-known/oauth-protected-resource (RFC 9728)
  M-->>C: authorization server + resource id
  C->>AS: authorize with PKCE S256, resource (RFC 8707), CIMD client id or DCR fallback
  AS-->>C: code + iss (RFC 9207)
  C->>AS: token exchange
  AS-->>C: access token for this resource
  C->>M: request with Bearer access token
  M->>M: validate issuer, audience, expiry, scopes
  end

  C->>M: tools/list
  M->>R: tools for granted scopes
  R-->>M: annotated tools
  M-->>C: tool list with ttlMs + cacheScope

  C->>M: tools/call content.publish
  M->>R: permission check
  M->>DB: audit entry
  M-->>C: structuredContent + text JSON

  C->>M: tools/call destructive tool
  M-->>C: resultType input_required + inputRequests + requestState
  C->>C: user confirms in client
  C->>M: retry with inputResponses + requestState
  M->>R: re-check permission
  M->>DB: audit entry
  M-->>C: result

  C->>M: tools/call to approve or deploy
  M-->>C: not exposed - approval needs a human admin session with step-up
```

Notes:

- Rate limits apply to every call (ADR-010, M4). They are not drawn.
- Clients on the 2025-11-25 protocol, such as Cursor, use the `initialize` handshake and a session. That path is stateful and needs sticky sessions in a multi-node deployment (PLAN §7).
- Whether 2026-07-28 deprecates DCR in favour of CIMD is re-verified in spike S5 (ADR-010).

---

## (g) WordPress site migration pipeline

Source: PLAN §12.1, §13 "Migration wizard". Detail: `../migration/site.md`.

The wizard steps (Source → Inventory → Mapping → Dry run → Report → Cutover) are the six stages below. Everything up to the report runs against a staging DB, so the live site is untouched until cutover. Cut-back is a DNS revert, and `legacy.<domain>` stays up.

```mermaid
flowchart LR
  subgraph src["Source"]
    wxr["WXR export"]
    rest["REST + app password"]
    dump["DB dump + uploads"]
    live["live install, with permission"]
  end

  src --> inv["Inventory<br/>types, plugins, media, users, URLs"]
  inv --> map["Mapping plan<br/>CPT to type, meta to field,<br/>plugin data to T0 importer<br/>(editable in the UI)"]
  map --> dry["Dry run into staging DB"]

  subgraph xf["Transforms"]
    blocks["blocks to sections / AST<br/>unknown to legacy-html"]
    sc["shortcodes to mappers, or flagged"]
    wpa["wpautop normalise"]
    urls["URL rewrite (lol_html)"]
    ids["ID remap"]
  end
  dry --> xf
  xf --> media["Media: fetch, dedupe, variants"]
  dry --> users["Users: verify wp / P / 2y hashes,<br/>rehash to argon2id on login,<br/>else opt-in reset email"]
  media --> parity
  users --> parity
  parity["Parity tests old vs new<br/>status, title, canonical, meta, h1, links,<br/>images, redirects, forms, axe, Lighthouse,<br/>optional visual diff"]
  parity --> report["Per-URL report<br/>every unsupported block / shortcode listed"]
  report --> ok{"Acceptance criteria met?"}
  ok -->|"no"| map
  ok -->|"yes"| cut["Cutover<br/>delta import, DNS switch"]
  cut --> strang["Strangler: unmigrated paths<br/>proxied to legacy.domain"]
  cut -.->|"cut-back"| dns["DNS revert"]
```

Notes:

- The loop from the report back to mapping is [I]. The plan's wizard is linear, but the mapping plan is UI-editable and dry runs are repeatable.
- Acceptance criteria for a basic editorial site (PLAN §12.1): 100% of published posts, pages and attachments imported, 100% of URLs return 200 or 301, titles and meta descriptions match, 0 broken internal links.
- PHP-serialized meta is decoded with the vendored safe unserializer (scalars, arrays, stdClass only).

---

## (h) Plugin conversion pipeline

Source: PLAN §12.4, §13 "Plugin converter", ADR-006, ADR-007, [`../research/licensing.md`](../research/licensing.md). Detail: `../migration/plugins.md`.

The licensing gate comes before anything reads the source. GPL plugins get a source-informed conversion, and the output is GPL-2.0-or-later. Unknown or proprietary plugins go through a spec-only clean room (agent A writes a spec, agent B implements without the source), or are declined. The Playground oracle runs the real plugin inside the sandbox with no egress and records goldens. The generated module has to pass those goldens before it becomes an ordinary change request.

```mermaid
flowchart TD
  up["Upload plugin zip<br/>zip-slip + size limits"] --> lic["Detect licence"]
  lic --> attest{"User attests rights?"}
  attest -->|"no"| decline["Decline"]
  attest -->|"yes"| kind{"Licence"}
  kind -->|"GPL"| srcconv["Source-informed conversion<br/>output GPL-2.0-or-later + attribution"]
  kind -->|"unknown / proprietary"| mode{"Spec-only mode chosen?"}
  mode -->|"no"| decline
  mode -->|"yes"| specA["Agent A: spec from docs<br/>+ black-box oracle behaviour"]
  specA --> specB["Agent B: implements from spec<br/>no source access, logs retained"]

  lic --> tier{"Tier"}
  tier -->|"T0 data"| t0["Deterministic native importer<br/>ACF, CPT UI, Yoast, Redirection, CF7"]
  tier -->|"T3 complex"| t3["Native first-party module<br/>+ data importer"]
  tier -->|"T1 / T2"| attest

  subgraph oracle["Oracle in sandbox, no egress"]
    bp["Playground CLI + Blueprint fixture"]
    rec["Record goldens: HTTP responses,<br/>DB diffs, emails, cron effects"]
    bp --> rec
  end

  srcconv --> gen["Generated WASM module<br/>trademarks stripped,<br/>no licence-check reimplementation"]
  specB --> gen
  rec --> golden{"Goldens pass?<br/>T1 at least 95%, T2 at least 80%"}
  gen --> golden
  golden -->|"no"| gen
  golden -->|"yes"| report["Goldens report + gaps"]
  report --> cr["Change request<br/>normal checks gate + approval"]
```

Notes:

- Placing tier routing alongside the licensing gate is [I]. The plan specifies both, but not their order. T0 importers read plugin *data*, not plugin code. The plan doesn't say whether they need the rights attestation.
- In spec-only mode, agent A's black-box behaviour comes from the same oracle recordings (see licensing research, item c).
- Converted GPL modules live in the user's site repo and are never bundled into core (ADR-007).
