# Agent instructions for this site

This repository defines a wordrust site's behaviour and appearance. Content lives in
the database, not here.

## What lives where

- `site.toml`: enabled modules, the active theme, locales, roles.
- `schemas/`: site-level object types as TOML schema files.
- `modules/<id>/`: site modules (Rust, compiled to `wasm32-wasip2`), each with a
  `module.toml` manifest declaring its capabilities.
- `themes/<id>/`: minijinja themes (sections, JSON templates, tokens).
- `docs/adr/`: decisions about this site.
- `crates/site-types/` and `.cms/` are generated. Don't edit them by hand.

## Rules

- Edit only `modules/**`, `themes/**`, `schemas/**`, `site.toml` and `docs/**`.
- Schema changes are expand-only: add fields and types; never drop or retype them.
- Every module change needs tests. Run them in the sandbox, never on the host.
- Never commit secrets, uploads, SQL dumps or build output.
- A change goes live only through a change request a human approves.
