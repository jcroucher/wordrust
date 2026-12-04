//! The WordPress (WXR) importer.
//!
//! A run goes through phases: parse → authors → terms → media → content →
//! links. Every object it creates is recorded in `import_id_map` under the old
//! site's address (with the WordPress `guid`, never rewritten), so a re-run
//! updates instead of duplicating, and leaves alone anything edited since
//! (unless `overwrite` is set). Progress and the report are kept in
//! `import_runs`; the admin polls them.
//!
//! What goes where comes from the mapping plan ([`plan`]): the migration's
//! edited plan for a dry run, or [`plan::unreviewed_plan`] (no extra data) for
//! a one-shot import. A dry run writes into a staging schema and logs its
//! progress in the main one.
//!
//! Content conversion is `cms-wp`'s job; this module maps the result onto the
//! objects service, media storage, terms and routes.

mod content;
pub(crate) mod links;
pub mod migration;
pub mod parity;
pub mod plan;
pub mod plugins;
pub mod report;
pub mod rest;
pub mod sources;
pub mod urls;

use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use cms_wp::wxr::{Item, Wxr};
use cms_wp::{Attachment, AttachmentIndex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use self::content::{Lookup, MediaRef, PAGE, Plan, Target};
use self::links::OldSite;
use self::plan::{Action, MappingPlan};
use self::report::{ItemReport, RedirectEntry, Report, UserCreated, note};
use crate::auth::Role;
use crate::error::{ApiError, ApiResult};
use crate::objects::{self, Actor};
use crate::routes::{self, RedirectTarget};
use crate::state::AppState;
use crate::{media, terms, users};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Options {
    /// Fetch media missing from the uploads copy from the original site.
    pub fetch_media: bool,
    /// Replace items edited since the last import.
    pub overwrite: bool,
    /// Hosts besides the old site's own that media may be fetched from
    /// (a CDN or bucket the site offloaded its uploads to).
    #[serde(default)]
    pub fetch_hosts: Vec<String>,
    /// Items an earlier import created that the export no longer has (deleted
    /// on the old site) go to the trash, unless edited here (delta imports).
    #[serde(default)]
    pub remove_missing: bool,
}

/// What to import.
#[derive(Debug, Clone)]
pub struct Input {
    pub wxr: PathBuf,
    pub uploads: Option<Uploads>,
    pub options: Options,
    /// The mapping plan; `None` takes [`plan::unreviewed_plan`] for the export.
    pub plan: Option<MappingPlan>,
    /// Accounts with their password hashes (WXR has none).
    pub users: Option<UsersSource>,
    /// The old site's settings the import uses ([`WP_OPTIONS`]), when known:
    /// read from the dump when `None`.
    pub wp_options: Option<std::collections::BTreeMap<String, String>>,
    /// What the T0 plugin importers found (E16c): read from the dump when
    /// `None` and the accounts come from one.
    pub plugins: Option<plugins::Found>,
}

/// The WordPress options an import reads from a dump.
pub const WP_OPTIONS: &[&str] = &["show_on_front", "page_on_front", "page_for_posts"];

/// Where the accounts come from.
#[derive(Debug, Clone)]
pub enum UsersSource {
    /// A `mysqldump` of the WordPress database (read as data, never run).
    Dump(PathBuf),
    /// A CSV: `user_login,user_email,user_pass[,role][,display_name]`.
    Csv(PathBuf),
}

impl UsersSource {
    /// A dump or a CSV, by the file's first line.
    pub fn detect(path: &Path) -> std::io::Result<Self> {
        use std::io::BufRead;
        let file = std::fs::File::open(path)?;
        let mut first = String::new();
        std::io::BufReader::new(file).read_line(&mut first)?;
        Ok(
            if first.to_ascii_lowercase().contains("user_login") && first.contains(',') {
                UsersSource::Csv(path.to_path_buf())
            } else {
                UsersSource::Dump(path.to_path_buf())
            },
        )
    }

    pub fn kind(&self) -> &'static str {
        match self {
            UsersSource::Dump(_) => "dump",
            UsersSource::Csv(_) => "csv",
        }
    }

    /// The site options in a dump ([`WP_OPTIONS`]); none from a CSV (blocking).
    pub fn options(&self) -> std::collections::BTreeMap<String, String> {
        match self {
            UsersSource::Dump(p) => std::fs::File::open(p)
                .ok()
                .and_then(|f| cms_wp::dump::read_options(BufReader::new(f), WP_OPTIONS).ok())
                .unwrap_or_default(),
            UsersSource::Csv(_) => Default::default(),
        }
    }

    /// Reads the accounts (blocking).
    pub fn read(&self) -> Result<Vec<cms_wp::dump::WpUser>, String> {
        let open = |p: &Path| {
            std::fs::File::open(p)
                .map(BufReader::new)
                .map_err(|e| format!("Can't open the users file: {e}."))
        };
        match self {
            UsersSource::Dump(p) => cms_wp::dump::read_users(open(p)?),
            UsersSource::Csv(p) => cms_wp::dump::read_users_csv(open(p)?),
        }
        .map_err(|e| format!("Couldn't read the users: {e}."))
    }
}

/// A copy of `wp-content/uploads`.
#[derive(Debug, Clone)]
pub enum Uploads {
    Dir(PathBuf),
    /// A zip, extracted into the run's [`work_dir`] when the run starts.
    Zip(PathBuf),
}

/// Where the server keeps a run's uploaded files while it runs.
pub fn work_dir(state: &AppState, run_id: Uuid) -> PathBuf {
    state
        .config
        .data_dir
        .join("imports")
        .join(run_id.to_string())
}

/// Records a new run (`id` from [`Uuid::now_v7`]).
pub async fn create_run(
    pool: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    actor: Uuid,
    source: &str,
    options: &Options,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO import_runs (id, source, status, options, actor, progress)
         VALUES ($1, $2, 'queued', $3, $4, $5)",
    )
    .bind(id)
    .bind(source)
    .bind(json!(options))
    .bind(actor)
    .bind(json!({ "done": 0, "total": 0, "phase": "queued" }))
    .execute(pool)
    .await?;
    Ok(())
}

/// Runs an import in the background. The run's [`work_dir`] (uploaded files,
/// the extracted zip) is removed when it finishes, whatever happened.
pub fn spawn(state: AppState, actor: Actor, run_id: Uuid, input: Input) {
    tokio::spawn(async move {
        let worker = {
            let state = state.clone();
            tokio::spawn(async move { run(&state, actor, run_id, &input).await })
        };
        if let Err(e) = worker.await {
            // `run` records its own errors; only a panic gets here.
            tracing::error!(%run_id, error = %e, "import task panicked");
            let _ = finish(
                &state.pool,
                run_id,
                "failed",
                None,
                Some("The import crashed."),
            )
            .await;
        }
        let _ = tokio::fs::remove_dir_all(work_dir(&state, run_id)).await;
    });
}

/// Runs an import to completion and records the outcome on the run.
pub async fn run(
    state: &AppState,
    actor: Actor,
    run_id: Uuid,
    input: &Input,
) -> Result<Report, String> {
    run_logged(state, &state.pool, actor, run_id, input).await
}

/// Like [`run`], writing content through `state` (a staging schema for a dry
/// run) while the run's row lives in `log` (the main schema, where the admin
/// polls it).
pub async fn run_logged(
    state: &AppState,
    log: &PgPool,
    actor: Actor,
    run_id: Uuid,
    input: &Input,
) -> Result<Report, String> {
    let result = Importer::run(state, log, actor, run_id, input).await;
    let outcome = match &result {
        Ok(report) => finish(log, run_id, "done", Some(report), None).await,
        Err(message) => {
            tracing::warn!(%run_id, %message, "import failed");
            finish(log, run_id, "failed", None, Some(message)).await
        }
    };
    if let Err(e) = outcome {
        tracing::error!(%run_id, error = %e, "couldn't record the import outcome");
    }
    result
}

async fn finish(
    pool: &PgPool,
    run_id: Uuid,
    status: &str,
    report: Option<&Report>,
    error: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE import_runs
            SET status = $2, finished_at = now(), error = $3,
                report = coalesce($4, report),
                progress = progress || jsonb_build_object('phase', $2::text)
          WHERE id = $1",
    )
    .bind(run_id)
    .bind(status)
    .bind(error)
    .bind(report.map(|r| json!(r)))
    .execute(pool)
    .await?;
    Ok(())
}

