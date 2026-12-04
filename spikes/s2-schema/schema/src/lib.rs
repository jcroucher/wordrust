//! S2 spike: object-type schema loader, DDL generator, expand-only classifier and
//! `site-types` codegen. Throwaway; see docs/research/spikes/s2-schema.md.

pub mod codegen;
pub mod ddl;
pub mod diff;
pub mod load;
pub mod model;
