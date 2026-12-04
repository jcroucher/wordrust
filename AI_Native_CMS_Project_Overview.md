# AI-Native CMS — Project Overview and Development Planning Brief

**Status:** Concept / architecture discovery  
**Purpose:** Provide this document to Claude to research the ecosystem and produce a complete, evidence-based development plan.  
**Working name:** TBD  
**License goal:** Open source, free to self-host and run anywhere; recommend an appropriate license after reviewing dependencies and WordPress interoperability.

## 1. Vision

Build an **open-source, self-hosted, AI-native CMS and application platform**. It should initially offer the familiar core capabilities of WordPress, but every installation should be independently extensible and modifiable through natural-language conversation.

A nontechnical site owner should be able to say:

> “Now I want a shop on this website. It needs products, variants, stock, checkout, payment processing and order emails.”

The built-in AI development agent should inspect the existing application, clarify important requirements, plan the change, generate or modify real source code (including plugins/modules, schemas, APIs and UI), test it, commit it to Git, deploy it safely, and explain what changed. The new functionality must continue working without the AI running.

This is **not** merely an AI page builder, a WordPress plugin, or a prompt-to-website generator. It is a continuously evolvable application, with an AI software engineer embedded into its administration experience.

### Non-negotiable principles

1. **Every customer owns their own codebase, database, assets and deployment.** No requirement to use a vendor-operated service.
2. **Open source and free to run anywhere.** Docker-based self-hosting must be first-class. Support bring-your-own AI provider and investigate local models.
3. **Real, inspectable, portable source code.** Avoid a proprietary configuration-only application format.
4. **AI changes must be versioned, testable, reviewable and reversible.** The platform should not silently mutate production code.
5. **The platform remains functional when AI services are offline.** AI is a development capability, not a runtime dependency for ordinary site features.
6. **WordPress is the initial feature and migration reference, not an architectural template to copy blindly.** Improve its data model, extension model, performance, maintainability and security.
7. **Security by design.** Generated code, imported code and AI tool actions are untrusted until appropriately validated.

## 2. Required research before architecture decisions

Claude must investigate the **current WordPress source code**, not rely solely on conceptual summaries. Use the official WordPress GitHub mirror / source repositories, developer documentation and relevant official plugin/theme specifications. Record repository URLs, versions/commits reviewed, licensing, citations and findings.

Specifically inspect:

- Bootstrap and request lifecycle; plugin and theme loading.
- `add_action`, `do_action`, `add_filter`, `apply_filters`, callback priorities, ordering, globals and integration pain points.
- Posts, pages, custom post types, taxonomies, metadata, options, users, roles and capabilities.
- Block editor, block themes, templates, patterns, theme configuration, menus, widgets and assets.
- REST API, cron/background jobs, media library and uploads.
- Plugin activation, upgrades, migrations, dependency management and uninstall.
- Authentication, password resets, sessions, security and multisite considerations.
- Export/import formats, WP-CLI, permalink rules and common migration edge cases.
- WooCommerce as an important example of a complex WordPress plugin and commerce migration target.

**Research deliverable:** A WordPress capability map showing (a) what to match for initial parity, (b) what to redesign, (c) what to defer and (d) what compatibility layers or migration tooling would be needed.

Also review existing AI coding agents, open-source AI app builders, headless CMSs, extensible frameworks, WASM runtimes and MCP implementations. Identify where this project is genuinely differentiated and where established components can be reused.

## 3. Core CMS capabilities (initial WordPress-like base)

Provide an immediately useful CMS before any AI-generated custom features:

- Install/setup wizard, site settings, domains, URLs, navigation and SEO fundamentals.
- User registration/login where enabled, administration, user profiles, roles, capabilities, sessions, email verification where applicable, password resets and optional MFA.
- Pages, blog posts, drafts, publishing, scheduling, revisions, previews and trash/restore.
- Media library, uploads, image handling, alt text and access control.
- Rich content/block editing and reusable content components.
- Menus/navigation, categories/tags, search, slugs, redirects and permalink management.
- Themes, layouts, templates, global styles and responsive design.
- Plugin/module management, settings, health/status, logs, backups and updates.
- Public website rendering and an accessible, responsive administration UI.
- Import/export, APIs, internationalisation/localisation and accessibility.

