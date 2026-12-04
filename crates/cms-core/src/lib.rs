//! The wordrust server library: everything the `cms` binary runs.
//!
//! - [`config`]: layered config (TOML file, then `CMS_*` env vars).
//! - [`db`]: the Postgres pool, core migrations and object-type tables.
//! - [`auth`], [`users`]: argon2id passwords, DB sessions, CSRF, roles.
//! - [`accounts`]: password reset, registration and invitations by email.
//! - [`objects`]: CRUD on generated per-type tables, with revisions and audit.
//! - [`routes`], [`terms`], [`media`]: the shared content tables.
//! - [`menus`], [`redirects`]: theme menus and manual redirect rules.
//! - [`forms`]: forms and their submissions (`POST /forms/{slug}`).
//! - [`feeds`]: `/sitemap.xml` and the RSS/Atom feeds; [`draft_preview`]:
//!   signed preview links for drafts and revisions.
//! - [`api`]: the REST API under `/api/v1`.
//! - [`import`]: the WordPress (WXR) importer.
//! - [`extension`]: manifests, the registry, commands, queries and the event
//!   outbox; the boundary to the module host.
//! - [`jobs`], [`email`]: the Postgres job queue and transactional email.
//! - [`egress`]: modules' outbound HTTP, held to their `http:<host>` capabilities.
//! - [`public`]: public pages, rendered through a pluggable [`public::Renderer`].
//! - [`mcp`]: the MCP server at `/mcp` and its personal access tokens.
//! - [`ops`]: backups, export/import, restore, reset and Postgres upgrades.
//! - [`cache`]: the page, fragment and query caches and their tag invalidation.
//! - [`remote`]: the site's Git remote (push after releases, pulls that open
//!   external change requests).
//! - [`server`]: assembles the app and serves it.

pub mod accounts;
pub mod agent;
pub mod api;
pub mod appearance;
pub mod audit;
pub mod auth;
pub mod backfill;
pub mod cache;
pub mod commerce;
pub mod config;
pub mod data_root;
pub mod db;
pub mod diagnostics;
pub mod domain;
pub mod draft_preview;
pub mod editor;
pub mod egress;
pub mod email;
pub mod error;
pub mod extension;
pub mod feeds;
pub mod forms;
pub mod import;
pub mod install;
pub mod jobs;
pub mod mcp;
pub mod media;
pub mod menus;
pub mod oauth;
pub mod objects;
pub mod ops;
pub mod perf;
pub mod plugin_conversions;
pub mod preview;
pub mod public;
pub mod redirects;
pub mod releases;
pub mod remote;
pub mod routes;
pub mod secrets;
pub mod server;
pub mod settings;
pub mod site_repo;
pub mod site_settings;
pub mod slug;
pub mod state;
pub mod synthetic;
pub mod terms;
pub mod theme_slots;
pub mod types;
pub mod updates;
pub mod users;
pub mod wizard;

pub use config::Config;
pub use error::{ApiError, ApiResult};
pub use state::AppState;