/// One run, as the API returns it.
pub async fn get_run(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(
                  'id', r.id, 'status', r.status, 'progress', r.progress,
                  'report', r.report, 'error', r.error, 'source', r.source,
                  'options', r.options, 'started_at', r.started_at,
                  'finished_at', r.finished_at)
           FROM import_runs r WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Recent runs, newest first, with counts but not the full report.
pub async fn list_runs(pool: &PgPool) -> sqlx::Result<Vec<Value>> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(
                  'id', r.id, 'status', r.status, 'progress', r.progress,
                  'report', jsonb_build_object('counts', coalesce(r.report->'counts', '{}'::jsonb)),
                  'error', r.error, 'source', r.source, 'started_at', r.started_at,
                  'finished_at', r.finished_at)
           FROM import_runs r ORDER BY r.started_at DESC, r.id DESC LIMIT 50",
    )
    .fetch_all(pool)
    .await
}

/// What else an `import_id_map` row records about an imported item.
#[derive(Default)]
struct Details<'a> {
    /// The object's version as imported (a later edit changes it).
    version: Option<i64>,
    /// Hash of what was written, to skip unchanged items on a re-run.
    hash: Option<&'a str>,
    /// The WordPress `guid`, kept as it was.
    guid: Option<&'a str>,
    /// The import created the target (rather than matching an existing one).
    created: bool,
}

/// What [`Importer::write`] records with the object it writes.
struct Keep<'a> {
    wp_type: &'a str,
    hash: &'a str,
    ext: &'a Map<String, Value>,
    created: bool,
}

/// A row of `import_id_map`.
struct Mapped {
    target_type: String,
    target_id: Uuid,
    imported_version: Option<i32>,
    input_hash: Option<String>,
}

struct Importer<'a> {
    state: &'a AppState,
    /// Where the run's row is (the main schema).
    log: &'a PgPool,
    plan: MappingPlan,
    /// WordPress taxonomy → target taxonomy, from the plan.
    taxonomy_map: HashMap<String, String>,
    /// Reusable blocks: id → content.
    reusable: HashMap<u64, String>,
    /// Section types the theme offers in page sections.
    section_types: Vec<String>,
    actor: Actor,
    run_id: Uuid,
    input: &'a Input,
    /// The uploads copy as a directory (a zip is extracted first).
    uploads_dir: Option<PathBuf>,
    /// The old site's address: the key for `import_id_map`.
    source: String,
    site_title: String,
    old_site: OldSite,
    report: Report,
    done: u64,
    total: u64,
    authors: HashMap<String, Uuid>,
    terms: HashMap<(String, String), Uuid>,
    media_by_wp: HashMap<u64, MediaRef>,
    media_by_upload: HashMap<String, MediaRef>,
    old_paths: HashMap<String, (String, u64)>,
    /// Pages the export links as `?page_id=` (WordPress does for some, e.g.
    /// a Cyrillic slug): the path WordPress also serves them at.
    page_paths: HashMap<u64, String>,
    targets: HashMap<(String, u64), Target>,
    attachments: AttachmentIndex,
    /// Where media may be fetched from.
    fetch_hosts: sources::FetchHosts,
    /// What the T0 plugin importers found (E16c), if anything.
    plugins: Option<plugins::Found>,
    /// Contact Form 7 form id → the form it became.
    forms_by_cf7: std::collections::BTreeMap<u64, String>,
}