### 3.1 A typed object/content model, not “everything is a post”

Investigate a flexible **Object** model with explicit types and schemas. Examples: `Page`, `Article`, `Product`, `Customer`, `Booking`, `Order`, `Event`, and arbitrary custom types.

Design for:

- Strongly defined fields, relationships, validation, indexes and permissions.
- Versioning/revisions, publication state and lifecycle events where appropriate.
- Custom types generated and evolved by AI.
- Query APIs, pagination, search and filtering.
- A clear distinction between editorial content, business records and application/system configuration.
- A migration strategy when schemas change over time.

Do not assume a single generic objects table is optimal. Compare relational tables, JSON/document fields, hybrid models and generated per-type tables, with migration, indexing, portability and performance trade-offs.

## 4. Extensibility and a better hook/event system

WordPress-style integrations are essential, but its loosely structured hooks, implicit context and priority-dependent behaviour should not be replicated unquestioningly.

Design a **typed, discoverable, namespaced extension contract** with:

- Explicit events versus filters/transformations versus commands versus queries.
- Typed payloads and versioned contracts, schemas and validation.
- Declared permissions/capabilities, dependencies and lifecycle phases.
- Deterministic ordering, dependency resolution and conflict detection.
- Clear error handling, observability, tracing and debugging.
- Async jobs where appropriate, with retries and idempotency.
- An extension registry/documentation that AI agents can inspect.
- Stable public APIs and an explicit deprecation/versioning policy.

Example concepts: `content.article.published`, `commerce.order.created`, `user.registered`, `render.page.before`, `navigation.items.transform`.

Research whether a WordPress hook-name compatibility mapping is practical for plugin conversion. Include examples showing how common WordPress hooks would map to the proposed API. Explicitly define which hooks cannot be mapped faithfully and why.

## 5. WordPress plugin conversion through AI

Users should be able to provide a WordPress plugin package/repository or identify an installed plugin and request:

> “Convert this WordPress plugin to a native module for my site.”

The goal is **AI-assisted reimplementation of the plugin's functionality**, not necessarily binary or source-level compatibility. The conversion workflow should:

1. Inspect the plugin source, declared dependencies, database usage, hooks, shortcodes, blocks, settings, admin screens, assets, APIs and licensing.
2. Produce a functionality/specification inventory and migration plan.
3. Identify external services, paid-license checks, secrets, unsupported behaviour and compatibility gaps.
4. Map its data model and integration points to native objects and extension contracts.
5. Generate new native module code and tests in a sandbox.
6. Import/migrate existing settings and data where feasible.
7. Compare outputs/behaviour against a reference WordPress installation using fixtures and integration tests.
8. Request user review and approval before production deployment.
9. Produce a conversion report: complete, partial, unsupported features, risks and manual steps.

Investigate **licensing and intellectual-property constraints** carefully. Respect GPL obligations where applicable; do not assume all premium plugins, proprietary assets, external APIs or licensed services can legally be copied or redistributed. Require appropriate rights/permission for source-based conversions. Distinguish functional reimplementation from copying protected implementation or assets.

**Important:** Do not promise arbitrary plugin conversion with 100% compatibility. Establish compatibility tiers and a measurable acceptance test suite, including simple, medium and complex representative plugins. WooCommerce should be treated as a substantial separate milestone, not a trivial conversion.

## 6. Investigate an optional PHP / WordPress compatibility runtime

Research whether a PHP runtime or sidecar would materially improve migration and plugin adoption. Compare at least:

- **A. No PHP runtime:** native modules only, with AI-assisted plugin conversion.
- **B. PHP compatibility sidecar:** PHP-FPM or another isolated PHP execution environment, with a carefully scoped WordPress API shim/bridge.
- **C. WordPress itself as a transitional sidecar:** execute legacy plugins in a genuine WordPress environment and bridge events/data while migrating features.
- **D. Any credible embedded PHP/WASM alternative**, if mature enough to justify evaluation.

