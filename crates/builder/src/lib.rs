//! The builder service (E11): the site repo's only writer, the sandbox's only
//! client, and the checks gate. See the crate README.

pub mod agent;
pub mod checks;
pub mod clone;
pub mod config;
pub mod conversion;
pub mod db;
pub mod drafts;
pub mod drift;
pub mod eval;
pub mod masked;
pub mod merge;
pub mod mirror;
pub mod policy;
pub mod preview;
pub mod release;
pub mod remote;
pub mod review;
pub mod rules;
pub mod sandbox;
pub mod scaffold;
pub mod scope;
pub mod service;
pub mod theme;
pub mod theme_contract;
pub mod worktree;