impl<'a> Importer<'a> {
    async fn run(
        state: &'a AppState,
        log: &'a PgPool,
        actor: Actor,
        run_id: Uuid,
        input: &'a Input,
    ) -> Result<Report, String> {
        sqlx::query("UPDATE import_runs SET status = 'running' WHERE id = $1")
            .bind(run_id)
            .execute(log)
            .await
            .map_err(internal)?;
        let uploads_dir = match &input.uploads {
            None => None,
            Some(Uploads::Dir(d)) => Some(d.clone()),
            Some(Uploads::Zip(zip)) => {
                sqlx::query("UPDATE import_runs SET progress = $2 WHERE id = $1")
                    .bind(run_id)
                    .bind(json!({ "done": 0, "total": 0, "phase": "unpacking" }))
                    .execute(log)
                    .await
                    .map_err(internal)?;
                let zip = zip.clone();
                let dest = work_dir(state, run_id).join("uploads");
                let out = dest.clone();
                tokio::task::spawn_blocking(move || sources::extract_zip(&zip, &out))
                    .await
                    .map_err(internal)??;
                Some(dest)
            }
        };
        let wxr = parse(&input.wxr).await?;
        adopt_site_identity(&state.pool, &wxr)
            .await
            .map_err(internal)?;
        let source = source_key(&wxr);
        sqlx::query("UPDATE import_runs SET source = $2 WHERE id = $1")
            .bind(run_id)
            .bind(&source)
            .execute(log)
            .await
            .map_err(internal)?;
        // The plugin importers read the dump the accounts come from, unless
        // a migration already did (and kept what they found).
        let found = match (&input.plugins, &input.users) {
            (Some(f), _) => Some(f.clone()),
            (None, Some(UsersSource::Dump(path))) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || plugins::Found::read_file(&path))
                    .await
                    .map_err(internal)?
                    .map_err(|e| format!("The database dump can't be read: {e}."))
                    .map(Some)?
            }
            _ => None,
        }
        .filter(|f| !f.is_empty());
        let plan = match &input.plan {
            Some(p) => p.clone(),
            None => {
                let mut p = plan::unreviewed_plan(
                    &cms_wp::inventory::Inventory::from_wxr(&wxr),
                    &state.types(),
                );
                if let Some(f) = &found {
                    f.apply_to_plan(&mut p, &state.types());
                }
                p
            }
        };
        let taxonomy_map: HashMap<String, String> = plan
            .taxonomies
            .iter()
            .filter(|r| r.action == Action::Import)
            .filter_map(|r| Some((r.from.clone(), r.to.clone()?)))
            .collect();
        let content_items = wxr
            .items
            .iter()
            .filter(|i| target_type(&plan, &i.post_type).is_some())
            .count();
        let attachments = wxr.items_of_type("attachment").count();
        let reusable = wxr
            .items_of_type("wp_block")
            .map(|i| (i.post_id, i.content.clone()))
            .collect();
        let offered = state.renderer().page_sections();
        // `{items: [{type, name, …}], colors}` from the theme.
        let section_types = offered["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["type"].as_str().map(str::to_string))
            .collect();
        let mut me = Importer {
            state,
            log,
            plan,
            taxonomy_map,
            reusable,
            section_types,
            actor,
            run_id,
            input,
            uploads_dir,
            old_site: OldSite::new([
                wxr.channel.base_site_url.as_str(),
                wxr.channel.base_blog_url.as_str(),
                wxr.channel.link.as_str(),
            ]),
            site_title: wxr.channel.title.clone(),
            source,
            report: Report::default(),
            done: 0,
            total: (wxr.authors.len() + wxr.terms.len() + attachments + content_items) as u64,
            authors: HashMap::new(),
            terms: HashMap::new(),
            media_by_wp: HashMap::new(),
            media_by_upload: HashMap::new(),
            old_paths: HashMap::new(),
            page_paths: HashMap::new(),
            targets: HashMap::new(),
            attachments: AttachmentIndex::from_items(&wxr.items),
            plugins: found,
            forms_by_cf7: Default::default(),
            fetch_hosts: sources::FetchHosts::new(
                [
                    wxr.channel.base_site_url.as_str(),
                    wxr.channel.base_blog_url.as_str(),
                    wxr.channel.link.as_str(),
                ]
                .into_iter()
                .chain(input.options.fetch_hosts.iter().map(String::as_str)),
            ),
        };
        me.import_users().await?;
        me.import_authors(&wxr).await?;
        me.import_terms(&wxr).await?;
        me.import_media(&wxr).await?;
        me.import_forms().await?;
        me.import_content(&wxr).await?;
        if me.input.options.remove_missing {
            me.remove_missing(&wxr).await?;
        }
        me.import_menus(&wxr).await?;
        me.import_reading().await?;
        me.import_plugins().await?;
        me.import_store().await?;
        me.report.counts.entry("redirects".into()).or_insert(0);
        Ok(me.report)
    }

    /// Forms and their messages from the plugin importers, before the content
    /// (its CF7 shortcodes name the forms).
    async fn import_forms(&mut self) -> Result<(), String> {
        let Some(found) = &self.plugins else {
            return Ok(());
        };
        let mut applied = plugins::apply::Applied::default();
        self.forms_by_cf7 = plugins::apply::forms(self.state, found, &mut applied)
            .await
            .map_err(|e| e.message)?;
        for (k, n) in applied.counts {
            self.report.add(k, n);
        }
        for (what, why) in applied.problems {
            self.report.skip(0, &what, why);
        }
        Ok(())
    }

    /// Redirect rules and SEO templates from the plugin importers (their
    /// per-item values went in with the items).
    async fn import_plugins(&mut self) -> Result<(), String> {
        if self.plugins.is_none() {
            return Ok(());
        }
        self.progress("plugins", 0).await?;
        let Some(found) = &self.plugins else {
            return Ok(());
        };
        let types: std::collections::BTreeMap<String, String> = self
            .plan
            .types
            .iter()
            .filter(|r| r.action == Action::Import)
            .filter_map(|r| Some((r.from.clone(), r.to.clone()?)))
            .collect();
        let applied = plugins::apply::apply(self.state, found, Some(self.actor.id), &types)
            .await
            .map_err(|e| e.message)?;
        for (k, n) in applied.counts {
            self.report.add(k, n);
        }
        for (what, why) in applied.problems {
            self.report.skip(0, &what, why);
        }
        Ok(())
    }

    /// The WooCommerce store, from the same database dump as the accounts
    /// ([`crate::commerce::woo`]). WooCommerce is T3: its data is read and
    /// the plugin isn't converted. Without a dump, or with one that has no
    /// store, there's nothing to do. Counts are `store_*`; what the store
    /// importer reports (and doesn't import) is listed with the skipped items.
    async fn import_store(&mut self) -> Result<(), String> {
        let Some(UsersSource::Dump(path)) = &self.input.users else {
            return Ok(());
        };
        let path = path.clone();
        let woo = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            let dump = cms_wp::dump::read_dump(BufReader::new(file), crate::commerce::woo::TABLES)
                .map_err(|e| e.to_string())?;
            if !crate::commerce::woo::has_store(&dump) {
                return Ok(None);
            }
            crate::commerce::woo::read(&dump).map(Some)
        })
        .await
        .map_err(internal)?
        .map_err(|e| format!("reading the WooCommerce store from the dump: {e}"))?;
        let Some(woo) = woo else {
            return Ok(());
        };
        self.progress("store", 0).await?;
        let r = crate::commerce::woo::apply(self.state, &self.actor, &woo)
            .await
            .map_err(|e| e.message)?;
        for (k, n) in [
            ("store_products", r.products),
            ("store_variants", r.variants),
            ("store_orders", r.orders),
            ("store_customers", r.customers),
            ("store_coupons", r.coupons),
            ("store_tax_rates", r.tax_rates),
            ("store_zones", r.zones),
            ("store_unchanged", r.unchanged),
        ] {
            self.report.add(k, n as u64);
        }
        for i in r
            .items
            .iter()
            .filter(|i| i.status == plugins::Status::Reported)
        {
            self.report
                .skip(0, &format!("WooCommerce: {}", i.source), i.detail.clone());
        }
        Ok(())
    }

    async fn progress(&mut self, phase: &str, step: u64) -> Result<(), String> {
        self.done += step;
        sqlx::query("UPDATE import_runs SET progress = $2 WHERE id = $1")
            .bind(self.run_id)
            .bind(json!({ "done": self.done, "total": self.total, "phase": phase }))
            .execute(self.log)
            .await
            .map_err(internal)?;
        Ok(())
    }

    // ----- id map -----------------------------------------------------------

    async fn mapped(&self, wp_type: &str, wp_id: u64) -> Result<Option<Mapped>, String> {
        let row: Option<(String, Uuid, Option<i32>, Option<String>)> = sqlx::query_as(
            "SELECT target_type, target_id, imported_version, input_hash
               FROM import_id_map WHERE source = $1 AND wp_type = $2 AND wp_id = $3",
        )
        .bind(&self.source)
        .bind(wp_type)
        .bind(wp_id as i64)
        .fetch_optional(&self.state.pool)
        .await
        .map_err(internal)?;
        Ok(row.map(
            |(target_type, target_id, imported_version, input_hash)| Mapped {
                target_type,
                target_id,
                imported_version,
                input_hash,
            },
        ))
    }

    async fn remember(
        &self,
        wp_type: &str,
        wp_id: u64,
        target_type: &str,
        target_id: Uuid,
        details: Details<'_>,
    ) -> Result<(), String> {
        self.remember_on(
            &self.state.pool,
            wp_type,
            wp_id,
            target_type,
            target_id,
            details,
        )
        .await
    }

    /// [`Self::remember`] on `ex` (the item's write transaction, so an
    /// interrupted import never leaves an object without its map row).
    async fn remember_on<'e>(
        &self,
        ex: impl sqlx::PgExecutor<'e>,
        wp_type: &str,
        wp_id: u64,
        target_type: &str,
        target_id: Uuid,
        details: Details<'_>,
    ) -> Result<(), String> {
        let Details {
            version,
            hash,
            guid,
            created,
        } = details;
        // The run row is in the main schema; a staging id map can't point at it.
        let run_id = (std::ptr::eq(self.log, &self.state.pool)).then_some(self.run_id);
        sqlx::query(
            "INSERT INTO import_id_map
                    (source, wp_type, wp_id, target_type, target_id, run_id, imported_version, input_hash, guid, created_target)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (source, wp_type, wp_id) DO UPDATE
                SET target_type = EXCLUDED.target_type, target_id = EXCLUDED.target_id,
                    run_id = EXCLUDED.run_id, imported_version = EXCLUDED.imported_version,
                    input_hash = EXCLUDED.input_hash, guid = coalesce(import_id_map.guid, EXCLUDED.guid),
                    created_target = (import_id_map.created_target AND import_id_map.target_id = EXCLUDED.target_id)
                                     OR EXCLUDED.created_target",
        )
        .bind(&self.source)
        .bind(wp_type)
        .bind(wp_id as i64)
        .bind(target_type)
        .bind(target_id)
        .bind(run_id)
        .bind(version.and_then(|v| i32::try_from(v).ok()))
        .bind(hash)
        .bind(guid.filter(|g| !g.is_empty()))
        .bind(created)
        .execute(ex)
        .await
        .map_err(internal)?;
        Ok(())
    }

    // ----- authors ----------------------------------------------------------

    /// Accounts from the dump or CSV, with their WordPress hashes kept: the
    /// first login checks the hash and rehashes it to argon2id (E02-10).
    async fn import_users(&mut self) -> Result<(), String> {
        let Some(source) = self.input.users.clone() else {
            return Ok(());
        };
        let users = tokio::task::spawn_blocking(move || source.read())
            .await
            .map_err(internal)??;
        for u in &users {
            let name = if u.display_name.trim().is_empty() {
                u.login.as_str()
            } else {
                u.display_name.as_str()
            };
            // The most privileged role the plan maps; none → not imported.
            let role = plan::TARGET_ROLES.into_iter().find(|target| {
                u.roles.iter().any(|r| {
                    self.plan
                        .users
                        .roles
                        .get(r)
                        .map(String::as_str)
                        .unwrap_or(plan::default_role(r))
                        == *target
                })
            });
            let Some(role) = role else {
                self.report.bump("users_skipped");
                self.report.skip(
                    u.id,
                    name,
                    format!(
                        "The account {} has the role {} here, which the mapping doesn't import.",
                        u.login,
                        if u.roles.is_empty() {
                            "none".to_string()
                        } else {
                            u.roles.join(", ")
                        }
                    ),
                );
                continue;
            };
            let email = u.email.trim();
            if !email.contains('@') {
                self.report.bump("users_skipped");
                self.report.skip(
                    u.id,
                    name,
                    format!("The account {} has no email address.", u.login),
                );
                continue;
            }
            let hash = cms_wp::passwords::hash_kind(&u.pass).map(|_| u.pass.clone());
            let mut created = false;
            let id = match users::find_by_email(&self.state.pool, email)
                .await
                .map_err(internal)?
            {
                // An existing account keeps its role and its own sign-in, unless
                // an earlier import of this site created it (a WXR author, made
                // without a password): only then does it get the WordPress hash.
                // Anything else (an invited editor, a deactivated admin) must
                // never get a password whoever made the dump chose.
                Some(existing) => {
                    let ours: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM import_id_map
                                         WHERE source = $1 AND target_type = 'user' AND target_id = $2
                                           AND created_target)",
                    )
                    .bind(&self.source)
                    .bind(existing.id)
                    .fetch_one(&self.state.pool)
                    .await
                    .map_err(internal)?;
                    if ours
                        && existing.status == "active"
                        && existing.password_hash.is_none()
                        && hash.is_some()
                    {
                        sqlx::query("UPDATE users SET password_hash = $2, updated_at = now() WHERE id = $1 AND password_hash IS NULL")
                            .bind(existing.id)
                            .bind(&hash)
                            .execute(&self.state.pool)
                            .await
                            .map_err(internal)?;
                        self.report.bump("users_password_added");
                    } else if hash.is_some() && existing.password_hash.is_none() {
                        self.report.skip(u.id, name, format!(
                            "{email} already had an account here; it keeps its own sign-in (send it a password reset)."
                        ));
                    }
                    existing.id
                }
                None => {
                    let id = Uuid::now_v7();
                    sqlx::query(
                        "INSERT INTO users (id, email, display_name, role, password_hash, status, email_verified_at)
                         VALUES ($1, $2, $3, $4, $5, 'active', now())",
                    )
                    .bind(id)
                    .bind(email)
                    .bind(name)
                    .bind(role)
                    .bind(&hash)
                    .execute(&self.state.pool)
                    .await
                    .map_err(|e| format!("Couldn't create the account for {email}: {e}"))?;
                    created = true;
                    self.report.bump("users_created");
                    self.report.users_created.push(UserCreated {
                        email: email.to_string(),
                        display_name: name.to_string(),
                        needs_reset: hash.is_none(),
                    });
                    if hash.is_none() && self.plan.users.reset_email {
                        match crate::accounts::request_reset(self.state, email).await {
                            Ok(()) => self.report.bump("reset_emails"),
                            Err(e) => self.report.skip(
                                u.id,
                                name,
                                format!("The password-reset email wasn't sent: {}", e.message),
                            ),
                        }
                    }
                    id
                }
            };
            if hash.is_some() {
                self.report.bump("users_with_password");
            }
            let details = Details {
                created,
                ..Details::default()
            };
            self.remember("user", u.id, "user", id, details).await?;
            self.authors.insert(u.login.clone(), id);
        }
        Ok(())
    }

    async fn import_authors(&mut self, wxr: &Wxr) -> Result<(), String> {
        for author in &wxr.authors {
            // Already imported from the dump or CSV, with its password.
            if let Some(&id) = self.authors.get(&author.login) {
                self.remember("author", author.id, "user", id, Details::default())
                    .await?;
                self.report.bump("authors");
                self.progress("authors", 1).await?;
                continue;
            }
            let user = match self.mapped("author", author.id).await? {
                Some(m) => users::find(&self.state.pool, m.target_id)
                    .await
                    .map_err(internal)?,
                None => None,
            };
            let (user, created) = match user {
                Some(u) => (u, false),
                None => self.ensure_user(author).await?,
            };
            let details = Details {
                created,
                ..Details::default()
            };
            self.remember("author", author.id, "user", user.id, details)
                .await?;
            self.authors.insert(author.login.clone(), user.id);
            self.report.bump("authors");
            self.progress("authors", 1).await?;
        }
        Ok(())
    }

    /// The account for an author: an existing user with the same email, or a new
    /// author account with no usable password (they reset it to sign in).
    /// `true` when the account was created here.
    async fn ensure_user(
        &mut self,
        author: &cms_wp::wxr::Author,
    ) -> Result<(users::User, bool), String> {
        let email = if author.email.contains('@') {
            author.email.trim().to_string()
        } else {
            format!(
                "{}@imported.invalid",
                content::wp_slug(&author.login).unwrap_or_else(|| format!("author-{}", author.id))
            )
        };
        if let Some(u) = users::find_by_email(&self.state.pool, &email)
            .await
            .map_err(internal)?
        {
            return Ok((u, false));
        }
        let display_name = if author.display_name.trim().is_empty() {
            author.login.as_str()
        } else {
            author.display_name.as_str()
        };
        let user = users::create(
            &self.state.pool,
            users::NewUser {
                email: &email,
                display_name,
                role: Role::Author,
                password: None,
            },
        )
        .await
        .map_err(|e| format!("Couldn't create the account for {email}: {}", e.message))?;
        self.report.bump("users_created");
        self.report.users_created.push(UserCreated {
            email: user.email.clone(),
            display_name: user.display_name.clone(),
            needs_reset: true,
        });
        Ok((user, true))
    }

    // ----- terms ------------------------------------------------------------

    async fn import_terms(&mut self, wxr: &Wxr) -> Result<(), String> {
        let wanted: Vec<&cms_wp::wxr::Term> = wxr
            .terms
            .iter()
            .filter(|t| self.taxonomy_map.contains_key(&t.taxonomy))
            .collect();
        // Parents first: keep passing over the list until nothing new resolves.
        let mut pending = wanted.clone();
        let mut conn = self.state.pool.acquire().await.map_err(internal)?;
        while !pending.is_empty() {
            let before = pending.len();
            let mut next = Vec::new();
            for t in pending {
                let parent = if t.parent.is_empty() {
                    None
                } else {
                    match self.terms.get(&(t.taxonomy.clone(), t.parent.clone())) {
                        Some(id) => Some(*id),
                        None if wanted
                            .iter()
                            .any(|w| w.taxonomy == t.taxonomy && w.slug == t.parent) =>
                        {
                            next.push(t);
                            continue;
                        }
                        None => None,
                    }
                };
                let taxonomy = self.taxonomy_map[&t.taxonomy].clone();
                let taxonomy = taxonomy.as_str();
                // A slug of only CJK, Cyrillic, … decodes to letters our slugs
                // can't hold and `slugify` can't transliterate: fall back to the
                // name, then to the WordPress id.
                let slug = content::wp_slug(&t.slug)
                    .or_else(|| crate::slug::slugify(&t.name))
                    .unwrap_or_else(|| format!("term-{}", t.id));
                let term = match terms::ensure(
                    &mut conn,
                    taxonomy,
                    &slug,
                    &t.name,
                    &t.description,
                    parent,
                )
                .await
                {
                    Ok(term) => term,
                    // One bad term is reported, not the end of the import.
                    Err(e) => {
                        self.report.skip(
                            t.id,
                            &t.name,
                            format!("Couldn't import this term: {}", e.message),
                        );
                        continue;
                    }
                };
                self.terms
                    .insert((t.taxonomy.clone(), t.slug.clone()), term.id);
                // A slug that had to change (only CJK, Cyrillic, … letters):
                // the old archive URL, as WordPress linked it, redirects.
                if term.slug != t.slug
                    && let Some(new_path) = terms::archive_path(taxonomy, &term.slug)
                {
                    let base = match t.taxonomy.as_str() {
                        "category" => "category",
                        "post_tag" => "tag",
                        _ => "",
                    };
                    if !base.is_empty() {
                        let mut chain = vec![t.slug.clone()];
                        let mut parent = t.parent.clone();
                        while let Some(p) = wanted.iter().find(|w| {
                            w.taxonomy == t.taxonomy && w.slug == parent && !parent.is_empty()
                        }) {
                            chain.insert(0, p.slug.clone());
                            parent = p.parent.clone();
                            if chain.len() > 10 {
                                break;
                            }
                        }
                        let raw = format!("/{base}/{}", chain.join("/"));
                        for old in [raw.clone(), links::percent_decode(&raw)] {
                            routes::add_redirect(
                                &mut conn,
                                &old,
                                RedirectTarget::Location(&new_path),
                            )
                            .await
                            .map_err(internal)?;
                        }
                    }
                }
                self.remember(&t.taxonomy, t.id, taxonomy, term.id, Details::default())
                    .await?;
                self.report.bump(match taxonomy {
                    "core.category" => "categories",
                    "core.tag" => "tags",
                    _ => "terms",
                });
            }
            if next.len() == before {
                // A parent cycle: import the rest at the top level.
                for t in &next {
                    self.report
                        .skip(t.id, &t.name, "Its parent term forms a loop.");
                }
                break;
            }
            pending = next;
        }
        drop(conn);
        let others = wxr.terms.len() - wanted.len();
        if others > 0 {
            self.report.add("terms_not_imported", others as u64);
        }
        self.progress("terms", wxr.terms.len() as u64).await
    }

    // ----- media ------------------------------------------------------------

    async fn import_media(&mut self, wxr: &Wxr) -> Result<(), String> {
        for item in wxr.items_of_type("attachment") {
            let a = Attachment::from_item(item);
            if let Err(reason) = self.import_attachment(item, &a).await {
                self.report.media_failure(&a.url, reason);
            }
            self.progress("media", 1).await?;
        }
        Ok(())
    }

    async fn import_attachment(&mut self, item: &Item, a: &Attachment) -> Result<(), String> {
        let existing = match self.mapped("attachment", a.id).await? {
            Some(m) => media::find(&self.state.pool, m.target_id)
                .await
                .map_err(internal)?,
            None => None,
        };
        let stored = match existing {
            Some(m) => m,
            None => {
                let (bytes, name) = self.attachment_bytes(a).await?;
                let author = self
                    .authors
                    .get(&item.creator)
                    .copied()
                    .or(Some(self.actor.id));
                let (mut m, created) = media::store(self.state, &bytes, &name, author)
                    .await
                    .map_err(|e| e.message)?;
                if created {
                    m = media::update_meta(
                        &self.state.pool,
                        m.id,
                        Some(&a.alt),
                        Some(&a.caption),
                        Some(&a.title),
                    )
                    .await
                    .map_err(|e| e.message)?;
                }
                m
            }
        };
        let details = Details {
            guid: Some(&item.guid),
            ..Details::default()
        };
        self.remember("attachment", a.id, "core.media", stored.id, details)
            .await?;
        let r = MediaRef {
            id: stored.id,
            path: stored.path(),
        };
        let mut keys: Vec<String> = a.source_files();
        keys.extend(a.sizes.iter().cloned());
        let mut conn = self.state.pool.acquire().await.map_err(internal)?;
        for rel in &keys {
            if let Some(c) = cms_wp::uploads::canonical_upload_path(rel) {
                self.media_by_upload.insert(c, r.clone());
            }
            // Old upload URLs keep working (hotlinks, feeds, other sites).
            if routes::add_redirect(
                &mut conn,
                &format!("/wp-content/uploads/{rel}"),
                RedirectTarget::Location(&r.path),
            )
            .await
            .map_err(internal)?
            {
                self.report.bump("media_redirects");
            }
        }
        if let Some(up) = cms_wp::parse_upload_url(&a.url) {
            self.media_by_upload.insert(up.canonical, r.clone());
        }
        // The attachment page (`/harbour/`) goes to the file.
        if let Some(old) = self.old_site.internal(&item.link)
            && old.wp_id.is_none()
            && old.path != "/"
            && routes::add_redirect(&mut conn, &old.path, RedirectTarget::Location(&r.path))
                .await
                .map_err(internal)?
        {
            self.report.bump("media_redirects");
        }
        // An unattached file's page: the export links `?attachment_id=`, but
        // WordPress also serves it at `/<slug>/`.
        if item.post_parent == 0
            && let Some(slug) = content::wp_slug(&item.post_name)
            && routes::add_redirect(
                &mut conn,
                &format!("/{slug}"),
                RedirectTarget::Location(&r.path),
            )
            .await
            .map_err(internal)?
        {
            self.report.bump("media_redirects");
        }
        self.media_by_wp.insert(a.id, r);
        self.report.bump("attachments");
        Ok(())
    }

    /// The file's bytes and a filename, from the uploads copy or the old site.
    async fn attachment_bytes(&self, a: &Attachment) -> Result<(Vec<u8>, String), String> {
        let files = a.source_files();
        let name = |rel: &str| rel.rsplit('/').next().unwrap_or(rel).to_string();
        if let Some(dir) = &self.uploads_dir {
            for rel in &files {
                if let Some(path) = sources::find_in_dir(dir, rel) {
                    let data = sources::read_local(&path)?;
                    return Ok((data, name(rel)));
                }
            }
        }
        if !self.input.options.fetch_media {
            return Err(if self.uploads_dir.is_some() {
                "Not in the uploads copy. Tick “fetch media from the original site” to download it."
                    .into()
            } else {
                "No uploads were provided. Add a zip of wp-content/uploads, or tick “fetch media from the original site”.".into()
            });
        }
        let mut last = String::from("no URL to fetch");
        let mut urls: Vec<String> = Vec::new();
        if let Some(up) = cms_wp::parse_upload_url(&a.url) {
            let base = &a.url[..a.url.len() - up.relative.len()];
            for rel in &files {
                urls.push(format!("{base}{rel}"));
            }
        }
        if !urls.contains(&a.url) {
            urls.push(a.url.clone());
        }
        for url in urls {
            match sources::fetch(&url, &self.fetch_hosts).await {
                Ok(data) => {
                    let n = name(url.split(['?', '#']).next().unwrap_or(&url));
                    return Ok((data, n));
                }
                Err(e) => last = format!("Couldn't download it: {e}."),
            }
        }
        Err(last)
    }

    // ----- deletions (delta imports) -----------------------------------------

    /// Items an earlier import of this source created, of a type the plan
    /// imports, that the export no longer has: WordPress deleted them. They go
    /// to the trash (restorable) unless edited here since.
    async fn remove_missing(&mut self, wxr: &Wxr) -> Result<(), String> {
        let wp_types: Vec<String> = self
            .plan
            .types
            .iter()
            .filter(|r| r.action == Action::Import)
            .map(|r| r.from.clone())
            .collect();
        let present: std::collections::HashSet<(&str, u64)> = wxr
            .items
            .iter()
            .map(|i| (i.post_type.as_str(), i.post_id))
            .collect();
        let rows: Vec<(String, i64, String, Uuid, Option<i32>)> = sqlx::query_as(
            "SELECT wp_type, wp_id, target_type, target_id, imported_version FROM import_id_map
              WHERE source = $1 AND created_target AND wp_type = ANY($2)
              ORDER BY wp_type, wp_id",
        )
        .bind(&self.source)
        .bind(&wp_types)
        .fetch_all(&self.state.pool)
        .await
        .map_err(internal)?;
        for (_, wp_id, type_id, id, imported) in rows
            .into_iter()
            .filter(|r| !present.contains(&(r.0.as_str(), r.1 as u64)))
        {
            let wp_id = wp_id as u64;
            let Ok(cur) = objects::get(self.state, &type_id, id).await else {
                continue; // already gone here
            };
            if cur.get("status").and_then(Value::as_str) == Some("trash") {
                continue;
            }
            let title = cur
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let version = cur.get("version").and_then(Value::as_i64);
            let reason = if imported.map(i64::from) != version {
                self.report.bump("removed_kept_edited");
                "Deleted on the old site, but edited here since the import, so it was kept."
            } else {
                objects::trash(self.state, &self.actor, &type_id, id)
                    .await
                    .map_err(|e| e.message)?;
                self.report.bump("removed");
                "Deleted on the old site, so it was moved to the trash here (it can be restored)."
            };
            self.report.removed.push(report::Skipped {
                wp_id,
                title,
                reason: reason.into(),
            });
        }
        Ok(())
    }

    // ----- reading settings -------------------------------------------------

    /// WordPress's static front page and posts page (from the dump's
    /// options), as this site's front page and posts page.
    async fn import_reading(&mut self) -> Result<(), String> {
        let options = match (&self.input.wp_options, &self.input.users) {
            (Some(o), _) => o.clone(),
            (None, Some(src)) => {
                let src = src.clone();
                tokio::task::spawn_blocking(move || src.options())
                    .await
                    .map_err(internal)?
            }
            (None, None) => return Ok(()),
        };
        if options.get("show_on_front").map(String::as_str) != Some("page")
            || target_type(&self.plan, "page") != Some(crate::import::content::PAGE)
        {
            return Ok(());
        }
        for (option, setting, count) in [
            (
                "page_on_front",
                crate::site_settings::FRONT_PAGE,
                "front_page",
            ),
            (
                "page_for_posts",
                crate::site_settings::POSTS_PAGE,
                "posts_page",
            ),
        ] {
            let Some(wp_id) = options
                .get(option)
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|i| *i != 0)
            else {
                continue;
            };
            match self.targets.get(&("page".to_string(), wp_id)) {
                Some(t) => {
                    crate::settings::set(&self.state.pool, setting, &json!(t.id))
                        .await
                        .map_err(internal)?;
                    self.report.bump(count);
                }
                None => self.report.skip(
                    wp_id,
                    option,
                    "This page wasn't imported, so the reading setting wasn't copied.",
                ),
            }
        }
        Ok(())
    }

    // ----- menus ------------------------------------------------------------

    /// Classic menus (`nav_menu` terms and their `nav_menu_item`s), with the
    /// same nesting and order, pointing at what was imported. Run again, a
    /// menu is updated in place. Items whose target wasn't imported are
    /// reported and their children move up; deeper than three levels, items
    /// move up to the third; past 200 items, the rest are left out.
    async fn import_menus(&mut self, wxr: &Wxr) -> Result<(), String> {
        let term_slug: HashMap<u64, (String, String)> = wxr
            .terms
            .iter()
            .map(|t| (t.id, (t.taxonomy.clone(), t.slug.clone())))
            .collect();
        let items: Vec<&Item> = wxr.items_of_type("nav_menu_item").collect();
        for menu in wxr.terms.iter().filter(|t| t.taxonomy == "nav_menu") {
            let mut mine: Vec<&Item> = items
                .iter()
                .filter(|i| {
                    i.terms
                        .iter()
                        .any(|t| t.domain == "nav_menu" && t.slug == menu.slug)
                })
                .copied()
                .collect();
            mine.sort_by_key(|i| (i.menu_order, i.post_id));
            let ids: std::collections::HashSet<u64> = mine.iter().map(|i| i.post_id).collect();
            let parent_of = |i: &Item| {
                i.meta("_menu_item_menu_item_parent")
                    .and_then(|p| p.trim().parse::<u64>().ok())
                    .filter(|p| *p != 0 && ids.contains(p))
                    .unwrap_or(0)
            };
            let mut count = 0usize;
            let tree = self.menu_level(&mine, 0, 1, &parent_of, &term_slug, &mut count);
            let name = if menu.name.trim().is_empty() {
                menu.slug.clone()
            } else {
                menu.name.clone()
            };
            let existing = match self.mapped("nav_menu", menu.id).await? {
                Some(m) => crate::menus::get(&self.state.pool, m.target_id)
                    .await
                    .ok()
                    .map(|m| m.id),
                None => None,
            };
            let mut conn = self.state.pool.acquire().await.map_err(internal)?;
            match crate::menus::save(&mut conn, self.state, existing, None, &name, &tree).await {
                Ok(saved) => {
                    drop(conn);
                    self.remember("nav_menu", menu.id, "menu", saved.id, Details::default())
                        .await?;
                    self.report.bump("menus");
                    self.report.add("menu_items", count as u64);
                }
                Err(e) => self.report.skip(
                    menu.id,
                    &name,
                    format!("Couldn't import the menu: {}", e.message),
                ),
            }
        }
        Ok(())
    }

    /// The items under `parent`, built into menu items.
    #[allow(clippy::too_many_arguments)]
    fn menu_level(
        &mut self,
        all: &[&Item],
        parent: u64,
        depth: usize,
        parent_of: &dyn Fn(&Item) -> u64,
        term_slug: &HashMap<u64, (String, String)>,
        count: &mut usize,
    ) -> Vec<crate::menus::MenuItem> {
        let mut out = Vec::new();
        for item in all.iter().filter(|i| parent_of(i) == parent) {
            let children =
                self.menu_level(all, item.post_id, depth + 1, parent_of, term_slug, count);
            let built = if *count >= crate::menus::MAX_ITEMS {
                self.report.skip(
                    item.post_id,
                    &item.title,
                    "The menu has more than 200 items; this one was left out.",
                );
                None
            } else {
                self.menu_item(item, term_slug)
            };
            match built {
                Some(mut m) => {
                    *count += 1;
                    if depth >= crate::menus::MAX_DEPTH {
                        if !children.is_empty() {
                            self.report.skip(item.post_id, &item.title, "The menu nests deeper than three levels; deeper items moved up a level.");
                        }
                        out.push(m);
                        out.extend(children);
                    } else {
                        m.children = children;
                        out.push(m);
                    }
                }
                // Its children stay, one level up.
                None => out.extend(children),
            }
        }
        out
    }

    /// One `nav_menu_item` as a menu item, or `None` (reported) when what it
    /// points at wasn't imported.
    fn menu_item(
        &mut self,
        item: &Item,
        term_slug: &HashMap<u64, (String, String)>,
    ) -> Option<crate::menus::MenuItem> {
        use crate::menus::{ItemKind, MenuItem};
        let meta = |k: &str| item.meta(k).unwrap_or_default().trim().to_string();
        let object = meta("_menu_item_object");
        let object_id: u64 = meta("_menu_item_object_id").parse().unwrap_or(0);
        let label = item.title.trim().to_string();
        let blank = MenuItem {
            label: label.clone(),
            kind: ItemKind::Url,
            type_id: None,
            taxonomy: None,
            target: None,
            url: None,
            children: Vec::new(),
        };
        let found = match meta("_menu_item_type").as_str() {
            "post_type" => match (
                self.targets.get(&(object.clone(), object_id)),
                target_type(&self.plan, &object),
            ) {
                (Some(t), Some(type_id)) => Some(MenuItem {
                    kind: ItemKind::Object,
                    type_id: Some(type_id.to_string()),
                    target: Some(t.id),
                    ..blank
                }),
                _ => None,
            },
            "taxonomy" => term_slug.get(&object_id).and_then(|(tax, slug)| {
                let target = self.taxonomy_map.get(tax)?.clone();
                let id = *self.terms.get(&(tax.clone(), slug.clone()))?;
                Some(MenuItem {
                    kind: ItemKind::Term,
                    taxonomy: Some(target),
                    target: Some(id),
                    ..blank
                })
            }),
            "custom" => {
                let url = meta("_menu_item_url");
                // Links into the old site go to the same place here.
                let url = match self.old_site.internal(&url) {
                    Some(old) if old.wp_id.is_none() => match self
                        .old_paths
                        .get(&old.path)
                        .and_then(|k| self.targets.get(k))
                    {
                        Some(t) => format!("{}{}", t.path, old.suffix),
                        None => format!("{}{}", old.path, old.suffix),
                    },
                    _ => url,
                };
                let ok = !url.is_empty() && !label.is_empty();
                ok.then_some(MenuItem {
                    url: Some(url),
                    ..blank
                })
            }
            "post_type_archive" if !label.is_empty() => Some(MenuItem {
                url: Some("/".into()),
                ..blank
            }),
            _ => None,
        };
        if found.is_none() {
            let what = if label.is_empty() {
                format!("{object} {object_id}")
            } else {
                label
            };
            self.report.skip(
                item.post_id,
                &what,
                "This menu item points at something that wasn't imported, so it was left out.",
            );
        }
        found
    }

    // ----- posts and pages --------------------------------------------------

    async fn import_content(&mut self, wxr: &Wxr) -> Result<(), String> {
        let items = content_order(wxr, &self.plan);
        let pages: HashMap<u64, &Item> = wxr
            .items
            .iter()
            .filter(|i| i.post_type == "page")
            .map(|i| (i.post_id, i))
            .collect();
        for item in &items {
            match self.old_site.internal(&item.link) {
                Some(old) if old.wp_id.is_none() && old.path != "/" => {
                    self.old_paths
                        .insert(old.path, (item.post_type.clone(), item.post_id));
                }
                Some(old) if old.wp_id.is_some() && item.post_type == "page" => {
                    if let Some(path) = wp_page_path(&pages, item) {
                        self.old_paths
                            .insert(path.clone(), (item.post_type.clone(), item.post_id));
                        self.page_paths.insert(item.post_id, path);
                    }
                }
                _ => {}
            }
        }
        // Items imported earlier keep their place, so links to them resolve now.
        for item in &items {
            if let Some(m) = self.mapped(&item.post_type, item.post_id).await?
                && let Ok(obj) = objects::get(self.state, &m.target_type, m.target_id).await
            {
                self.targets.insert(
                    (item.post_type.clone(), item.post_id),
                    target_of(m.target_id, &obj),
                );
            }
        }
        self.report_other_types(wxr);
        let templates = self.state.renderer().templates(PAGE);
        let mut second_pass = Vec::new();
        for item in &items {
            if let Some(again) = self.import_item(item, &templates, false).await? {
                second_pass.push(again);
            }
            self.progress("content", 1).await?;
        }
        // Links to items that came later in the file.
        for item in second_pass {
            self.import_item(item, &templates, true).await?;
        }
        self.progress("links", 0).await
    }

    /// Imports one item. Returns it back when its links need a second pass.
    async fn import_item<'i>(
        &mut self,
        item: &'i Item,
        templates: &[String],
        relinking: bool,
    ) -> Result<Option<&'i Item>, String> {
        let wp_type = item.post_type.as_str();
        let type_id = target_type(&self.plan, wp_type)
            .ok_or("The mapping plan doesn't import this type.")?
            .to_string();
        let type_id = type_id.as_str();
        let (status, status_note) = match content::plan(item) {
            Plan::Import { status, note } => (status, note),
            Plan::Skip(reason) => {
                if !relinking {
                    self.report.skip(item.post_id, &item.title, reason);
                }
                return Ok(None);
            }
        };
        let lookup = Lookup {
            keep_external: &self.plan.urls.keep,
            old_site: &self.old_site,
            attachments: &self.attachments,
            media_by_upload: &self.media_by_upload,
            media_by_wp: &self.media_by_wp,
            old_paths: &self.old_paths,
            targets: &self.targets,
            terms: &self.terms,
            taxonomy_map: &self.taxonomy_map,
            reusable: &self.reusable,
            section_types: &self.section_types,
            types: &self.state.types(),
            authors: &self.authors,
            page_templates: templates,
            site_title: &self.site_title,
            forms: &self.forms_by_cf7,
        };
        let built = content::build(item, type_id, status, &lookup);
        let mut warnings = built.warnings;
        if let Some(n) = status_note {
            warnings.insert(0, note(n));
        }
        // Meta by the plan: declared fields join the input, the rest is `ext`.
        let mut built_input = built.input;
        let mut mapped = plan::apply(&self.plan, item, &self.state.types());
        for v in mapped.fields.values_mut().chain(mapped.ext.values_mut()) {
            content::rewrite_meta_urls(v, &lookup);
        }
        // Values naming WordPress things (HTML, post and attachment ids)
        // become ours; a ref to an item not in yet means a second pass.
        let refs_pending = std::cell::Cell::new(false);
        let declared = self
            .state
            .types()
            .content(type_id)
            .map(|t| t.fields.clone())
            .unwrap_or_default();
        for (k, v) in mapped.fields {
            let Some(f) = declared.get(&k) else {
                built_input.insert(k, v);
                continue;
            };
            let pending = std::cell::Cell::new(false);
            match content::meta_field(v, f.ty, item, &lookup, &pending) {
                Ok(v) => {
                    built_input.insert(k, v);
                }
                // Left out for now; the second pass has every item.
                Err(_) if pending.get() && !relinking => {}
                Err(problem) => warnings.push(note(format!(
                    "The meta value “{k}” wasn't imported: it {problem}."
                ))),
            }
            if pending.get() {
                refs_pending.set(true);
            }
        }
        for (key, problem) in &mapped.problems {
            warnings.push(note(format!(
                "The meta value “{key}” wasn't imported: {problem}"
            )));
        }
        let mut ext = mapped.ext;
        // The SEO importer's values: the fields the type has, the rest in
        // `ext.seo`.
        if let Some(seo) = self
            .plugins
            .as_ref()
            .and_then(|p| p.seo.items.get(&item.post_id))
        {
            let types = self.state.types();
            let declared = types
                .content(type_id)
                .map(|t| t.fields.clone())
                .unwrap_or_default();
            for (k, v) in &seo.fields {
                if declared.contains_key(k) {
                    built_input.insert(k.clone(), v.clone());
                }
            }
            if !seo.ext.is_empty() {
                ext.insert("seo".into(), Value::Object(seo.ext.clone()));
            }
        }
        let hash = input_hash(&built_input, &ext);
        let mapped = self.mapped(wp_type, item.post_id).await?;
        let current = match &mapped {
            Some(m) => objects::get(self.state, &m.target_type, m.target_id)
                .await
                .ok(),
            None => None,
        };

        let written = match (&mapped, &current) {
            (Some(m), Some(cur)) => {
                let version = cur
                    .get("version")
                    .and_then(Value::as_i64)
                    .unwrap_or_default();
                let edited = m.imported_version.map(i64::from) != Some(version);
                if edited && !self.input.options.overwrite {
                    if !relinking {
                        self.report.bump("kept_edited");
                        self.report.skip(
                            item.post_id,
                            &item.title,
                            "Edited since the last import, so it was kept. Tick “overwrite edited items” to replace it.",
                        );
                    }
                    self.targets.insert(
                        (wp_type.to_string(), item.post_id),
                        target_of(m.target_id, cur),
                    );
                    return Ok(None);
                }
                if !edited && m.input_hash.as_deref() == Some(hash.as_str()) {
                    if !relinking {
                        self.report.bump("unchanged");
                        self.count_type(type_id);
                        self.review(item, type_id, m.target_id, warnings);
                    }
                    self.targets.insert(
                        (wp_type.to_string(), item.post_id),
                        target_of(m.target_id, cur),
                    );
                    self.redirect_old(item, type_id, m.target_id, cur).await?;
                    return Ok(None);
                }
                let mut input = built_input.clone();
                input.insert("version".into(), json!(version));
                let keep = Keep {
                    wp_type,
                    hash: &hash,
                    ext: &ext,
                    created: false,
                };
                let obj = self
                    .write(item, type_id, Some(m.target_id), input, keep, &mut warnings)
                    .await?;
                if !relinking {
                    self.report.bump("updated");
                }
                obj
            }
            _ => {
                let keep = Keep {
                    wp_type,
                    hash: &hash,
                    ext: &ext,
                    created: true,
                };
                let obj = self
                    .write(
                        item,
                        type_id,
                        None,
                        built_input.clone(),
                        keep,
                        &mut warnings,
                    )
                    .await?;
                self.report.bump("created");
                obj
            }
        };
        let Some(obj) = written else {
            return Ok(None);
        };
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok())
            .ok_or("The objects service returned no id.")?;
        self.targets
            .insert((wp_type.to_string(), item.post_id), target_of(id, &obj));
        self.redirect_old(item, type_id, id, &obj).await?;
        if !relinking {
            self.count_type(type_id);
            self.review(item, type_id, id, warnings);
        }
        Ok(((built.unresolved_links || refs_pending.get()) && !relinking).then_some(item))
    }

    /// Lists the item in the report when something about it needs a look.
    fn review(&mut self, item: &Item, type_id: &str, id: Uuid, warnings: Vec<report::ItemWarning>) {
        if warnings.is_empty() {
            return;
        }
        self.report.bump("needs_review");
        self.report.items.push(ItemReport {
            wp_id: item.post_id,
            wp_type: item.post_type.clone(),
            title: item.title.clone(),
            target_type: type_id.to_string(),
            target_id: id,
            old_path: url::Url::parse(&item.link).ok().map(|u| match u.query() {
                Some(q) => format!("{}?{q}", u.path()),
                None => u.path().to_string(),
            }),
            warnings,
        });
    }

    /// Items the plan doesn't import: menus are counted (they have their own
    /// step), anything else is listed with the plan's reason.
    fn report_other_types(&mut self, wxr: &Wxr) {
        for item in &wxr.items {
            match item.post_type.as_str() {
                "attachment" | "revision" => {}
                "nav_menu_item" => {}
                pt if target_type(&self.plan, pt).is_some() => {}
                pt => {
                    let reason = self
                        .plan
                        .types
                        .iter()
                        .find(|r| r.from == pt)
                        .and_then(|r| r.reason.clone())
                        .unwrap_or_else(|| format!("Content of type “{pt}” isn't imported yet."));
                    self.report.skip(item.post_id, &item.title, reason)
                }
            }
        }
    }

    fn count_type(&mut self, type_id: &str) {
        self.report
            .bump(if type_id == PAGE { "pages" } else { "posts" });
    }

    /// Creates or updates the object. A WordPress slug that's taken here falls
    /// back to one derived from the title. Other errors skip the item.
    /// Creates or updates the item's object, its `import_id_map` row and its
    /// `ext` in one transaction: an import stopped part-way (and resumed)
    /// finds each item either written and mapped, or not at all.
    async fn write(
        &mut self,
        item: &Item,
        type_id: &str,
        id: Option<Uuid>,
        mut input: Map<String, Value>,
        keep: Keep<'_>,
        warnings: &mut Vec<report::ItemWarning>,
    ) -> Result<Option<Value>, String> {
        for attempt in 0..2 {
            let mut tx = self.state.pool.begin().await.map_err(internal)?;
            let writer = objects::Writer::User(&self.actor);
            let result = match id {
                Some(id) => {
                    objects::update_in(&mut tx, self.state, &writer, type_id, id, &input).await
                }
                None => objects::create_in(&mut tx, self.state, &writer, type_id, &input).await,
            };
            match result {
                Ok(obj) => {
                    let target = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<Uuid>().ok())
                        .ok_or("The objects service returned no id.")?;
                    let details = Details {
                        version: obj.get("version").and_then(Value::as_i64),
                        hash: Some(keep.hash),
                        guid: Some(&item.guid),
                        // Created by this import (an update keeps what the row says).
                        created: keep.created,
                    };
                    self.remember_on(
                        &mut *tx,
                        keep.wp_type,
                        item.post_id,
                        type_id,
                        target,
                        details,
                    )
                    .await?;
                    objects::merge_ext_in(&mut tx, self.state, type_id, target, keep.ext)
                        .await
                        .map_err(|e| e.message)?;
                    if id.is_some() {
                        // As `objects::update`: the save supersedes the autosave.
                        objects::clear_autosave(&mut tx, type_id, target, self.actor.id)
                            .await
                            .map_err(internal)?;
                    }
                    tx.commit().await.map_err(internal)?;
                    return Ok(Some(obj));
                }
                Err(e)
                    if attempt == 0 && matches!(e.code.as_ref(), "slug_taken" | "path_taken") =>
                {
                    let old = input.remove("slug");
                    warnings.push(note(format!(
                        "The address “{}” was already used here, so it got a new one.",
                        old.as_ref().and_then(Value::as_str).unwrap_or_default()
                    )));
                }
                Err(e) => {
                    let detail = if e.fields.is_empty() {
                        e.message
                    } else {
                        e.fields
                            .iter()
                            .map(|(k, v)| format!("{k}: {v}"))
                            .collect::<Vec<_>>()
                            .join("; ")
                    };
                    self.report.skip(
                        item.post_id,
                        &item.title,
                        format!("Couldn't import it: {detail}"),
                    );
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    /// A 301 from the item's old permalink when its address changed.
    async fn redirect_old(
        &mut self,
        item: &Item,
        type_id: &str,
        id: Uuid,
        obj: &Value,
    ) -> Result<(), String> {
        let Some(mut old) = self.old_site.internal(&item.link) else {
            return Ok(());
        };
        if old.wp_id.is_some()
            && let Some(path) = self.page_paths.get(&item.post_id)
        {
            old.path = path.clone();
            old.wp_id = None;
        }
        let new_path = obj.get("path").and_then(Value::as_str).unwrap_or_default();
        if old.wp_id.is_some() || old.path == "/" || old.path == new_path {
            return Ok(());
        }
        let mut conn = self.state.pool.acquire().await.map_err(internal)?;
        let added =
            routes::add_redirect(&mut conn, &old.path, RedirectTarget::Object { type_id, id })
                .await
                .map_err(internal)?;
        if added {
            self.report.bump("redirects");
            self.report.redirects.push(RedirectEntry {
                from: old.path,
                to: new_path.to_string(),
            });
        }
        Ok(())
    }
}

/// A page's WordPress path from its slug and its parents' (`/about/team`),
/// decoded (`/о-нас`); `None` without a slug or with a parent loop.
pub(crate) fn wp_page_path(pages: &HashMap<u64, &Item>, item: &Item) -> Option<String> {
    let mut chain = Vec::new();
    let mut at = Some(item);
    while let Some(p) = at {
        let name = links::percent_decode(p.post_name.trim());
        if name.is_empty() || chain.len() > 20 {
            return None;
        }
        chain.insert(0, name);
        at = (p.post_parent != 0)
            .then(|| pages.get(&p.post_parent).copied())
            .flatten();
    }
    Some(routes::normalize(&chain.join("/")))
}

fn target_of(id: Uuid, obj: &Value) -> Target {
    Target {
        id,
        path: obj
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("/")
            .to_string(),
    }
}

/// Takes the WordPress site title and tagline while this site still has the
/// install defaults; never overwrites names someone chose.
async fn adopt_site_identity(pool: &PgPool, wxr: &Wxr) -> sqlx::Result<()> {
    let title = wxr.channel.title.trim();
    if !title.is_empty() && crate::settings::get_str(pool, "site.title", "").await? == "My Site" {
        crate::settings::set(pool, "site.title", &json!(title)).await?;
    }
    let tagline = wxr.channel.description.trim();
    if !tagline.is_empty()
        && crate::settings::get_str(pool, "site.tagline", "")
            .await?
            .is_empty()
    {
        crate::settings::set(pool, "site.tagline", &json!(tagline)).await?;
    }
    Ok(())
}

/// The type an item imports into by the plan, if it is imported.
fn target_type<'p>(plan: &'p MappingPlan, post_type: &str) -> Option<&'p str> {
    plan.types
        .iter()
        .find(|r| r.from == post_type && r.action == Action::Import)
        .and_then(|r| r.to.as_deref())
}