Assess implementation cost, security boundaries, lifecycle management, data consistency, hook fidelity, performance, maintenance burden, licensing and how much of WordPress would have to be emulated.

Provide a **clear recommendation** for MVP versus long-term compatibility. A compatibility runtime must not become a requirement for native installations unless strongly justified.

## 7. Built-in AI developer chat and autonomous changes

The administration UI must include a persistent AI development chat that understands the site's actual code, schema, modules, theme, history, dependencies and user permissions.

Example requests:

- “Add an online shop with Stripe checkout.”
- “Create a booking system with availability and reminder emails.”
- “Add a field to customer profiles and show it on the admin screen.”
- “Change the checkout so trade customers can pay by invoice.”
- “Make the homepage look more like this reference site.”
- “Why did orders stop sending emails? Diagnose and propose a fix.”

### Required AI change lifecycle

1. Understand the request and ask focused questions only when necessary.
2. Inspect the repository, schema, tests, runtime logs and relevant platform contracts.
3. Present a change plan, expected impacts, permissions and cost/effort estimate when feasible.
4. Create an isolated Git branch/worktree and disposable development environment.
5. Generate or edit native modules, themes, schemas, UI, APIs, tests and documentation.
6. Run formatters, type checks, unit/integration tests, security checks and build/preview.
7. Show a human-readable diff, preview, test results and proposed migrations.
8. Require explicit approval for sensitive operations and production deployment.
9. Commit changes with meaningful messages and metadata tying them to the chat/request.
10. Deploy via a safe release mechanism with health checks, audit logs and rollback.

The agent must be able to create its **own plugins/modules**, and modify application code when necessary. Changes to the protected platform core should be exceptional, governed and preferably upstreamed rather than casually patched in each customer installation.

Design for long-term maintenance: repository-aware context retrieval, architecture manifests, agent instructions, module contracts, dependency graphs, generated tests, decisions/ADRs and drift detection. Avoid assuming the entire project can fit in an AI context window.

AI provider integration should be modular (e.g., Claude, OpenAI and compatible/local providers). API keys and secrets must be handled securely; users should understand AI costs and data exposure. Treat repository files, imported plugins, webpages and tool output as **untrusted prompt-injection surfaces**.

## 8. Themes, design import and editing

### 8.1 Theme support

- Native themes with reusable components, layouts, templates, responsive styling and design tokens.
- Import and convert WordPress themes, including investigation of classic PHP themes versus modern block themes.
- Preserve as much content, structure, branding and layout as reasonably possible, with an explicit compatibility report.
- Separate theme/presentation concerns from content and business logic.

### 8.2 Website-as-design-reference

Users can provide a URL and say, “I like this website; make mine look similar.” The system should inspect publicly accessible layout/style patterns, propose a design, and generate an original implementation.

Require safeguards around copyright, trademarks, licensed imagery, terms of access, login-protected content and impersonation. Do not assume permission to clone another site's assets or identity. Ask the user to supply rights-cleared assets when necessary.

### 8.3 Two editing modes

- **Chat editing:** “Make the header smaller, move the menu right and use a warmer colour palette.”
- **Visual editing:** select an element in a preview and adjust spacing, colours, typography, layout, visibility and responsive behaviour directly.

Changes from both modes must update the same durable, version-controlled source/design model; visual edits should not be lost the next time AI regenerates a component. Support draft preview, responsive breakpoints and undo/redo.

## 9. MCP endpoints and external AI administration

Expose a secure, standards-compliant **Model Context Protocol (MCP) server** so authorised external AI clients (Claude, ChatGPT and others that support MCP) can discover and administer the site.

Possible tools/resources:

- List/read/search/create/update/publish content.
- Inspect object types and schemas.
- Manage media, menus, themes and modules within permissions.
- View site health, deployment status, logs and change history.
- Propose development changes and inspect previews/diffs.
- Trigger authorised builds/deployments only after required approvals.

Implement strong authentication/authorisation, scoped tokens or OAuth where appropriate, least-privilege roles, confirmation for destructive actions, rate limiting and audit trails. MCP must never automatically grant arbitrary shell access or unrestricted code execution to a connected client.

Research the current MCP specification, transport/auth requirements, tool annotations and client compatibility before selecting an implementation.

