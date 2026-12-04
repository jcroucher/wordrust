//! The `cms` command-line binary.

mod perf_cmd;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use cms_core::auth::{Role, session};
use cms_core::extension::ModuleRuntime;
use cms_core::import::{self, report::Report};
use cms_core::public::Renderer;
use cms_core::releases::{self, DeployOptions, MonitorConfig, change_requests};
use cms_core::types::TypeRegistry;
use cms_core::{AppState, Config, db, install, server, site_repo, users};

mod ops;

#[derive(Parser)]
#[command(name = "cms", version, about = "wordrust: an AI-native CMS")]
struct Cli {
    /// Config file (default: ./cms.toml when present). `CMS_*` env vars override it.
    #[arg(long, global = true, env = "CMS_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run migrations, then serve the site, admin and API, and/or run the job worker.
    Serve {
        /// `web` serves HTTP only, `jobs` runs the job worker only, `all` does both.
        #[arg(long, env = "CMS_ROLE", default_value = "all", value_parser = ["all", "web", "jobs"])]
        role: String,
    },
    /// List captured outgoing email (M0.5 records email instead of sending it).
    Emails {
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
    /// Apply core migrations and object-type tables, then exit.
    Migrate,
    /// Manage users.
    User {
        #[command(subcommand)]
        command: UserCommand,
    },
    /// Restore an export bundle (`cms import <bundle.zip>`), or import content
    /// from another system (`cms import wxr …`).
    #[command(args_conflicts_with_subcommands = true)]
    Import {
        #[command(subcommand)]
        command: Option<ImportCommand>,
        /// An export bundle from `cms export`. It is restored into an empty
        /// data root and database; anything else is refused.
        bundle: Option<PathBuf>,
        /// Keep the bundle's install ID (moving the same site to a new host).
        /// Without it the restored site gets a new one (a copy, e.g. staging).
        #[arg(long)]
        same_site: bool,
    },
    /// Export the whole site as one portable bundle (E09c-01): database,
    /// site repo with history, uploads and release artifacts, with a manifest
    /// of checksums. Sessions, tokens, the email log and `data/secrets/` are
    /// left out (docs/ops/backups.md §6).
    Export {
        /// Where to write the bundle (default: data/backups/exports/<time>-export.zip).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Backups in data/backups/ (E10-11): create, list, verify, prune, restore.
    Backup {
        #[command(subcommand)]
        command: BackupCommand,
    },
    /// Start the site over (E09d-08). Asks for the site's name and takes a
    /// final backup first. Only deleting ./data/ destroys data for good.
    Reset {
        /// The site's name, to skip the prompt (scripts).
        #[arg(long)]
        confirm: Option<String>,
    },
    /// `cms upgrade --postgres --target <url>`: move the database to a new
    /// Postgres major (dump, restore, verify; E09d-07). Core upgrades run on
    /// the host: `deploy/wordrust upgrade`.
    Upgrade {
        /// Upgrade Postgres: copy the database to --target and verify it.
        #[arg(long)]
        postgres: bool,
        /// The new, empty database on the new Postgres major.
        #[arg(long, requires = "postgres")]
        target: Option<String>,
    },
    /// Create the data root and the site Git repository (`<data>/site`) from the
    /// site template, then record the install ID. Safe to re-run.
    Init,
    /// Approve a built change request: prints a single-use approval token
    /// (valid 15 minutes) for `cms release activate --token` or `POST
    /// /api/v1/releases`. Needs an admin's password.
    Approve {
        /// The change request id (`cr_…`).
        #[arg(long)]
        cr: String,
        #[arg(long)]
        email: String,
        #[arg(long, env = "CMS_PASSWORD", hide_env_values = true)]
        password: String,
        /// A module whose data this release purges (its retention is `purge`):
        /// approving needs its id here, once per module.
        #[arg(long = "confirm-purge", value_name = "MODULE")]
        confirm_purge: Vec<String>,
    },
    /// Manage releases.
    Release {
        #[command(subcommand)]
        command: ReleaseCommand,
    },
    /// Installed modules (E08-06).
    Module {
        #[command(subcommand)]
        command: ModuleCommand,
    },
    /// Contract versioning (E08-10).
    Contracts {
        #[command(subcommand)]
        command: ContractsCommand,
    },
    /// OAuth clients for MCP (E13): clients an operator adds by hand. Others
    /// register themselves (CIMD or DCR, E13-11).
    Oauth {
        #[command(subcommand)]
        command: OauthCommand,
    },
    /// Manage MCP personal access tokens.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Generate a site's `site-types` crate from its object-type schemas (the
    /// core schemas, `<site>/schemas/` and every `<site>/modules/*/schemas/`).
    /// Example: `cms codegen --site examples --sdk ../../crates/cms-sdk`.
    Codegen {
        /// The site checkout.
        #[arg(long, default_value = ".")]
        site: PathBuf,
        /// The `cms-sdk` dependency path written into `site-types/Cargo.toml`,
        /// as cargo sees it where the site is built (absolute, or relative to
        /// the `site-types` directory).
        #[arg(long, default_value = "/opt/wordrust/crates/cms-sdk")]
        sdk: String,
    },
    /// Generate the admin's TypeScript types and field metadata (E03-06) from
    /// the core schemas, plus `<site>`'s schemas when `--site` is given.
    /// The admin's committed file: `cms codegen-ts --out admin/src/generated/types.ts`.
    CodegenTs {
        /// A site checkout whose schemas are included (default: core only).
        #[arg(long)]
        site: Option<PathBuf>,
        /// The `.ts` file to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// WordPress themes (M7).
    Theme {
        #[command(subcommand)]
        command: ThemeCommand,
    },
    /// The site's address (E04-13).
    Domain {
        #[command(subcommand)]
        command: DomainCommand,
    },
    /// Perf harness commands: seed data, the query-plan gate (E15).
    Perf {
        #[command(subcommand)]
        command: perf_cmd::PerfCommand,
    },
    /// Exit 0 when the local server answers `/healthz` (for container healthchecks).
    Healthcheck {
        /// Address to probe (default: the configured bind address).
        #[arg(long)]
        addr: Option<String>,
    },
}

#[derive(Subcommand)]
enum ThemeCommand {
    /// Convert a WordPress block theme (a directory or a .zip) into a
    /// wordrust theme at `--out`, with `conversion-report.json`. Nothing in
    /// the theme runs: pattern PHP is evaluated statically and
    /// `functions.php` is only reported. Prints the report's summary.
    Convert {
        /// The theme directory or zip.
        source: PathBuf,
        /// Where to write the theme (must not exist).
        #[arg(long)]
        out: PathBuf,
        /// A style variation to apply (`styles/<name>.json`).
        #[arg(long)]
        variation: Option<String>,
        /// The new theme's id (default: from its name).
        #[arg(long)]
        id: Option<String>,
        /// Copy fonts whose licence isn't OFL or Apache (you may use them).
        #[arg(long)]
        confirm_fonts: bool,
    },
    /// Generate an original theme from a render capture
    /// (`e2e/capture/capture.mjs`): the capture becomes an abstract design
    /// description (roles, no values), and the theme is made from that.
    Generate {
        /// The capture JSON.
        #[arg(long)]
        capture: PathBuf,
        /// Where to write the theme (must not exist).
        #[arg(long)]
        out: PathBuf,
        /// The theme's name.
        #[arg(long, default_value = "Generated")]
        name: String,
        /// The theme's id (default: from its name).
        #[arg(long)]
        id: Option<String>,
    },
    /// Design-from-URL (E16b-10): an original theme in the spirit of a public
    /// site, from its `--public-site` capture. Refuses a site name that
    /// resembles the source's, and any output that copies it (remote assets,
    /// fetched files, text, CSS, the source's name).
    Design {
        /// The capture JSON (`capture.mjs --public-site`).
        #[arg(long)]
        capture: PathBuf,
        /// Your site's name (checked against the source's).
        #[arg(long)]
        site_name: String,
        /// Where to write the theme (must not exist).
        #[arg(long)]
        out: PathBuf,
        /// The theme's name.
        #[arg(long, default_value = "My design")]
        name: String,
        /// The theme's id (default: from its name).
        #[arg(long)]
        id: Option<String>,
    },
}

#[derive(Subcommand)]
enum ContractsCommand {
    /// Compare two registries and fail on a breaking change: a removed or
    /// renamed field, a type change, a new required field, a narrowed enum or
    /// range, or a contract removed without its deprecation window. Each side
    /// is a `registry.json` or a directory with `modules/*/module.toml` (a site
    /// checkout or a release).
    Diff {
        /// Default: the active release.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Default: the site repo (`data/site`).
        #[arg(long)]
        to: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ModuleCommand {
    /// List installed modules: version, status and data-retention choice.
    List,
    /// What happens to a module's data when a release removes it: `keep`
    /// (the default: its tables and items stay) or `purge` (erased for good:
    /// every row of its types, their revisions, routes and term links, and the
    /// module's jobs, email, events and settings; tables stay; older backups
    /// are scrubbed of it too). Applies at that release.
    Retention {
        module: String,
        #[arg(value_parser = ["keep", "purge"])]
        choice: String,
        /// For `purge`: the module id again, instead of typing it when asked.
        #[arg(long)]
        confirm: Option<String>,
    },
}

#[derive(Subcommand)]
enum DomainCommand {
    /// After moving the site (set `CMS_BASE_URL` to the new address first):
    /// redirect the old host to the new one and rewrite links to it in every
    /// item's rich text. Runs the rewrite here and prints the counts; safe to
    /// re-run, and a running server's worker would finish it too.
    Change {
        /// The old address, e.g. https://old.example.com
        #[arg(long)]
        from: String,
    },
    /// List domain changes and their progress.
    Status,
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Mint a personal access token for MCP and print it once. Operator-only
    /// (it needs database access); in the admin it needs a password step-up.
    Create {
        #[arg(long)]
        email: String,
        /// Scopes, comma-separated or repeated: content:read, content:write,
        /// content:publish, modules:query, modules:command, and for admin
        /// tokens modules:admin, diagnostics:read, changes:create.
        #[arg(long = "scope", value_delimiter = ',', required = true)]
        scopes: Vec<String>,
        #[arg(long, default_value = "CLI token")]
        name: String,
        /// Role ceiling (default: the user's role; never above it).
        #[arg(long, value_parser = ["admin", "editor", "author"])]
        role: Option<String>,
        /// Days until it expires (1–365).
        #[arg(long, default_value_t = 90)]
        days: i64,
    },
    /// List a user's tokens.
    List {
        #[arg(long)]
        email: String,
    },
    /// Revoke a token by id.
    Revoke { id: String },
}

#[derive(Subcommand)]
enum OauthCommand {
    /// Add or replace a public client (PKCE, no secret) that may ask for any
    /// scope; users still choose on the consent screen.
    ClientAdd {
        /// The client_id the client sends.
        #[arg(long)]
        id: String,
        /// The client's own name, shown on the consent screen as its claim.
        #[arg(long)]
        name: Option<String>,
        /// Exact redirect URIs, repeated or comma-separated.
        #[arg(long = "redirect-uri", value_delimiter = ',', required = true)]
        redirect_uris: Vec<String>,
    },
    /// Delete a client and end every grant it holds. A metadata-document
    /// client comes back on its next sign-in unless `[oauth] deny` names it.
    ClientDelete {
        #[arg(long)]
        id: String,
    },
}

#[derive(Subcommand)]
enum UserCommand {
    /// Create a user. Without --password a strong one is generated and printed once.
    Create {
        #[arg(long)]
        email: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "admin", value_parser = ["admin", "editor", "author"])]
        role: String,
        #[arg(long, env = "CMS_USER_PASSWORD", hide_env_values = true)]
        password: Option<String>,
    },
}

#[derive(Subcommand)]
enum ReleaseCommand {
    /// Install an assembled artifact into the data root, approve it and deploy
    /// it (migrate, compile, verify, activate). Running servers pick it up
    /// through `NOTIFY`. Without --token, creates a change request for the
    /// artifact and approves it with --email/--password (an admin).
    Activate {
        /// The artifact directory (`cms_release::assemble` output).
        dir: PathBuf,
        /// An approval token from `cms approve` or the admin.
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        email: Option<String>,
        #[arg(long, env = "CMS_PASSWORD", hide_env_values = true)]
        password: Option<String>,
        /// Title of the change request created for the artifact.
        #[arg(long)]
        title: Option<String>,
        /// A module whose data this release purges (its retention is `purge`):
        /// approving needs its id here, once per module.
        #[arg(long = "confirm-purge", value_name = "MODULE")]
        confirm_purge: Vec<String>,
    },
    /// List releases, newest first.
    List,
}

#[derive(Subcommand)]
enum BackupCommand {
    /// Take a backup now: pg_dump, the site repo and uploads into data/backups/.
    Create {
        /// `preflight` before an upgrade or rebuild (the host script passes it).
        #[arg(long, default_value = "manual", value_parser = ["manual", "preflight", "nightly"])]
        kind: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// List backups, oldest first.
    List,
    /// Check a backup without touching the site: checksums, the site repo, and
    /// a restore into a scratch database whose row counts must match.
    Verify {
        /// A backup id, `latest`, a snapshot directory, or an export bundle.
        #[arg(default_value = "latest")]
        backup: String,
        /// An empty database to restore into, instead of creating a scratch one.
        #[arg(long)]
        scratch_url: Option<String>,
    },
    /// Apply retention: 7 daily, 4 weekly, 6 monthly nightly backups, the last
    /// 5 pre-flight ones; manual and reset backups are kept.
    Prune,
    /// Module purges and where they stand: waiting (backups still hold the
    /// data until the date shown), done, or cancelled.
    Purges,
    /// Cancel a purge during its grace period: backups not yet rewritten keep
    /// the module's data and a restore no longer erases it. To get the data
    /// back, then restore a backup taken before the purge.
    PurgeCancel {
        /// The purge id (`cms backup purges`).
        id: uuid::Uuid,
    },
    /// Rewrite older backups and export bundles in data/backups/ without the
    /// data of modules purged since (normally a job does this after a purge).
    Scrub {
        /// An empty database to load each one into, instead of creating a scratch one.
        #[arg(long)]
        scratch_url: Option<String>,
    },
    /// Restore a backup into an empty data root and database (same install ID).
    Restore {
        /// A backup id, `latest`, or a snapshot directory (e.g. copied back from off-host).
        backup: String,
    },
}

#[derive(Subcommand)]
enum ImportCommand {
    /// Import a WordPress export (WXR).
    Wxr {
        file: PathBuf,
        /// A copy of `wp-content/uploads` to take media from.
        #[arg(long)]
        uploads: Option<PathBuf>,
        /// Fetch media missing from --uploads from the original site.
        #[arg(long)]
        fetch_media: bool,
        /// Accounts with their password hashes: a database dump (`mysqldump`,
        /// read as data, never run) or a CSV (`user_login,user_email,user_pass,role`).
        #[arg(long)]
        users: Option<PathBuf>,
        /// Overwrite items edited since the last import.
        #[arg(long)]
        overwrite: bool,
        /// Re-importing a newer export: move items an earlier import created
        /// and the export no longer has (deleted in WordPress) to the trash,
        /// unless they were edited here.
        #[arg(long)]
        remove_missing: bool,
        /// Run as this admin (default: the first admin account).
        #[arg(long = "as", value_name = "EMAIL")]
        as_email: Option<String>,
    },
    /// Read a WordPress site over its REST API with an application password
    /// (E14-15) and save it as an export file for `cms import wxr`, for hosts
    /// without access to Tools → Export. Reads posts, pages, terms, media and
    /// users; not comments, menus or unregistered custom fields.
    Rest {
        /// The site's address, e.g. https://example.com.
        #[arg(long)]
        url: String,
        /// A WordPress administrator's username.
        #[arg(long)]
        user: String,
        /// Their application password (Users → Profile → Application Passwords).
        #[arg(long, env = "WP_APP_PASSWORD", hide_env_values = true)]
        app_password: String,
        /// Where to write the export.
        #[arg(long)]
        out: PathBuf,
    },
    /// Crawl the old site and compare every page with the new one (E14-12):
    /// status (following 301s), title, meta description, H1, canonical, and
    /// broken links on the new site. Exits 1 when any old URL is missing or
    /// a new page links somewhere broken.
    Parity {
        /// The old site's address, e.g. https://old.example.com.
        #[arg(long)]
        old: String,
        /// The new site's address.
        #[arg(long)]
        new: String,
        /// Other hostnames the old site's links use (e.g. its www. name).
        #[arg(long = "old-host")]
        old_hosts: Vec<String>,
        /// The site title both sites append to page titles.
        #[arg(long, default_value = "")]
        site_title: String,
        #[arg(long, default_value_t = 5000)]
        max_pages: usize,
        /// An old URL that isn't public here on purpose (e.g. a
        /// password-protected post, imported as a draft): counted as excluded,
        /// not missing. Repeatable.
        #[arg(long = "expect", value_name = "PATH")]
        expected: Vec<String>,
        /// Where to write the per-URL report (JSON).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::{EnvFilter, Layer};
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer().with_filter(
                EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info,sqlx=warn,tower_http=info".into()),
            ),
        )
        // The admin's log view (E07-10): INFO and up whatever RUST_LOG says,
        // redacted as captured.
        .with(
            cms_core::diagnostics::LogLayer
                .with_filter(EnvFilter::new("info,sqlx=warn,tower_http=warn,hyper=warn")),
        )
        .init();
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    let config = Config::load(cli.config.as_deref())?;
    match cli.command {
        Command::Serve { role } => serve(config, &role).await,
        Command::Perf { command } => perf_cmd::run(open(&config).await?, command).await,
        Command::Emails { limit } => list_emails(config, limit).await,
        Command::Init => init(config).await,
        Command::Codegen { site, sdk } => codegen(&config, &site, sdk),
        Command::CodegenTs { site, out } => codegen_ts(&config, site.as_deref(), &out),
        Command::Healthcheck { addr } => healthcheck(addr.as_deref().unwrap_or(&config.bind)).await,
        Command::Approve {
            cr,
            email,
            password,
            confirm_purge,
        } => {
            let state = open(&config).await?;
            let minted = releases::approval::mint_with_password(
                &state,
                &email,
                &password,
                &cr,
                &confirm_purge,
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            println!("{}", minted.token);
            eprintln!(
                "approved {} at commit {} (expires {})",
                minted.change_request_id,
                &minted.commit_sha[..minted.commit_sha.len().min(12)],
                minted.expires_at
            );
            Ok(())
        }
        Command::Release { command } => release(config, command).await,
        Command::Token { command } => token(config, command).await,
        Command::Oauth {
            command: OauthCommand::ClientDelete { id },
        } => {
            use oauth_as::Storage;
            let state = open(&config).await?;
            let now = std::time::SystemTime::now();
            let window = oauth_as::RevocationWindow {
                recorded_at: now,
                until: now
                    + cms_core::oauth::embedded::REFRESH_CHAIN
                    + std::time::Duration::from_secs(24 * 3600),
            };
            let existed = cms_core::oauth::store::PgStore::new(state.pool.clone())
                .delete_client(&oauth_as::ClientId::new(&id), window)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            anyhow::ensure!(existed, "no OAuth client {id}");
            cms_core::audit::record(
                &state.pool,
                None,
                "oauth.client_deleted",
                Some(&id),
                serde_json::json!({ "client_id": id, "via": "cli" }),
            )
            .await?;
            println!("deleted OAuth client {id}");
            Ok(())
        }
        Command::Oauth {
            command:
                OauthCommand::ClientAdd {
                    id,
                    name,
                    redirect_uris,
                },
        } => {
            use cms_core::oauth::store;
            use oauth_as::Storage;
            let state = open(&config).await?;
            let client = store::public_client(&id, name.as_deref(), &redirect_uris)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            store::PgStore::new(state.pool.clone())
                .put_client(client)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            cms_core::audit::record(
                &state.pool,
                None,
                "oauth.client_add",
                Some(&id),
                serde_json::json!({ "client_id": id, "redirect_uris": redirect_uris, "via": "cli" }),
            )
            .await?;
            println!("added OAuth client {id}");
            Ok(())
        }
        Command::Module { command } => module(config, command).await,
        Command::Contracts { command } => contracts(config, command).await,
        Command::Domain { command } => domain(config, command).await,
        Command::Theme {
            command:
                ThemeCommand::Convert {
                    source,
                    out,
                    variation,
                    id,
                    confirm_fonts,
                },
        } => {
            // A zip is unpacked into a private, unpredictably named directory
            // next to the output, removed when it goes out of scope.
            let parent = out
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let unpack = tempfile::Builder::new()
                .prefix(".theme-unpack-")
                .tempdir_in(parent)?;
            let src = if source.extension().is_some_and(|e| e == "zip") {
                cms_themeconv::archive::extract(&source, &unpack.path().join("theme"))?
            } else {
                source.clone()
            };
            let opts = cms_themeconv::Options {
                variation,
                id,
                confirm_fonts,
                ..Default::default()
            };
            let report = cms_themeconv::convert_block_theme(&src, &out, &opts)?;
            println!("{}", serde_json::to_string_pretty(&report.summary)?);
            for t in &report.templates {
                println!("  {:<14} → {:<16} {}", t.source, t.target, t.status);
            }
            println!("wrote {} (report: conversion-report.json)", out.display());
            Ok(())
        }
        Command::Theme {
            command:
                ThemeCommand::Design {
                    capture,
                    site_name,
                    out,
                    name,
                    id,
                },
        } => {
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&capture)?)?;
            let id = id.unwrap_or_else(|| cms_themeconv::slugify(&name));
            let report =
                cms_themeconv::design::design_from_capture(&json, &site_name, &out, &id, &name)?;
            for check in &report.safety {
                println!(
                    "  {} {}",
                    if check.passed { "pass" } else { "FAIL" },
                    check.name
                );
            }
            for gap in &report.not_migrated {
                println!("  gap: {gap}");
            }
            println!("wrote {} (report: conversion-report.json)", out.display());
            Ok(())
        }
        Command::Theme {
            command:
                ThemeCommand::Generate {
                    capture,
                    out,
                    name,
                    id,
                },
        } => {
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&capture)?)?;
            let description = cms_themeconv::extract::extract(&json)?;
            let id = id.unwrap_or_else(|| cms_themeconv::slugify(&name));
            let report = cms_themeconv::generate::generate(
                &description,
                &out,
                &id,
                &name,
                serde_json::json!({ "path": "render-capture", "capture": capture.display().to_string() }),
            )?;
            println!("{}", serde_json::to_string_pretty(&description)?);
            for gap in &report.not_migrated {
                println!("  gap: {gap}");
            }
            println!("wrote {} (report: conversion-report.json)", out.display());
            Ok(())
        }
        Command::Migrate => {
            open(&config).await?;
            println!("migrations applied");
            Ok(())
        }
        Command::User {
            command:
                UserCommand::Create {
                    email,
                    name,
                    role,
                    password,
                },
        } => {
            let state = open(&config).await?;
            let generated = password.is_none().then(session::random_token);
            let pw = password.or_else(|| generated.clone()).unwrap_or_default();
            let role = Role::parse(&role).context("unknown role")?;
            let user = users::create(
                &state.pool,
                users::NewUser {
                    email: &email,
                    display_name: &name,
                    role,
                    password: Some(&pw),
                },
            )
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            println!("created {} ({}) {}", user.email, user.role, user.id);
            if let Some(pw) = generated {
                println!("password (shown once): {pw}");
            }
            Ok(())
        }
        Command::Import {
            command: None,
            bundle,
            same_site,
        } => {
            let bundle = bundle.context("pass an export bundle, or `cms import wxr <file>`")?;
            restore(&config, &bundle, same_site).await
        }
        Command::Export { out } => ops::export(config, out).await,
        Command::Backup { command } => ops::backup(config, command).await,
        Command::Reset { confirm } => ops::reset(config, confirm).await,
        Command::Upgrade { postgres, target } => ops::upgrade(config, postgres, target).await,
        Command::Import {
            command:
                Some(ImportCommand::Wxr {
                    file,
                    uploads,
                    users,
                    fetch_media,
                    overwrite,
                    remove_missing,
                    as_email,
                }),
            ..
        } => {
            // The theme decides which page templates exist.
            let renderer = load_theme(&config)
                .map_err(|e| tracing::warn!("theme not loaded ({e:#}); templates won't be matched"))
                .ok()
                .map(|r| Arc::new(r) as Arc<dyn Renderer>);
            let state = open_with(&config, renderer).await?;
            let options = import::Options {
                fetch_media,
                overwrite,
                fetch_hosts: Vec::new(),
                remove_missing,
            };
            let (run_id, report) = import::run_local_with(
                &state,
                as_email.as_deref(),
                &file,
                uploads.as_deref(),
                users.as_deref(),
                options,
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
            print_report(run_id, &report);
            Ok(())
        }
        Command::Import {
            command:
                Some(ImportCommand::Rest {
                    url,
                    user,
                    app_password,
                    out,
                }),
            ..
        } => {
            use cms_core::import::rest::{RestSource, read_site};
            // An operator's own command: a site on this machine or network is fine.
            let src = RestSource {
                site: url,
                user,
                app_password,
                allow_private: true,
            };
            let site = read_site(&src).await.map_err(anyhow::Error::msg)?;
            let file = std::fs::File::create(&out)
                .with_context(|| format!("creating {}", out.display()))?;
            cms_wp::write_wxr(&site.wxr, file)?;
            let count = |t: &str| site.wxr.items.iter().filter(|i| i.post_type == t).count();
            println!(
                "{}: {} posts, {} pages, {} media, {} terms, {} users\nwritten to {}\nnext: cms import wxr {} --fetch-media",
                site.wxr.channel.title,
                count("post"),
                count("page"),
                count("attachment"),
                site.wxr.terms.len(),
                site.wxr.authors.len(),
                out.display(),
                out.display()
            );
            Ok(())
        }
        Command::Import {
            command:
                Some(ImportCommand::Parity {
                    old,
                    new,
                    old_hosts,
                    site_title,
                    max_pages,
                    expected,
                    out,
                }),
            ..
        } => {
            let expected = expected
                .into_iter()
                .map(|p| (p, "expected (--expect)".to_string()))
                .collect();
            let opts = cms_core::import::parity::CrawlOptions {
                max_pages,
                site_title,
                expected,
                ..Default::default()
            };
            parity(&old, &new, old_hosts, &opts, out.as_deref()).await
        }
    }
}

/// `cms import parity`: crawls two running sites; needs no database.
async fn parity(
    old: &str,
    new: &str,
    old_hosts: Vec<String>,
    opts: &cms_core::import::parity::CrawlOptions,
    out: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    use cms_core::import::parity::{HttpFetcher, Site, crawl};
    let host = |u: &str| -> anyhow::Result<String> {
        Ok(url::Url::parse(u)?
            .host_str()
            .context("the address needs a host")?
            .to_string())
    };
    let (old_f, new_f) = (
        HttpFetcher::new(old).map_err(anyhow::Error::msg)?,
        HttpFetcher::new(new).map_err(anyhow::Error::msg)?,
    );
    let mut hosts = vec![host(old)?];
    hosts.extend(old_hosts);
    let old_site = Site {
        fetcher: &old_f,
        hosts,
    };
    let new_site = Site {
        fetcher: &new_f,
        hosts: vec![host(new)?],
    };
    let report = crawl(&old_site, &new_site, opts).await;
    let s = &report.summary;
    println!(
        "{} old URLs: {} reachable, {} missing, {} excluded\nmismatches: title {}, description {}, h1 {}, canonical {}\nbroken links on the new site: {}",
        s.urls,
        s.reachable,
        s.missing,
        s.excluded,
        s.title_mismatches,
        s.description_mismatches,
        s.h1_mismatches,
        s.canonical_mismatches,
        s.broken_links
    );
    for p in report
        .pages
        .iter()
        .filter(|p| p.issues.iter().any(|i| i == "missing"))
        .take(20)
    {
        println!("  missing  {}", p.url);
    }
    for b in report.broken_links.iter().take(20) {
        println!("  broken   {} on {} ({})", b.href, b.on, b.status);
    }
    if let Some(out) = out {
        std::fs::write(out, serde_json::to_vec_pretty(&report)?)
            .with_context(|| format!("writing {}", out.display()))?;
        println!("report: {}", out.display());
    }
    if s.missing > 0 || s.broken_links > 0 {
        anyhow::bail!("{} missing, {} broken links", s.missing, s.broken_links);
    }
    Ok(())
}

/// `cms import <bundle>` / `cms backup restore`: into an empty data root only.
async fn restore(config: &Config, source: &std::path::Path, same_site: bool) -> anyhow::Result<()> {
    let types = load_types(config)?;
    let report = cms_core::ops::restore::restore(
        config,
        &types,
        source,
        &cms_core::ops::restore::Options { same_site },
    )
    .await?;
    let m = &report.manifest;
    println!(
        "restored {} ({} from {}, core {})\n  install    {}{}\n  database   {} rows in {} tables\n  uploads    {}\n  site repo  {}\n  release    {}",
        m.id,
        m.kind,
        m.created_at.format("%Y-%m-%d %H:%M UTC"),
        m.core_version,
        report.install_id,
        if Some(report.install_id) == m.install_id {
            " (same site)"
        } else {
            " (new)"
        },
        report.rows,
        m.tables.len(),
        report.uploads,
        m.site
            .as_ref()
            .map(|s| format!("{} refs", s.refs.len()))
            .unwrap_or_else(|| "none".into()),
        m.active_release
            .as_ref()
            .map(|r| format!(
                "{} (commit {}), artifact re-sealed for this host",
                r.id,
                &r.commit[..r.commit.len().min(12)]
            ))
            .unwrap_or_else(|| "none".into()),
    );
    if !m.excluded_table_data.is_empty() {
        println!(
            "not carried over: {} (sign in again; re-issue MCP tokens)",
            m.excluded_table_data.join(", ")
        );
    }
    if !report.purges_replayed.is_empty() {
        println!(
            "purged again (removed after this snapshot was taken): {}",
            report.purges_replayed.join(", ")
        );
    }
    for w in &m.warnings {
        println!("warning from the snapshot: {w}");
    }
    Ok(())
}

/// Connects, migrates and returns the app state.
async fn open(config: &Config) -> anyhow::Result<AppState> {
    open_with(config, None).await
}

/// Like [`open`], with the public renderer (the theme) for `serve`.
async fn open_with(
    config: &Config,
    renderer: Option<Arc<dyn Renderer>>,
) -> anyhow::Result<AppState> {
    let types = load_types(config)?;
    let root = config.data_root();
    root.ensure_layout(config.require_mount)?;
    let pool = db::connect(&config.database_url).await?;
    db::migrate(&pool, &types).await?;
    // Refuse to run on a mix of stores from different installs, or on an empty
    // store next to populated ones (ADR-013).
    install::check(&pool, &root).await?;
    let state = match renderer {
        Some(r) => AppState::with_renderer(config.clone(), pool, types, r),
        None => AppState::new(config.clone(), pool, types),
    };
    // Permalink settings (E04-10) apply to every route this process computes.
    cms_core::site_settings::load_permalinks(&state).await?;
    Ok(state)
}

async fn init(config: Config) -> anyhow::Result<()> {
    let state = open(&config).await?;
    let root = config.data_root();
    let id = install::check(&state.pool, &root).await?;
    if let Some(marked) = install::site_marker(&root) {
        // `check` already proved the marker matches the install.
        println!(
            "already initialised: install {marked}, site at {}",
            root.site().display()
        );
        return Ok(());
    }
    let theme = config.themes_dir.join(&config.theme);
    let site = site_repo::init(&root.site(), &config.site_template_dir, &theme)?;
    install::mark_site(&state.pool, &root, id).await?;
    println!(
        "initialised install {id}\n  data root  {}\n  site repo  {} (commit {})",
        root.root().display(),
        site.path.display(),
        &site.commit[..12]
    );
    Ok(())
}

/// A tiny HTTP/1.0 probe, so images need no curl.
async fn healthcheck(addr: &str) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = addr
        .replace("0.0.0.0", "127.0.0.1")
        .replace("[::]", "[::1]");
    let probe = async {
        let mut stream = tokio::net::TcpStream::connect(&addr).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await?;
        let mut head = [0u8; 12];
        stream.read_exact(&mut head).await?;
        anyhow::Ok(head)
    };
    let head = tokio::time::timeout(std::time::Duration::from_secs(5), probe)
        .await
        .context("timed out")??;
    if head.starts_with(b"HTTP/1.") && &head[9..12] == b"200" {
        Ok(())
    } else {
        anyhow::bail!("unhealthy: {}", String::from_utf8_lossy(&head))
    }
}

/// `cms contracts diff` (E08-10).
async fn contracts(config: Config, command: ContractsCommand) -> anyhow::Result<()> {
    use cms_core::extension::contracts;
    let ContractsCommand::Diff { from, to } = command;
    let core = config.schemas_dir.clone();
    let old = match from {
        Some(p) => contracts::load_registry(&core, &p)?,
        None => {
            let state = open(&config).await?;
            match cms_core::releases::active(&state.pool).await? {
                Some(r) => contracts::load_registry(
                    &core,
                    &config.data_root().releases().join(&r.commit_sha),
                )?,
                None => {
                    println!("no active release: every contract is new");
                    serde_json::json!({})
                }
            }
        }
    };
    let new = contracts::load_registry(&core, &to.unwrap_or_else(|| config.data_root().site()))?;
    let findings = contracts::diff(&old, &new);
    for f in &findings {
        println!("{f}");
    }
    let breaking = findings.iter().filter(|f| f.breaking).count();
    if breaking > 0 {
        anyhow::bail!("{breaking} breaking contract change(s)");
    }
    println!("compatible ({} change(s))", findings.len());
    Ok(())
}

/// `cms module`: installed modules and their retention (E08-06).
async fn module(config: Config, command: ModuleCommand) -> anyhow::Result<()> {
    use cms_core::extension::lifecycle::{self, Retention};
    let state = open(&config).await?;
    match command {
        ModuleCommand::List => {
            let rows = lifecycle::installs(&state.pool).await?;
            if rows.is_empty() {
                println!("no modules installed");
            }
            for (module, version, status, retention) in rows {
                println!("{module}  {version}  {status}  data: {retention}");
            }
        }
        ModuleCommand::Retention {
            module,
            choice,
            confirm,
        } => {
            let retention = Retention::parse(&choice).expect("checked by clap");
            if retention == Retention::Purge {
                let typed = match confirm {
                    Some(c) => c,
                    None => {
                        use std::io::{BufRead, Write};
                        eprintln!(
                            "With purge, the release that removes {module} erases its data for good: \
                             every item of its types, their history, and its jobs, email and settings. \
                             Backups taken before keep a copy for {} days (CMS_PURGE_GRACE_DAYS), \
                             then they're rewritten without it.\n\nType the module id ({module}) to continue:",
                            config.purge_grace_days
                        );
                        std::io::stderr().flush().ok();
                        let mut line = String::new();
                        std::io::stdin().lock().read_line(&mut line)?;
                        line
                    }
                };
                if typed.trim() != module {
                    anyhow::bail!(
                        "you typed {:?}, not {module}; nothing was changed",
                        typed.trim()
                    );
                }
            }
            lifecycle::set_retention(&state.pool, &module, retention)
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
            cms_core::audit::record(
                &state.pool,
                None,
                "module.retention",
                Some(&module),
                serde_json::json!({ "retention": choice }),
            )
            .await?;
            let what = match retention {
                Retention::Keep => "kept",
                Retention::Purge => "purged",
            };
            println!("{module}: its data will be {what} when a release removes it");
        }
    }
    Ok(())
}

async fn domain(config: Config, command: DomainCommand) -> anyhow::Result<()> {
    let state = open(&config).await?;
    let fail = |e: cms_core::ApiError| {
        let fields: Vec<String> = e.fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        anyhow::anyhow!("{} {}", e.message, fields.join("; "))
    };
    match command {
        DomainCommand::Change { from } => {
            let change = cms_core::domain::start(&state, &from, None)
                .await
                .map_err(fail)?;
            println!(
                "{} now redirects to {}; rewriting links…",
                change.old_host, change.new_base
            );
            let payload = serde_json::to_vec(&serde_json::json!({ "change_id": change.id }))?;
            cms_core::domain::run_job(&state, &payload)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
            let done = cms_core::domain::get(&state.pool, change.id)
                .await?
                .context("the change disappeared")?;
            println!(
                "done: {} items scanned, {} rewritten, {} links",
                done.items_scanned, done.items_rewritten, done.links_rewritten
            );
        }
        DomainCommand::Status => {
            for c in cms_core::domain::list(&state.pool).await? {
                println!(
                    "{}  {} -> {}  {}  {} items, {} rewritten, {} links",
                    c.created_at.format("%Y-%m-%d %H:%M"),
                    c.old_host,
                    c.new_base,
                    c.status,
                    c.items_scanned,
                    c.items_rewritten,
                    c.links_rewritten
                );
            }
        }
    }
    Ok(())
}

/// The core schemas, `<site>/schemas/` and every `<site>/modules/*/schemas/`.
fn site_schema_dirs(config: &Config, site: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut dirs = vec![config.schemas_dir.clone()];
    let Some(site) = site else {
        return dirs;
    };
    if site.join("schemas").is_dir() {
        dirs.push(site.join("schemas"));
    }
    if let Ok(entries) = std::fs::read_dir(site.join("modules")) {
        let mut module_schemas: Vec<_> = entries
            .flatten()
            .map(|e| e.path().join("schemas"))
            .filter(|p| p.is_dir())
            .collect();
        module_schemas.sort();
        dirs.extend(module_schemas);
    }
    dirs
}

/// `cms codegen`: writes `<site>/site-types` (E03-05).
fn codegen(config: &Config, site: &std::path::Path, sdk_path: String) -> anyhow::Result<()> {
    let dirs = site_schema_dirs(config, Some(site));
    let dirs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
    let types = TypeRegistry::load_dirs(&dirs)?;
    let types: Vec<_> = types.all().iter().map(|t| t.as_ref().clone()).collect();
    let out = site.join("site-types");
    let files =
        cms_schema::codegen::generate(&types, &out, &cms_schema::codegen::Options { sdk_path })
            .with_context(|| format!("writing {}", out.display()))?;
    println!("{}: {} files", out.display(), files.len());
    Ok(())
}

/// `cms codegen-ts`: writes the admin's TypeScript types (E03-06).
fn codegen_ts(
    config: &Config,
    site: Option<&std::path::Path>,
    out: &std::path::Path,
) -> anyhow::Result<()> {
    let dirs = site_schema_dirs(config, site);
    let dirs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
    let types = TypeRegistry::load_dirs(&dirs)?;
    let types: Vec<_> = types.all().iter().map(|t| t.as_ref().clone()).collect();
    let text = cms_schema::admin::typescript(&types);
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out, text).with_context(|| format!("writing {}", out.display()))?;
    println!("{}: {} types", out.display(), types.len());
    Ok(())
}

