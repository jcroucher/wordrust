# ADR-007: Licence

- **Status:** Accepted, 2026-10-13. Apache-2.0 confirmed for the core; AGPL-3.0 rejected ([PLAN §21](../PLAN.md#21-decisions-resolved-2026-10-13)).
- **Related:** [ADR-006](0006-no-production-php.md), [PLAN §12.4](../PLAN.md), [PLAN §17 open decision 1](../PLAN.md)

## Context

WordPress is GPLv2-or-later, and WordPress.org treats plugins and themes as derivative works [V]. An AI conversion that keeps a plugin's structure, logic or comments is very likely a derivative of the GPL code [I]. The core needs a licence that encourages adoption, allows modules under any licence, and keeps converted GPL code legally separate. The WASM component ABI (WIT imports and exports, no shared address space with the host's code) strengthens the argument that modules are separate programs [I].

## Decision

- **Core and SDKs: Apache-2.0.**
- **Modules converted from WordPress plugins: GPL-2.0-or-later**, with attribution. They live in the user's site repo and are **never bundled into core**.
- **Licensing gate for conversion:**
  - Detect the plugin's licence, and have the user attest their rights.
  - GPL plugins get source-informed conversion.
  - Unknown or proprietary plugins get a spec-only clean room (agent A writes a spec from docs and black-box behaviour; agent B implements without source access; logs are kept), or are declined.
  - Never reimplement licence checks or paid-service access. Strip trademarks.
- **AGPL-3.0 for the core: rejected** (2026-10-13). Adoption and embedding matter more than stopping hosted forks. Revisit only if a hosted fork becomes a real threat; relicensing then needs contributor agreement, so keep a DCO/CLA decision on the M0.5 list (decided 2026-12-03: neither; see the amendment).

This is not legal advice. Get counsel before distributing converted plugins.

## Amendment, 2026-12-03 (before the public preview)

- **`crates/cms-wp` is GPL-2.0-or-later.** It ports WordPress code (`wpautop()`, `WP_Block_Parser`, the shortcode regex, `wp_check_password()`), so it carries WordPress's licence. The rest of the workspace stays Apache-2.0. A distributed `cms` binary links `cms-wp`, so the combined program is distributed under GPL-3.0 (Apache-2.0 is compatible with GPLv3, not GPLv2; `cms-wp` is "or later"). Running wordrust, hosted or not, carries no obligation. No other crate may contain ported WordPress code. Rewriting these parts from a spec alone would make the whole workspace permissive again; it isn't planned.
- **Contributions: no CLA and no DCO.** Inbound = outbound: a contribution takes the licence of the files it changes. This gives up the option of relicensing the core later (for example to AGPL-3.0) without every contributor's agreement; the owner accepted that.
- **Third-party notices** are listed in the root `NOTICE` file, with licence texts next to the code they cover.

## Options considered

| Licence | Pros | Cons |
|---|---|---|
| **Apache-2.0** (chosen) | patent grant; maximum adoption; GPLv3-compatible; modules can use any licence | not compatible with GPLv2-only code; allows hosted proprietary forks |
| AGPL-3.0 (open) | closes the SaaS loophole; can take in GPLv3 code | deters corporate contributors; incompatible with GPLv2-only code |
| GPL-2.0-or-later | fits the WordPress ecosystem | no protection against SaaS forks; restricts proprietary modules |
| MPL-2.0 | file-level copyleft; proprietary modules are fine | less familiar to contributors |

## Consequences

**Positive**

- Permissive core and SDKs. Third-party and proprietary modules are possible.
- GPL obligations stay with the converted modules in the user's repo.

**Negative**

- Hosted proprietary forks are allowed.
- An LLM that has read the source is weak clean-room evidence [I].
- Dependency licences need tracking: webauthn-rs is MPL-2.0, libgit2 is GPLv2 with a linking exception, libvips (if used) is LGPL.

**Mitigations**

- `cargo-deny` licence policy in the checks gate [I].
- Specs derived from black-box oracle recordings.
- Converted modules are tagged `GPL-2.0-or-later` in `module.toml`.
- Tiptap Pro extensions are avoided.

## Verification / revisit triggers

- ~~Settle Apache-2.0 vs AGPL-3.0 before the first public release~~: settled, Apache-2.0 (with the 2026-12-03 amendment).
- M8: the licensing gate blocks proprietary plugins unless spec-only mode is chosen.
- Verify the FSF GPL FAQ position on plugins (recorded [I, from memory]).

## References

- [research/licensing.md](../research/licensing.md)
- [research/wordpress-audit.md](../research/wordpress-audit.md) §10
- WordPress licence: https://wordpress.org/about/license/
- Themes are GPL too (SFLC, 2009): https://wordpress.org/news/2009/07/themes-are-gpl-too/
- Plugin directory guidelines: https://developer.wordpress.org/plugins/wordpress-org/detailed-plugin-guidelines/
- GPL FAQ: https://www.gnu.org/licenses/gpl-faq.html#GPLPlugins