/// The items the plan imports, parents before children (pages, and any other
/// hierarchical type), in file order otherwise.
fn content_order<'w>(wxr: &'w Wxr, plan: &MappingPlan) -> Vec<&'w Item> {
    let items: Vec<&Item> = wxr
        .items
        .iter()
        .filter(|i| target_type(plan, &i.post_type).is_some())
        .collect();
    let ids: std::collections::HashSet<(&str, u64)> = items
        .iter()
        .map(|i| (i.post_type.as_str(), i.post_id))
        .collect();
    let mut ordered: Vec<&Item> = Vec::with_capacity(items.len());
    let mut placed = std::collections::HashSet::new();
    let mut pending = items;
    while !pending.is_empty() {
        let before = pending.len();
        let (ready, rest): (Vec<&Item>, Vec<&Item>) = pending.into_iter().partition(|p| {
            let parent = (p.post_type.as_str(), p.post_parent);
            p.post_parent == 0 || !ids.contains(&parent) || placed.contains(&parent)
        });
        for p in &ready {
            placed.insert((p.post_type.as_str(), p.post_id));
        }
        ordered.extend(ready);
        if rest.len() == before {
            // A parent loop: import the rest as they come.
            ordered.extend(rest);
            break;
        }
        pending = rest;
    }
    ordered
}

