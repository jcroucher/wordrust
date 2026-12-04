# WIT contract `cms@1`

The single source of the host ↔ module contract (extension-api §3, ADR-012):

- `deps/cms-host/host.wit`: package `cms:host@1.0.0`, the interfaces the host provides.
- `guest.wit`: package `cms:guest@1.0.0`, the `handlers` interface modules export and the `module` world.

`crates/cms-sdk` (guest bindings) and `crates/cms-host` (host bindings) both generate from this directory. A change here is a contract change: minors may only add, and the previous major stays supported (ADR-012).

The host runs the current and the previous major side by side (E09-13): `crates/cms-host` generates bindings per major (`src/bindings.rs`), compiles its host functions once for each (`src/host_impl.rs`), and calls guests through version-neutral types (`src/world.rs`); a module's `contract` in `module.toml` picks its major. Until a real `cms@2` exists, `wit-preview-v2/` simulates one behind the `wit-v2-preview` feature (tests and CI only).