## 10. Technology and runtime evaluation

**Rust is a candidate for the stable core, not a predetermined requirement.** Research and compare:

1. Rust core with an embedded/sandboxed JavaScript or TypeScript runtime for AI-editable modules.
2. Rust core with WebAssembly modules (including compilation/reload considerations).
3. A TypeScript-first implementation (Node/Bun/Deno) with Vue for administration.
4. A PHP/Laravel-based implementation, especially considering WordPress migration and existing PHP ecosystem knowledge.
5. Any well-justified hybrid architecture.

Evaluate: implementation complexity, cold start, memory, self-hosting footprint, developer experience, AI code-generation reliability, module isolation, security, upgrades, portability, rebuild/restart behaviour and long-term maintenance.

**Key question:** What can the AI modify and reload without rebuilding the platform? Rust code changes require recompilation; interpreted JavaScript can often reload without rebuilding the Rust core, though TypeScript may require transpilation/bundling. WebAssembly modules can be independently compiled and loaded. Make these operational details explicit.

Provide a recommended stack with reasons, plus at least one rejected alternative. Avoid introducing multiple languages/runtimes unless the benefits justify the complexity.

## 11. Docker, hosting, Git and self-management

The platform must be straightforward to deploy on a developer laptop, a VPS, a NAS or standard cloud infrastructure.

### Docker/self-hosting

- Provide a supported Docker Compose deployment with persistent volumes, environment/secrets configuration and documented backups.
- Separate the public web runtime from the privileged AI build/deployment worker.
- Run AI-generated code in isolated environments with restricted permissions, resources, networking and filesystem access.
- Define how to build and atomically switch releases, restart services and recover after failure.
- Never rely on a web request process casually overwriting its own running executable/container.
- Investigate deployment without downtime, health checks, database migration safety and rollback compatibility.
- Document single-node MVP operation and future scaling to multiple nodes.

### Git built into the product

- Every installation has its own Git repository (or clearly defined repository structure).
- All AI and visual edits produce meaningful diffs, commits and change history.
- Show commit messages, explanations, originating chat/request, test results, author/agent attribution and deployment status in the admin UI.
- Use branches/worktrees for proposed changes; support preview, approval, merge, revert and rollback.
- Allow optional remote Git hosting without requiring it.
- Clearly distinguish **code rollback** from **database/data rollback**; a Git revert does not reverse a production database migration or undo user data changes.
- Preserve audit history and prevent secrets, user data and uploads from accidentally entering Git.

## 12. WordPress site conversion and migration

The end-to-end product must ultimately allow a user to **convert a real WordPress site to run natively on this system**.

Design a migration assistant that can ingest WordPress exports, API data, database dumps and/or a source installation (with user permission), then:

1. Inventory WordPress version, content, users, custom post types, taxonomies, metadata, media, plugins, themes, settings and integrations.
2. Map content to native object types and preserve relationships.
3. Import media, users and relevant permissions; require safe password/account migration or reset flows where hashes cannot be reused securely.
4. Rebuild theme/layout and convert selected plugins or identify alternatives.
5. Preserve URLs, slugs, redirects, metadata and SEO-critical behaviour where possible.
6. Test content parity, forms, navigation, integrations, accessibility and performance.
7. Offer preview/staging, migration reports, dry runs and a cutover plan.
8. Provide a rollback/cutback plan for the original WordPress site.

Define measurable migration acceptance criteria and unsupported cases. **“Any WordPress site converts perfectly” is not a credible MVP promise.** Plan progressively: basic editorial site → block/theme support → custom post types → representative plugins → complex e-commerce sites.

## 13. Security, governance and reliability

Include a formal threat model for:

- AI-generated insecure code and supply-chain dependencies.
- Prompt injection via webpages, imported source, content and MCP clients.
- Credential leakage and accidental data exfiltration to model providers.
- Arbitrary code execution, privilege escalation and container escapes.
- Malicious plugins/themes and vulnerable PHP compatibility code.
- Destructive schema changes, migrations, backups and recovery.
- Cross-user permission boundaries and unsafe admin operations.
- Public endpoint abuse, spam, XSS, CSRF, SQL injection and SSRF.