/// The old site's address, used to key the id map.
fn source_key(wxr: &Wxr) -> String {
    let c = &wxr.channel;
    [&c.base_blog_url, &c.base_site_url, &c.link]
        .into_iter()
        .map(|s| s.trim().trim_end_matches('/'))
        .find(|s| !s.is_empty())
        .unwrap_or("unknown-site")
        .to_string()
}

fn input_hash(input: &Map<String, Value>, ext: &Map<String, Value>) -> String {
    let bytes = serde_json::to_vec(&(input, ext)).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}

async fn parse(path: &Path) -> Result<Wxr, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let file =
            std::fs::File::open(&path).map_err(|e| format!("Can't open the export: {e}."))?;
        cms_wp::parse_wxr(BufReader::new(file))
            .map_err(|e| format!("That file isn't a WordPress export (WXR) we can read: {e}."))
    })
    .await
    .map_err(internal)?
}

fn internal(e: impl std::fmt::Display) -> String {
    tracing::error!(error = %e, "import error");
    "Something went wrong on the server; see the logs.".to_string()
}

/// The `import_id_map` entry for an imported item, for tests and tools.
pub async fn target_for(
    pool: &PgPool,
    wp_type: &str,
    wp_id: u64,
) -> ApiResult<Option<(String, Uuid)>> {
    sqlx::query_as(
        "SELECT target_type, target_id FROM import_id_map
          WHERE wp_type = $1 AND wp_id = $2 ORDER BY import_id_map.created_at DESC LIMIT 1",
    )
    .bind(wp_type)
    .bind(wp_id as i64)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::from)
}

