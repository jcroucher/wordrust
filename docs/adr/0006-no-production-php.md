# ADR-006: No production PHP; Playground oracle and reverse-proxy strangler

- **Status:** Accepted, 2026-10-13
- **Related:** [PLAN §1 C5, C6](../PLAN.md), [PLAN §12](../PLAN.md), [ADR-007](0007-licence.md)

## Context

The brief considers a PHP compatibility runtime so WordPress plugins keep working. The WordPress lifecycle, though, is global, implicit and order-dependent:

- drop-ins → mu-plugins → plugins → `pluggable.php` overrides → `init`
- global `$wp_filter`
- by-reference mutation of `WP_Query`

It can't be reproduced faithfully outside WordPress [V]. A WordPress API shim would also be GPL if it copied or translated core code [V]. Yet migration still needs real WordPress behaviour to verify conversions against, and cutover needs a way to serve paths that haven't been migrated yet.

## Decision

- **No PHP in production.**
- **PHP runs only as a migration-time oracle:** WordPress Playground CLI (`@php-wasm/node` 3.1.58 [V]) or the `wordpress` Docker image, inside the `sandbox`, on fixture data, with no egress. It records HTTP responses, DB diffs, emails and cron effects as goldens that converted modules must pass.
- **Cutover uses a reverse-proxy strangler.** The proxy sends unmigrated paths to the legacy site (kept at `legacy.<domain>`). Cutting back means reverting DNS.
- **Plugin conversion is tiered** (C5): T0 deterministic importers, T1/T2 AI conversion verified against the oracle, T3 native module plus data importer.

## Options considered

| Option | Verdict |
|---|---|
| A. No PHP | **MVP and default** |
| B. PHP-FPM + WordPress API shim | Rejected: re-implements WordPress, poor hook fidelity, GPL |
| C. Real WordPress sidecar with a data bridge | Rejected as a runtime. Used as **(i)** the conversion oracle in the sandbox and **(ii)** a reverse-proxy strangler during cutover |
| D. php-wasm / Playground | **Oracle only**: not proven as a production server |

## Consequences

**Positive**

- No GPL entanglement in core. Playground and php-wasm (GPL-2.0-or-later [V]) run as separate tools and are never linked.
- No PHP attack surface in production.
- Conversion quality is measured against real behaviour, not judged by eye.

**Negative**

- WordPress plugins never run unchanged (an MVP non-goal).
- Some hook patterns can't be mapped at all ([PLAN §8.4](../PLAN.md)).
- The legacy site has to keep running during a strangler cutover.

**Mitigations**

- An honest per-URL parity report, with every unsupported feature listed.
- Native first-party modules for T3 plugins (WooCommerce, page builders, WPML).
- Malicious imported plugins only ever run in the oracle sandbox.

## Verification / revisit triggers

- M5: 100% of URLs return 200 or 301. The parity report is generated.
- M8: T1 conversions pass ≥ 95% of goldens and T2 conversions ≥ 80%.
- Revisit option D if php-wasm becomes proven as a production server [I].

## References

- [research/wordpress-audit.md](../research/wordpress-audit.md): bootstrap, hooks, licensing
- [research/licensing.md](../research/licensing.md): PHP shim and php-wasm licence analysis
- [research/woocommerce.md](../research/woocommerce.md): why WooCommerce is T3
- WordPress licence: https://wordpress.org/about/license/
- WordPress source: https://github.com/WordPress/wordpress-develop