Specify security gates, approval policies, audit logs, secrets management, dependency scanning, testing strategy, backups and restore drills. Explain what the AI may do autonomously versus what always requires confirmation.

## 14. Desired user journeys and proof-of-concept demonstrations

The first meaningful demo should show:

1. Install the platform with Docker and create an admin account.
2. Create and publish a page and blog post; upload media and change a theme.
3. Ask the AI to add a new object type (e.g., `Event`) with admin CRUD, public display and validation.
4. Review tests/diff, approve, commit, deploy and see the new feature live.
5. Ask the AI to modify that feature without breaking existing content.
6. Revert a failed deployment and inspect Git history.
7. Manage content from an external AI client over MCP using limited permissions.
8. Import a simple WordPress site with pages, posts, media and URL preservation.

Subsequent demonstrations should cover: plugin conversion, WordPress theme import, visual/theme chat editing, and a shop with payments (using established payment providers and no custom handling of raw card data).

## 15. What Claude must produce

Create a **full development plan**, not just a high-level brainstorm. Include:

1. **Executive summary and product positioning:** target users, differentiation, risks, and explicit non-goals.
2. **Evidence-based WordPress source audit:** repository links, reviewed versions/files, capability matrix and technical findings.
3. **Competitive/technology research:** existing projects and reusable libraries, with sources and licensing notes.
4. **Architecture decision record:** recommended stack, runtime/plugin isolation, Rust vs TypeScript vs PHP evaluation, optional PHP compatibility strategy.
5. **System architecture diagrams:** components, trust boundaries, deployment topology, data flows, AI change lifecycle, MCP and migration pipelines.
6. **Data architecture:** object model, schemas, relationships, indexing, permissions, revisions and migration examples.
7. **Extension API specification:** typed hooks/events/filters, registration, permissions, dependencies, versioning and WordPress hook mapping examples.
8. **Module/theme formats:** repository structure, manifests, lifecycle hooks, APIs, assets, UI extension points and example code.
9. **AI agent design:** context retrieval, planning, sandboxing, tools, provider abstraction, approvals, testing, commits, releases and rollback.
10. **Security architecture and threat model**, including MCP and untrusted imports.
11. **WordPress migration and plugin/theme conversion designs**, including compatibility tiers and representative test cases.
12. **UX flows and wireframe descriptions** for CMS admin, chat, visual editor, plugin converter, migration wizard and Git/deployment history.
13. **Docker/CI/CD/self-hosting specification** with release, backup and recovery strategies.
14. **Phased roadmap:** MVP, post-MVP, WordPress migration parity and advanced functionality. Identify dependencies and critical path.
15. **Implementation backlog:** epics, small actionable tasks, acceptance criteria, test plans, priorities and approximate effort ranges with assumptions.
16. **Risks and open decisions:** rank by severity/uncertainty; propose early technical spikes to resolve them.
17. **Definition of done:** measurable end-to-end criteria for each milestone, including a final WordPress-to-native conversion demonstration.

### Planning instructions

- **Do not begin coding yet.** Research and plan first.
- Distinguish verified facts from assumptions, proposals and unknowns.
- Cite primary sources, especially WordPress source and protocol documentation; record versions/dates where relevant.
- Challenge requirements that are infeasible, unsafe or disproportionately expensive and suggest practical staged alternatives.
- Prioritise an achievable MVP rather than attempting full WordPress/plugin/theme parity immediately.
- Provide explicit recommendations instead of presenting every option as equally good.
- Include realistic estimates with assumptions, major risks and scope boundaries; avoid unsupported precision.
- Make the final plan actionable by a coding agent, with enough structure to execute incrementally and test each milestone.

## 16. Initial success criteria

The project succeeds when a nontechnical user can install a functional CMS, operate it without AI, ask AI to implement a meaningful new feature, review and deploy the change safely, see the source and Git history, use the new feature without AI, and migrate a representative WordPress site with an honest compatibility report.

**North star:** *A WordPress-familiar starting point that can grow into whatever software the site owner needs—through conversation, with real code, complete ownership and no vendor lock-in.*