/// Runs an import in the foreground (the `cms import wxr` command), acting as
/// the admin `as_email`, or the first admin account when not given.
pub async fn run_local(
    state: &AppState,
    as_email: Option<&str>,
    wxr: &Path,
    uploads: Option<&Path>,
    options: Options,
) -> Result<(Uuid, Report), String> {
    run_local_with(state, as_email, wxr, uploads, None, options).await
}

/// [`run_local`] with accounts from a database dump or CSV (`users`).
pub async fn run_local_with(
    state: &AppState,
    as_email: Option<&str>,
    wxr: &Path,
    uploads: Option<&Path>,
    users: Option<&Path>,
    options: Options,
) -> Result<(Uuid, Report), String> {
    let actor: Option<(Uuid, String)> = match as_email {
        Some(email) => sqlx::query_as("SELECT id, role FROM users WHERE lower(email) = lower($1)")
            .bind(email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| e.to_string())?,
        None => sqlx::query_as(
            "SELECT id, role FROM users WHERE role = 'admin'
              ORDER BY users.created_at, users.id LIMIT 1",
        )
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| e.to_string())?,
    };
    let Some((actor_id, role)) = actor else {
        return Err(match as_email {
            Some(e) => format!("No user {e}."),
            None => "Create an admin first: cms user create --email you@example.com".into(),
        });
    };
    if Role::parse(&role) != Some(Role::Admin) {
        return Err("Imports must run as an admin.".into());
    }
    let uploads = match uploads {
        None => None,
        Some(p) if p.is_dir() => Some(Uploads::Dir(p.to_path_buf())),
        Some(p) => {
            sources::check_zip(p)?;
            Some(Uploads::Zip(p.to_path_buf()))
        }
    };
    let run_id = Uuid::now_v7();
    let source = wxr
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    create_run(&state.pool, run_id, actor_id, &source, &options)
        .await
        .map_err(|e| e.to_string())?;
    let users = match users {
        Some(p) => {
            Some(UsersSource::detect(p).map_err(|e| format!("Can't open the users file: {e}."))?)
        }
        None => None,
    };
    let input = Input {
        wxr: wxr.to_path_buf(),
        uploads,
        options,
        plan: None,
        users,
        wp_options: None,
        plugins: None,
    };
    let actor = Actor {
        id: actor_id,
        role: Role::Admin,
    };
    let result = run(state, actor, run_id, &input).await;
    let _ = tokio::fs::remove_dir_all(work_dir(state, run_id)).await;
    result.map(|r| (run_id, r))
}