/// Core schemas plus each configured module's `schemas/`.
fn load_types(config: &Config) -> anyhow::Result<TypeRegistry> {
    let mut dirs = vec![config.schemas_dir.clone()];
    if let Some(modules) = &config.modules_dir {
        let entries = std::fs::read_dir(modules)
            .with_context(|| format!("reading modules dir {}", modules.display()))?;
        let mut module_schemas: Vec<_> = entries
            .flatten()
            .map(|e| e.path().join("schemas"))
            .filter(|p| p.is_dir())
            .collect();
        module_schemas.sort();
        dirs.extend(module_schemas);
    }
    let dirs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
    TypeRegistry::load_dirs(&dirs)
}

/// Compiles (or loads from the `.cwasm` cache) the configured modules and makes
/// them live. Without `modules_dir` there are no modules.
async fn install_modules(config: &Config, state: &AppState) -> anyhow::Result<()> {
    let Some(dir) = config.modules_dir.clone() else {
        return Ok(());
    };
    let root = config.data_root();
    let runtime = tokio::task::spawn_blocking(move || {
        let cache = cms_host::CwasmCache::in_data_root(&root)?;
        anyhow::Ok(cms_host::WasmRuntime::load_dir(
            &dir,
            Some(&cache),
            "local",
        )?)
    })
    .await??;
    let ids: Vec<String> = runtime.manifests().into_iter().map(|m| m.id).collect();
    state.install_runtime(Arc::new(runtime)).map_err(|errors| {
        anyhow::anyhow!(
            "the modules' manifests are invalid:\n{}",
            errors
                .iter()
                .map(|e| format!("- {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;
    tracing::info!(modules = ?ids, "modules loaded");
    Ok(())
}

async fn serve(config: Config, role: &str) -> anyhow::Result<()> {
    // Load the theme first: a broken theme should fail before touching the database.
    let renderer = load_theme(&config)?;
    let state = open_with(&config, Some(Arc::new(renderer))).await?;
    // Warnings and errors outlive the process, for the diagnose tools (E12-13).
    cms_core::diagnostics::persist(state.pool.clone());
    // A fresh install gets its wizard setup code now, before any request (E07-09).
    cms_core::wizard::prepare(&state).await?;
    install_modules(&config, &state).await?;
    // Releases: fail interrupted deploys, load the active release, then follow
    // deploys and rollbacks made by other processes.
    state.set_release_loader(Arc::new(cms_deploy::SiteLoader));
    releases::recover(&state).await?;
    let _release_listener = releases::listen(state.clone());
    let worker = (role != "web").then(|| {
        cms_core::jobs::worker::spawn(
            state.clone(),
            cms_core::jobs::worker::WorkerConfig::default(),
        )
    });
    let result = if role == "jobs" {
        tracing::info!("running the job worker only");
        server::shutdown_signal().await;
        Ok(())
    } else {
        // Page, fragment and query caches (E15; `CMS_PAGE_CACHE` etc. turn tiers off).
        cms_core::cache::Caches::enable(&state);
        let listener = tokio::net::TcpListener::bind(&config.bind)
            .await
            .with_context(|| format!("binding {}", config.bind))?;
        tracing::info!(addr = %config.bind, base = %config.base_url, role, "serving");
        let previews = cms_core::preview::router(state.clone(), Arc::new(PreviewOpener))?;
        server::serve(listener, server::app(state).merge(previews)).await
    };
    if let Some((stop, handle)) = worker {
        let _ = stop.send(true);
        let _ = handle.await;
    }
    Ok(result?)
}

async fn list_emails(config: Config, limit: i64) -> anyhow::Result<()> {
    let state = open(&config).await?;
    let emails = cms_core::email::list(&state.pool, limit).await?;
    if emails.is_empty() {
        println!("no email yet");
    }
    for e in emails {
        println!(
            "{}  {:<8}  {:<30}  {}  {}",
            e.created_at.format("%Y-%m-%d %H:%M:%S"),
            e.status,
            e.template,
            e.to_addr,
            e.data
        );
    }
    Ok(())
}

/// Opens change-request previews (E11-06): the preview schema with the bundle's
/// types, theme and modules, served under `/preview/<cr>/`.
struct PreviewOpener;

impl cms_core::preview::PreviewFactory for PreviewOpener {
    fn open<'a>(
        &'a self,
        main: &'a AppState,
        change_request: &'a str,
        bundle: &'a std::path::Path,
    ) -> cms_core::extension::RuntimeFuture<'a, anyhow::Result<AppState>> {
        Box::pin(async move {
            let main_config = &main.config;
            let mut dirs = vec![main_config.schemas_dir.clone()];
            if bundle.join("schemas").is_dir() {
                dirs.push(bundle.join("schemas"));
            }
            let modules = bundle.join("modules");
            if let Ok(entries) = std::fs::read_dir(&modules) {
                let mut module_schemas: Vec<_> = entries
                    .flatten()
                    .map(|e| e.path().join("schemas"))
                    .filter(|p| p.is_dir())
                    .collect();
                module_schemas.sort();
                dirs.extend(module_schemas);
            }
            let refs: Vec<&std::path::Path> = dirs.iter().map(|d| d.as_path()).collect();
            let types = TypeRegistry::load_dirs(&refs)?;
            let url = main_config
                .preview_database_url
                .clone()
                .unwrap_or_else(|| main_config.database_url.clone());
            let pool = cms_core::preview::connect_schema(&url, change_request).await?;
            let mut config = main_config.clone();
            config.base_url = format!("{}/preview/{change_request}", main_config.base());
            config.modules_dir = None;
            let theme_dir = if bundle.join("theme").is_dir() {
                bundle.join("theme")
            } else {
                main_config.themes_dir.join(&main_config.theme)
            };
            let renderer = cms_theme::ThemeRenderer::load(&theme_dir)
                .with_context(|| format!("loading theme {}", theme_dir.display()))?;
            let state = AppState::with_renderer(config, pool, types, Arc::new(renderer));
            if bundle.join("theme").is_dir() {
                state.set_theme_dir(theme_dir.clone());
            }
            if modules.is_dir() {
                let root = main_config.data_root();
                let release = format!("preview-{change_request}");
                let runtime = tokio::task::spawn_blocking(move || {
                    let cache = cms_host::CwasmCache::in_data_root(&root)?;
                    anyhow::Ok(cms_host::WasmRuntime::load_dir(
                        &modules,
                        Some(&cache),
                        &release,
                    )?)
                })
                .await??;
                state.install_runtime(Arc::new(runtime)).map_err(|errors| {
                    anyhow::anyhow!(
                        "the preview's manifests are invalid: {}",
                        errors
                            .iter()
                            .map(|e| e.to_string())
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                })?;
            }
            Ok(state)
        })
    }
}

fn load_theme(config: &Config) -> anyhow::Result<cms_theme::ThemeRenderer> {
    let theme_dir = config.themes_dir.join(&config.theme);
    cms_theme::ThemeRenderer::load(&theme_dir)
        .with_context(|| format!("loading theme {}", theme_dir.display()))
}

fn print_report(run_id: impl std::fmt::Display, report: &Report) {
    println!("import {run_id} finished");
    for (key, n) in &report.counts {
        println!("  {key:<20} {n}");
    }
    if !report.items.is_empty() {
        println!("\nneeds review ({}):", report.items.len());
        for item in &report.items {
            println!("  {} [{} {}]", item.title, item.wp_type, item.wp_id);
            for w in &item.warnings {
                println!("    - {}", w.message);
            }
        }
    }
    if !report.skipped.is_empty() {
        println!("\nskipped:");
        for s in &report.skipped {
            println!("  {} [{}]: {}", s.title, s.wp_id, s.reason);
        }
    }
    if !report.media_failures.is_empty() {
        println!("\nmedia not imported:");
        for m in &report.media_failures {
            println!("  {}: {}", m.url, m.reason);
        }
    }
    if !report.users_created.is_empty() {
        println!("\naccounts created (they need a password reset to sign in):");
        for u in &report.users_created {
            println!("  {} ({})", u.email, u.display_name);
        }
    }
}

async fn release(config: Config, command: ReleaseCommand) -> anyhow::Result<()> {
    let api = |e: cms_core::ApiError| anyhow::anyhow!("{}", e.message);
    let renderer = load_theme(&config)
        .ok()
        .map(|r| Arc::new(r) as Arc<dyn Renderer>);
    let state = open_with(&config, renderer).await?;
    state.set_release_loader(Arc::new(cms_deploy::SiteLoader));
    match command {
        ReleaseCommand::List => {
            for r in releases::timeline(&state.pool, 50).await? {
                let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                let commit = s("commit_sha");
                println!(
                    "{}  {:<11}  {}  {}{}",
                    s("id"),
                    s("status"),
                    &commit[..commit.len().min(12)],
                    s("created_at"),
                    r.get("rollback_reason")
                        .and_then(|v| v.as_str())
                        .or(r.get("failure").and_then(|v| v.as_str()))
                        .map(|why| format!("  ({why})"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        ReleaseCommand::Activate {
            dir,
            token,
            email,
            password,
            title,
            confirm_purge,
        } => {
            let manifest = releases::install_artifact(&state, &dir).map_err(api)?;
            let commit = manifest.commit.clone();
            let short = &commit[..commit.len().min(12)];
            let token = match token {
                Some(t) => t,
                None => {
                    let (Some(email), Some(password)) = (email, password) else {
                        anyhow::bail!(
                            "pass --token, or --email and --password of an admin to approve it here"
                        );
                    };
                    let title = title.unwrap_or_else(|| format!("Local release {short}"));
                    let cr = change_requests::create(&state.pool, &title, None)
                        .await
                        .map_err(api)?;
                    change_requests::set_artifact(
                        &state.pool,
                        &cr.id,
                        &commit,
                        &manifest.artifact_hash(),
                    )
                    .await
                    .map_err(api)?;
                    releases::approval::mint_with_password(
                        &state,
                        &email,
                        &password,
                        &cr.id,
                        &confirm_purge,
                    )
                    .await
                    .map_err(api)?
                    .token
                }
            };
            // This process exits after activating; the serving processes take
            // over monitoring when NOTIFY reaches them.
            let options = DeployOptions {
                monitor: Some(MonitorConfig {
                    window: std::time::Duration::ZERO,
                    ..MonitorConfig::default()
                }),
                ..DeployOptions::default()
            };
            let id = releases::deploy(&state, &token, Some(&commit), &options)
                .await
                .map_err(api)?;
            println!("release {id} active (commit {short})");
            Ok(())
        }
    }
}

async fn token(config: Config, command: TokenCommand) -> anyhow::Result<()> {
    use cms_core::mcp::tokens;
    let state = open(&config).await?;
    let user_by_email = |email: String| {
        let pool = state.pool.clone();
        async move {
            users::find_by_email(&pool, &email)
                .await?
                .with_context(|| format!("no user {email}"))
        }
    };
    match command {
        TokenCommand::Create {
            email,
            scopes,
            name,
            role,
            days,
        } => {
            let user = user_by_email(email).await?;
            let user_role = Role::parse(&user.role).context("unknown role")?;
            let fail = |e: cms_core::ApiError| {
                let fields: Vec<String> =
                    e.fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                anyhow::anyhow!("{} {}", e.message, fields.join("; "))
            };
            let created = tokens::create(
                &state.pool,
                user.id,
                user_role,
                tokens::NewToken {
                    name: &name,
                    role: role.as_deref().and_then(Role::parse),
                    scopes: tokens::parse_scopes(&scopes).map_err(fail)?,
                    days: Some(days),
                },
            )
            .await
            .map_err(fail)?;
            cms_core::audit::record(
                &state.pool,
                Some(user.id),
                "mcp.token_created",
                Some(&created.info.id.to_string()),
                serde_json::json!({ "role": created.info.role, "scopes": created.info.scopes, "via": "cli" }),
            )
            .await?;
            println!("{}", created.token);
            eprintln!(
                "token {} for {} (role {}, scopes {}, expires {}). Shown once.",
                created.info.id,
                user.email,
                created.info.role,
                created.info.scopes.join(","),
                created.info.expires_at
            );
        }
        TokenCommand::List { email } => {
            let user = user_by_email(email).await?;
            for t in tokens::list(&state.pool, user.id).await? {
                let state_label = if t.revoked_at.is_some() {
                    "revoked"
                } else if t.expires_at <= chrono::Utc::now() {
                    "expired"
                } else {
                    "active"
                };
                println!(
                    "{}  {:8} …{}  {:7} {}  expires {}  {}",
                    t.id,
                    state_label,
                    t.hint,
                    t.role,
                    t.scopes.join(","),
                    t.expires_at,
                    t.name
                );
            }
        }
        TokenCommand::Revoke { id } => {
            let id: uuid::Uuid = id.parse().context("the token id is a UUID")?;
            if tokens::revoke(&state.pool, id).await? {
                cms_core::audit::record(
                    &state.pool,
                    None,
                    "mcp.token_revoked",
                    Some(&id.to_string()),
                    serde_json::json!({ "via": "cli" }),
                )
                .await?;
                println!("revoked {id}");
            } else {
                anyhow::bail!("no active token {id}");
            }
        }
    }
    Ok(())
}
