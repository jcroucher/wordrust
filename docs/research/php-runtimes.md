# PHP / WordPress compatibility runtime research

Researched 2026-10-13. Supports ADR-006 (no production PHP; Playground oracle and a reverse-proxy strangler).

Tags: [V] verified against a primary source, [S] secondary source, [I] inference.

## Options

| Option | Status [V] | Maturity | Security boundary [I] |
|---|---|---|---|
| **WordPress Playground / @php-wasm** | Playground v3.1.58 and `@php-wasm/node` 3.1.58, both 2026-10-12. GPL-2.0-or-later, ~2k stars. https://github.com/WordPress/wordpress-playground | High for dev, demo, preview and test. Not proven as a production server. | Good. Wasm memory sandbox, in-memory virtual filesystem, and networking only through a proxy you supply. GPL, so run it as a separate tool. |
| **FrankenPHP** | v1.13.0, 2026-10-04, MIT, PHP Foundation org. https://github.com/php/frankenphp | Production-grade. ZTS PHP threads inside a Caddy/Go process; "worker mode" keeps the app booted in memory. https://frankenphp.dev/docs/worker/ | Weak in-process. Untrusted code needs its own container. |
| **PHP-FPM sidecar** | standard | Most mature, and the closest to how WordPress expects to run. | Process/container isolation over FastCGI. Easy to lock down network and filesystem access. |
| **RoadRunner** | v3.0.0, 2026-10-09, MIT. https://github.com/roadrunner-server/roadrunner | Mature for PSR-7 apps. | Needs a PSR-7 worker loop, which WordPress's global-state, request-per-process design doesn't fit. Poor fit. |
| **ext-php-rs** (`embed` feature) | v0.16.2, 2026-10-10, Apache-2.0. https://github.com/davidcole1340/ext-php-rs | For writing PHP extensions in Rust. Embedding is mostly for tests. | None; same process. |
| **Wasmtime + WASI PHP** | VMware Labs builds stalled at `php/8.2.6+20230714`, last push 2024-06. https://github.com/vmware-labs/webassembly-language-runtimes | Low. No sockets or threads, few extensions, missing `proc_open`. | Strongest in theory, but WordPress plugins break on networking, cURL and image handling. |

## php-wasm details [V]

- **Builds and extensions**
  - Separate packages per PHP version (`@php-wasm/node-8-4`).
  - Optional extensions: intl, redis, memcached, xdebug.
  - Any extension that isn't bundled needs JSPI; the older Asyncify build supports bundled extensions only.
- **Filesystem and networking:** starts with an in-memory filesystem, and networking only works through a WebSocket→TCP proxy.
- **Performance:** creating a PHP instance is expensive, so reuse instances. Large plugins can take 30–60 s to load in the browser.
- **Sources**
  - https://developer.wordpress.org/playground/developers/local-development/php-wasm-node
  - https://developer.wordpress.org/playground/developers/limitations/
  - https://web.dev/wordpress-playground/

## SQLite Database Integration [V]

- **Status:** still a feature plugin, not in core. v3.1.0 released 2026-10-08. https://github.com/WordPress/sqlite-database-integration
- **What the monorepo contains**
  - A MySQL lexer and parser.
  - A "MySQL on SQLite" emulation layer with a PDO-compatible API.
  - A **MySQL binary-protocol proxy** "to support MySQL-based projects beyond PHP".
  - The plugin itself.
- **Requirements:** PHP 7.2–8.5 and SQLite 3.37+.
- **Why it matters to us [I]:** Playground oracles can run WordPress with fixtures and no MySQL server.

## Comparison against the brief's options A–D

| Option | Cost | Hook fidelity | Security | Data consistency | Verdict |
|---|---|---|---|---|---|
| A. No PHP runtime | low | n/a | best | single source of truth | **MVP and default** |
| B. PHP sidecar + WordPress API shim | very high: re-implements WP_Query, $wpdb, hooks and globals | poor | weak (legacy PHP CVEs) | two models | reject |
| C. Real WordPress as a transitional sidecar | high: two-way sync, two auth systems | high | medium | fragile | reject as a runtime. Use (i) as the conversion **oracle** in the sandbox and (ii) as a **reverse-proxy strangler** during cutover, with no data bridge |
| D. php-wasm embedded | medium | real WordPress | good | separate | **oracle only** |

## Recommendation

- **MVP:** no PHP runtime.
- **Long term:** keep PHP limited to migration-time tooling inside the sandbox.
  - Playground CLI with Blueprints records plugin behaviour as golden tests.
  - The `wordpress` Docker image is an alternative oracle.
- **Native installs:** never require PHP.
- **Coexistence during cutover:** handled at the HTTP layer by the strangler proxy, never by sharing data.

## Other sources

- workerd README security warning, quoted in ADR-001's rejected alternatives: *"When using workerd to run possibly-malicious code, you must run it inside an appropriate secure sandbox, such as a virtual machine."* [V] https://github.com/cloudflare/workerd
- Shopify Online Store 2.0 JSON templates and sections, the model behind ADR-005: https://shopify.dev/docs/storefronts/themes/architecture/templates/json-templates [S]
- PCI DSS 4.0.1 SAQ-A eligibility (script integrity for hosted/iframe payment pages): https://www.pcisecuritystandards.org/document_library/ [S]. Re-verify the exact criteria before the commerce milestone (M9).
