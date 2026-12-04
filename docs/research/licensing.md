# Licensing and IP research

Researched 2026-10-13. **This is not legal advice.** Get counsel before distributing converted plugins.

Tags:
- **[V]** checked against a primary source.
- **[S]** secondary source.
- **[I]** inference.

## Verified positions

- **WordPress is GPLv2-or-later.** WordPress.org's position is "Derivatives of WordPress code inherit the GPL license" and that it "feel[s] strongly that plugins and themes are derivative work." [V] https://wordpress.org/about/license/
- **The SFLC opinion on themes (2009)** [V] https://wordpress.org/news/2009/07/themes-are-gpl-too/
  - "The PHP elements, taken together, are clearly derivative of WordPress code… The PHP files are subject to the requirements of the GPL while the images and CSS are not."
- **WordPress.org plugin directory guidelines** [V] https://developer.wordpress.org/plugins/wordpress-org/detailed-plugin-guidelines/
  - Guideline 1 requires GPL-compatible code, data and images.
  - Guidelines 5–6 ban trialware and plugins that only unlock with a licence key.
  - Plugins that front a paid external SaaS are allowed.
- **FSF GPL FAQ:** plugins that share an address space with the host and call each other's functions form a single combined work [I, from memory]. Verify at https://www.gnu.org/licenses/gpl-faq.html#GPLPlugins.

## Implications [I]

### (a) Converting GPL plugins into modules for an Apache-2.0 CMS

- An AI conversion that keeps the plugin's structure, logic or comments is very likely a derivative of the GPL code. The converted module must then be GPL.
- The core can stay permissive if modules are separate works that talk through a narrow, documented interface. Our WASM component ABI fits this (WIT imports and exports, no shared address space with the host's code), which strengthens the "separate program" argument.
- **Distribution is the trigger.** Bundling a GPL module into a permissive distribution brings that module's GPL obligations along with it.
- **Rule:** converted modules carry `GPL-2.0-or-later`, live in the user's site repo, and are never bundled into core.

### (b) Premium plugins

- The PHP code is GPL, so you can convert a legitimately obtained copy.
- What the GPL does not grant:
  - trademarks
  - separately licensed images, CSS or JS
  - licence-key and update servers
  - remote SaaS APIs
- Do not imply endorsement. Do not use vendor endpoints. Do not bundle non-GPL assets.
- Conversion is something a user does to their own copy. We never redistribute converted premium plugins.

### (c) Clean-room reimplementation

- Copyright protects expression, not function. *Oracle v. Google* (2021) supports API reimplementation as fair use in the US.
- A real clean room separates a spec writer from an implementer and keeps logs.
- An LLM that has read the source is weak clean-room evidence. A spec derived from observed behaviour (black-box recordings from a WordPress oracle) is stronger.
- Interoperability formats are generally safe to implement: WXR, table layouts, meta keys.

### (d) A PHP shim of WordPress APIs

- Copying or translating WordPress code into a shim makes the shim GPL.
- An independent implementation is arguably not a derivative, but this is contested.
- We avoid the question entirely: there is no PHP in production (ADR-006).
- php-wasm and Playground are GPL-2.0-or-later [V]. We run them as separate tools inside the sandbox and never link them.

### (e) Third-party components we plan to use

| Component | Licence | Notes |
|---|---|---|
| Wasmtime family | Apache-2.0 WITH LLVM-exception | |
| webauthn-rs | MPL-2.0 | file-level copyleft; fine as a dependency |
| Most Rust crates in the plan | MIT / Apache-2.0 | |
| libgit2 (via git2) | GPLv2 with linking exception | |
| libvips (if used) | LGPL | dynamically linked |
| Tiptap core | MIT | Pro extensions are paid; avoid them |
| Gutenberg | GPL | rejected partly for this reason |

## Licence options for the CMS core

| Licence | Pros | Cons |
|---|---|---|
| **Apache-2.0** (recommended) | Patent grant; maximum adoption; GPLv3-compatible; modules can use any licence | Not compatible with GPLv2-only code; allows hosted proprietary forks |
| AGPL-3.0 | Closes the SaaS loophole; can take in GPLv3 code | Deters corporate contributors; incompatible with GPLv2-only code |
| GPL-2.0-or-later | Fits the WordPress ecosystem | No protection against SaaS forks; restricts proprietary modules |
| MPL-2.0 | File-level copyleft; core changes stay open; proprietary modules are fine | Less familiar to contributors |

**Recommendation:** Apache-2.0 for core and SDKs. Converted modules derived from WordPress are GPL-2.0-or-later and stay in the user's repo.

**Open decision for the owner:** AGPL-3.0, if preventing hosted forks matters more than adoption.
