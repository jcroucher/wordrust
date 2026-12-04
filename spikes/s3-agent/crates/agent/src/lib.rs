//! S3 agent loop: constrained tools, sandboxed build/check jobs, iteration cap,
//! JSON transcript. No shell tool. See `docs/research/spikes/s3-agent.md`.

pub mod agent;
pub mod eval;
pub mod sandbox;
pub mod tools;
pub mod transcript;
