//! Object-type schemas (docs/data-model.md §3–§6): TOML loader with JSON Schema
//! validation, per-type DDL generation, the expand-only migration classifier, and
//! `site-types` and admin TypeScript codegen. Ported from the S2 spike (docs/research/spikes/s2-schema.md).

pub mod admin;
pub mod codegen;
pub mod ddl;
pub mod diff;
pub mod load;
pub mod model;
