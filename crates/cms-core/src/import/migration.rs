//! A migration: one uploaded WordPress export with its inventory and mapping
//! plan (the wizard's Source → Inventory → Mapping steps, E14-04), and its dry
//! runs into a staging schema (E14-05). The export, the uploads copy and the
//! staging data root stay under `data/migrations/<id>/`.
//!
//! Staging is a schema of the main database, `staging_<id>`, with the core
//! migrations and the live types applied, served by its own [`AppState`]:
//! no modules, email captured, its own caches and data root. Nothing a dry
//! run writes touches production. Re-runs import into the same schema (the
//! id map makes them idempotent); it starts fresh when the plan has changed
//! since the last dry run, or on request.
//!
//! After each dry run every old URL is checked against staging (the per-URL
//! report, [`super::urls`]). The commit (E14-13) imports into the live site
//! as a core job ([`COMMIT_JOB`]): a crash or restart re-runs it, and the id
//! map turns what was already imported into "unchanged", so it resumes rather
//! than duplicates. Then the live site is checked the same way.

use std::collections::{BTreeMap, HashMap};
use std::io::BufReader;
use std::path::PathBuf;

use cms_wp::inventory::Inventory;
use cms_wp::wxr::{Entry, WxrReader};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use sha2::{Digest, Sha256};

use super::parity::RouterFetcher;
use super::plan::{self, MappedItem, MappingPlan};
use super::report::Report;
use super::urls::{self, UrlReport, UrlSummary};
use super::{Input, Options, Uploads};
use crate::error::{ApiError, ApiResult};
use crate::objects::Actor;
use crate::state::AppState;

/// Most items a preview maps.
pub const MAX_PREVIEW: usize = 20;

/// The job that imports a migration into the live site.
pub const COMMIT_JOB: &str = "core.import.commit";
/// The per-URL reports, in the migration's directory: against staging after a
/// dry run, against the live site after the commit.
pub const URLS_STAGING: &str = "urls-staging.json";
pub const URLS_LIVE: &str = "urls-live.json";

pub fn dir(state: &AppState, id: Uuid) -> PathBuf {
    state
        .config
        .data_dir
        .join("migrations")
        .join(id.to_string())
}

pub fn export_path(state: &AppState, id: Uuid) -> PathBuf {
    dir(state, id).join("export.xml")
}

/// The `wp-content/uploads` copy, extracted.
pub fn uploads_dir(state: &AppState, id: Uuid) -> PathBuf {
    dir(state, id).join("uploads")
}

/// The accounts file (a database dump or CSV), if one came with the export.
pub fn users_path(state: &AppState, id: Uuid) -> PathBuf {
    dir(state, id).join("users.dat")
}

fn users_source(state: &AppState, id: Uuid) -> Option<super::UsersSource> {
    let p = users_path(state, id);
    p.is_file()
        .then(|| super::UsersSource::detect(&p).ok())
        .flatten()
}

/// The default plan for a migration: the rules, then what the plugin
/// importers found.
fn default_plan(state: &AppState, id: Uuid, inv: &Inventory) -> MappingPlan {
    let types = state.types();
    let mut plan = plan::default_plan(inv, &types);
    if let Some(found) = super::plugins::Found::load(&dir(state, id)) {
        found.apply_to_plan(&mut plan, &types);
    }
    plan
}

/// Writes `bytes` to `path`, readable only by the owner.
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Replaces the uploaded users file (often a whole database dump) with a CSV
/// of just the accounts, readable only by the owner.
pub(crate) fn keep_only_accounts(
    path: &std::path::Path,
    users: &[cms_wp::dump::WpUser],
) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(cms_wp::dump::write_users_csv(users).as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// The Postgres schema a migration's dry runs import into.
pub fn staging_schema(id: Uuid) -> String {
    format!("staging_{}", id.simple())
}

/// Takes stock of the export already saved at [`export_path`] and records the
/// migration with the default plan.
pub async fn create(state: &AppState, actor: Uuid, id: Uuid, source: &str) -> ApiResult<()> {
    let inv = take_stock(state, id, export_path(state, id)).await?;
    let plan = default_plan(state, id, &inv);
    let has_uploads = uploads_dir(state, id).is_dir();
    sqlx::query(
        "INSERT INTO migrations (id, source, site_url, inventory, plan, actor, has_uploads)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(source)
    .bind(&inv.source.site_url)
    .bind(json!(inv))
    .bind(json!(plan))
    .bind(actor)
    .bind(has_uploads)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// The inventory of the export at `path`, with the migration's accounts file
/// when there is one (which is cut down to the accounts, and the site options
/// the import uses are kept beside it).
async fn take_stock(state: &AppState, id: Uuid, path: PathBuf) -> ApiResult<Inventory> {
    let users = users_source(state, id);
    let users_file = users_path(state, id);
    let options_file = dir(state, id).join("site-options.json");
    let plugins_file = dir(state, id).join(super::plugins::FILE);
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&path).map_err(ApiError::internal)?;
        let mut inv = cms_wp::parse_wxr(BufReader::new(file))
            .map(|wxr| Inventory::from_wxr(&wxr))
            .map_err(|e| ApiError::field("wxr", format!("That export can't be read: {e}.")))?;
        if let Some(src) = users {
            let list = src.read().map_err(|m| ApiError::field("users", m))?;
            inv.add_users(&list, src.kind());
            // The few site options the import uses, before the dump goes (a
            // CSV, or the accounts file kept from an earlier dump, has none).
            let options = src.options();
            if !options.is_empty() {
                std::fs::write(
                    options_file,
                    serde_json::to_vec(&options).map_err(ApiError::internal)?,
                )
                .map_err(ApiError::internal)?;
            }
            // What the plugin importers need from the dump (E16c), kept
            // beside it: forms' messages are personal data, so owner-only.
            if let super::UsersSource::Dump(dump) = &src {
                let found = super::plugins::Found::read_file(dump).map_err(|e| {
                    ApiError::field("users", format!("The database dump can't be read: {e}."))
                })?;
                if !found.is_empty() {
                    write_private(
                        &plugins_file,
                        &serde_json::to_vec(&found).map_err(ApiError::internal)?,
                    )
                    .map_err(ApiError::internal)?;
                }
            }
            // Keep only the accounts (owner-only), not the whole database dump.
            keep_only_accounts(&users_file, &list).map_err(ApiError::internal)?;
        }
        Ok::<_, ApiError>(inv)
    })
    .await
    .map_err(ApiError::internal)?
}

struct Row {
    inventory: Inventory,
    plan: MappingPlan,
    doc: Value,
    has_uploads: bool,
    dry_run_id: Option<Uuid>,
    dry_run_plan: Option<String>,
    commit_run_id: Option<Uuid>,
}

async fn load(state: &AppState, id: Uuid) -> ApiResult<Row> {
    #[allow(clippy::type_complexity)]
    let row: Option<(
        Value,
        Value,
        Value,
        bool,
        Option<Uuid>,
        Option<String>,
        Option<Uuid>,
    )> = sqlx::query_as(
        "SELECT inventory, plan, jsonb_build_object(
                  'id', id, 'source', source, 'site_url', site_url, 'has_uploads', has_uploads,
                  'created_at', created_at, 'updated_at', updated_at),
                has_uploads, dry_run_id, dry_run_plan, commit_run_id
           FROM migrations WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    let (inventory, plan, doc, has_uploads, dry_run_id, dry_run_plan, commit_run_id) =
        row.ok_or_else(ApiError::not_found)?;
    Ok(Row {
        inventory: serde_json::from_value(inventory).map_err(ApiError::internal)?,
        plan: serde_json::from_value(plan).map_err(ApiError::internal)?,
        doc,
        has_uploads,
        dry_run_id,
        dry_run_plan,
        commit_run_id,
    })
}

fn plan_hash(plan: &MappingPlan) -> String {
    hex::encode(Sha256::digest(serde_json::to_vec(plan).unwrap_or_default()))
}

/// The migration with its inventory, plan, any plan problems, and what the
/// plan can map onto.
pub async fn get(state: &AppState, id: Uuid) -> ApiResult<Value> {
    let row = load(state, id).await?;
    let types = state.types();
    let errors = plan::validate(&row.plan, &row.inventory, &types);
    let mut doc = row.doc;
    doc["dry_run"] = match row.dry_run_id {
        Some(run) => {
            let mut r = super::get_run(&state.pool, run)
                .await?
                .unwrap_or(Value::Null);
            if r.is_object() {
                r["plan_changed"] =
                    json!(row.dry_run_plan.as_deref() != Some(plan_hash(&row.plan).as_str()));
                r["staging_schema"] = json!(staging_schema(id));
            }
            r
        }
        None => Value::Null,
    };
    doc["commit"] = match row.commit_run_id {
        Some(run) => super::get_run(&state.pool, run)
            .await?
            .unwrap_or(Value::Null),
        None => Value::Null,
    };
    // Which run each URL report is for, and its counts (the rows are paged
    // through `GET /migrations/{id}/urls`).
    for (key, file) in [("urls_staging", URLS_STAGING), ("urls_live", URLS_LIVE)] {
        doc[key] = read_urls(state, id, file)
            .await
            .map(|r| json!({ "run_id": r.run_id, "summary": r.report.summary }))
            .unwrap_or(Value::Null);
    }
    doc["inventory"] = json!(row.inventory);
    doc["plan"] = json!(row.plan);
    doc["errors"] = json!(errors);
    doc["targets"] = targets(&types);
    // The plugin importers (E16c): every item's fate, and the CPT UI types
    // the site doesn't have yet.
    let schema_cr: Option<(String, String)> = sqlx::query_as(
        "SELECT cr.id, cr.status FROM migrations m JOIN change_requests cr ON cr.id = m.schema_change_request
          WHERE m.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    doc["plugins"] = match super::plugins::Found::load(&dir(state, id)) {
        Some(found) => json!({
            "summary": found.summary(),
            "items": found.items,
            "missing_schemas": found.missing_schemas(&types).keys().collect::<Vec<_>>(),
            "change_request": schema_cr.map(|(id, status)| json!({ "id": id, "status": status })),
        }),
        None => Value::Null,
    };
    Ok(doc)
}

/// Content types, taxonomies and each type's mappable fields.
fn targets(types: &crate::types::TypeRegistry) -> Value {
    let label = |t: &cms_schema::model::ObjectType| json!({ "id": t.id, "label": t.label.one });
    let mut fields = BTreeMap::new();
    for t in types.content_types() {
        let list: Vec<Value> = plan::mappable_fields(t)
            .into_iter()
            .map(|(name, ty)| json!({ "name": name, "type": ty }))
            .collect();
        fields.insert(t.id.clone(), list);
    }
    json!({
        "types": types.content_types().map(|t| label(t)).collect::<Vec<_>>(),
        "taxonomies": types.all().iter().filter(|t| t.is_taxonomy()).map(|t| label(t)).collect::<Vec<_>>(),
        "fields": fields,
    })
}

/// Opens a change request adding the schemas of the CPT UI types the site
/// doesn't have yet (E16c-03). Once it's approved and released, the types
/// are on the site and the plan maps their items. Returns its id.
pub async fn propose_schemas(state: &AppState, actor: Uuid, id: Uuid) -> ApiResult<String> {
    let found = super::plugins::Found::load(&dir(state, id))
        .ok_or_else(|| ApiError::bad_request("This migration found no plugin types."))?;
    let files = found.missing_schemas(&state.types());
    if files.is_empty() {
        return Err(ApiError::bad_request(
            "The site already has every type this migration found.",
        ));
    }
    let open: Option<String> = sqlx::query_scalar(
        "SELECT cr.id FROM migrations m JOIN change_requests cr ON cr.id = m.schema_change_request
          WHERE m.id = $1
            AND cr.status NOT IN ('released', 'monitored', 'failed', 'discarded', 'rolled_back')",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    if let Some(cr) = open {
        return Ok(cr);
    }
    let types: Vec<String> = files
        .keys()
        .map(|p| {
            p.trim_start_matches("schemas/")
                .trim_end_matches(".toml")
                .to_string()
        })
        .collect();
    let cr = crate::releases::change_requests::new_id();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO change_requests (id, title, branch, created_by, source, agent, model, request)
         VALUES ($1, $2, $3, $4, 'external', 'wordpress import', 'none', $5)",
    )
    .bind(&cr)
    .bind(format!("Add the types from the WordPress site: {}", types.join(", ")))
    .bind(format!("cr/{cr}"))
    .bind(actor)
    .bind(format!(
        "The WordPress migration found these post types and taxonomies (CPT UI, with their ACF fields): {}. Approving adds them, so their items can be imported.",
        types.join(", ")
    ))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE migrations SET schema_change_request = $2, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&cr)
    .execute(&mut *tx)
    .await?;
    crate::audit::record(
        &mut *tx,
        Some(actor),
        "migration.schemas_proposed",
        Some(&cr),
        json!({ "migration": id, "types": types }),
    )
    .await?;
    crate::agent::enqueue_builder(
        &mut tx,
        crate::agent::JOB_SCHEMAS,
        json!({ "job": "schemas", "change_request": cr, "files": files }),
    )
    .await?;
    tx.commit().await?;
    Ok(cr)
}

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<Value>> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'source', source, 'site_url', site_url,
                                   'created_at', created_at, 'updated_at', updated_at)
           FROM migrations ORDER BY created_at DESC, id DESC LIMIT 50",
    )
    .fetch_all(pool)
    .await
}

/// Saves an edited plan. Rows it leaves out get their defaults; a plan with
/// problems is refused with each one keyed by its path.
pub async fn save_plan(state: &AppState, id: Uuid, edited: MappingPlan) -> ApiResult<MappingPlan> {
    let inventory = load(state, id).await?.inventory;
    let types = state.types();
    let plan = plan::normalize(edited, &default_plan(state, id, &inventory));
    let errors = plan::validate(&plan, &inventory, &types);
    if !errors.is_empty() {
        return Err(ApiError::validation(
            errors.into_iter().map(|e| (e.path, e.message)).collect(),
        ));
    }
    sqlx::query("UPDATE migrations SET plan = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(json!(plan))
        .execute(&state.pool)
        .await?;
    Ok(plan)
}

/// Items mapped by the saved plan, as the dry run will map them: one by id,
/// or the first `limit` of a post type.
pub async fn preview(
    state: &AppState,
    id: Uuid,
    post_type: Option<String>,
    wp_id: Option<u64>,
    limit: usize,
) -> ApiResult<Vec<MappedItem>> {
    let plan = load(state, id).await?.plan;
    let path = export_path(state, id);
    let types = state.types();
    let limit = limit.clamp(1, MAX_PREVIEW);
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(&path).map_err(ApiError::internal)?;
        let mut r = WxrReader::new(BufReader::new(file));
        let mut out = Vec::new();
        // Streams until it has enough, so a preview of a big export stays quick.
        while let Some(entry) = r.next_entry().map_err(ApiError::internal)? {
            let Entry::Item(item) = entry else { continue };
            let wanted = match (wp_id, &post_type) {
                (Some(want), _) => item.post_id == want,
                (None, Some(pt)) => &item.post_type == pt,
                (None, None) => plan.types.iter().any(|t| t.from == item.post_type),
            };
            if wanted {
                out.push(plan::apply(&plan, &item, &types));
                if out.len() >= limit || wp_id.is_some() {
                    break;
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(ApiError::internal)?
}

/// The staging site's state: the `staging_<id>` schema (created and migrated
/// when needed) with the live types and theme, no modules, email captured, and
/// its own data root.
pub async fn staging_state(main: &AppState, id: Uuid) -> ApiResult<AppState> {
    let schema = staging_schema(id);
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA IF NOT EXISTS {schema}"
    )))
    .execute(&main.pool)
    .await?;
    let options = (*main.pool.connect_options())
        .clone()
        .options([("search_path", schema.as_str())]);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await?;
    let types = (*main.active().types).clone();
    crate::db::migrate(&pool, &types)
        .await
        .map_err(ApiError::internal)?;
    let mut config = main.config.clone();
    config.data_dir = dir(main, id).join("staging");
    let staging = AppState::with_renderer(config, pool, types, main.renderer());
    staging.force_email_capture();
    staging.set_permalinks((*main.permalinks()).clone());
    Ok(staging)
}

/// Drops the staging schema and its data root.
pub async fn reset_staging(main: &AppState, id: Uuid) -> ApiResult<()> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {} CASCADE",
        staging_schema(id)
    )))
    .execute(&main.pool)
    .await?;
    let _ = tokio::fs::remove_dir_all(dir(main, id).join("staging")).await;
    Ok(())
}

/// A queued dry run, ready to run.
pub struct DryRun {
    pub run_id: Uuid,
    migration: Uuid,
    staging: AppState,
    actor: Actor,
    input: Input,
}

/// How a dry run runs (the `POST /migrations/{id}/dry-run` body).
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct DryRunOptions {
    /// Start from an empty staging site even when the plan hasn't changed.
    #[serde(default)]
    pub reset: bool,
    /// Fetch media the uploads copy lacks from the original site.
    #[serde(default)]
    pub fetch_media: bool,
    /// Other hosts media may be fetched from (offloaded uploads).
    #[serde(default)]
    pub fetch_hosts: Vec<String>,
}

/// Checks the plan, starts a fresh staging when needed, and records the run.
pub async fn prepare_dry_run(
    main: &AppState,
    actor: Actor,
    id: Uuid,
    opts: DryRunOptions,
) -> ApiResult<DryRun> {
    let reset = opts.reset;
    let row = load(main, id).await?;
    let errors = plan::validate(&row.plan, &row.inventory, &main.types());
    if !errors.is_empty() {
        return Err(ApiError::validation(
            errors.into_iter().map(|e| (e.path, e.message)).collect(),
        ));
    }
    if let Some(prev) = row.dry_run_id {
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM import_runs WHERE id = $1")
                .bind(prev)
                .fetch_optional(&main.pool)
                .await?;
        if matches!(status.as_deref(), Some("queued" | "running")) {
            return Err(ApiError::conflict(
                "dry_run_running",
                "A dry run of this migration is already running.",
            ));
        }
    }
    let hash = plan_hash(&row.plan);
    // A changed plan can leave stale data behind (an ext key under its old
    // name, an item now skipped): start from an empty staging site.
    if reset || (row.dry_run_id.is_some() && row.dry_run_plan.as_deref() != Some(hash.as_str())) {
        reset_staging(main, id).await?;
    }
    let staging = staging_state(main, id).await?;
    // The acting admin exists in staging too, as the author of last resort.
    let me: Option<(String, String, String)> =
        sqlx::query_as("SELECT email, display_name, role FROM users WHERE id = $1")
            .bind(actor.id)
            .fetch_optional(&main.pool)
            .await?;
    if let Some((email, name, role)) = me {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, role) VALUES ($1, $2, $3, $4)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(actor.id)
        .bind(email)
        .bind(name)
        .bind(role)
        .execute(&staging.pool)
        .await?;
    }
    let run_id = Uuid::now_v7();
    let source = row.doc["source"].as_str().unwrap_or_default();
    // Nobody edits staging, so a re-run always refreshes what it imported.
    let options = Options {
        fetch_media: opts.fetch_media,
        overwrite: true,
        fetch_hosts: opts.fetch_hosts,
        remove_missing: false,
    };
    super::create_run(
        &main.pool,
        run_id,
        actor.id,
        &format!("dry run: {source}"),
        &options,
    )
    .await?;
    sqlx::query("UPDATE migrations SET dry_run_id = $2, dry_run_plan = $3, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(run_id)
        .bind(&hash)
        .execute(&main.pool)
        .await?;
    let input = Input {
        wxr: export_path(main, id),
        uploads: row.has_uploads.then(|| Uploads::Dir(uploads_dir(main, id))),
        options,
        plan: Some(row.plan),
        users: users_source(main, id),
        wp_options: std::fs::read(dir(main, id).join("site-options.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok()),
        plugins: super::plugins::Found::load(&dir(main, id)),
    };
    Ok(DryRun {
        run_id,
        migration: id,
        staging,
        actor,
        input,
    })
}

impl DryRun {
    /// Runs it to the end; the outcome is also recorded on the run.
    pub async fn run(self, main: &AppState) -> Result<Report, String> {
        let report = super::run_logged(
            &self.staging,
            &main.pool,
            self.actor,
            self.run_id,
            &self.input,
        )
        .await?;
        if let Err(e) = check_urls(
            main,
            self.migration,
            self.run_id,
            &self.input,
            &report,
            &self.staging,
            URLS_STAGING,
        )
        .await
        {
            tracing::warn!(run_id = %self.run_id, error = %e, "the staging URL check failed");
        }
        Ok(report)
    }

    /// Runs it in the background.
    pub fn spawn(self, main: AppState) {
        tokio::spawn(async move {
            let run_id = self.run_id;
            let worker = {
                let main = main.clone();
                tokio::spawn(async move { self.run(&main).await })
            };
            if let Err(e) = worker.await {
                tracing::error!(%run_id, error = %e, "dry run panicked");
                let _ = super::finish(
                    &main.pool,
                    run_id,
                    "failed",
                    None,
                    Some("The dry run crashed."),
                )
                .await;
            }
        });
    }
}

/// A saved per-URL report and the run it checked.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedUrls {
    pub run_id: Uuid,
    #[serde(flatten)]
    pub report: UrlReport,
}

pub async fn read_urls(state: &AppState, id: Uuid, file: &str) -> Option<SavedUrls> {
    let bytes = tokio::fs::read(dir(state, id).join(file)).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Checks every old URL in the export against `site` (in-process) and saves
/// the report as `file` in the migration's directory.
async fn check_urls(
    main: &AppState,
    id: Uuid,
    run_id: Uuid,
    input: &Input,
    import: &Report,
    site: &AppState,
    file: &str,
) -> Result<UrlSummary, String> {
    let path = input.wxr.clone();
    let wxr = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        cms_wp::parse_wxr(BufReader::new(f)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let skipped: HashMap<String, String> = input
        .plan
        .as_ref()
        .map(|p| {
            p.types
                .iter()
                .filter(|r| r.action == plan::Action::Skip)
                .map(|r| {
                    let why = r
                        .reason
                        .clone()
                        .unwrap_or_else(|| "skipped in the plan".into());
                    (r.from.clone(), why)
                })
                .collect()
        })
        .unwrap_or_default();
    let list = urls::old_urls(&wxr, &skipped, import);
    let host = url::Url::parse(&site.config.base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    let fetcher = RouterFetcher::new(crate::server::app(site.clone()));
    let report = urls::check(&fetcher, &host, list).await;
    let summary = report.summary.clone();
    let saved = serde_json::to_vec(&SavedUrls { run_id, report }).map_err(|e| e.to_string())?;
    let target = dir(main, id).join(file);
    let tmp = target.with_extension("json.tmp");
    tokio::fs::write(&tmp, saved)
        .await
        .map_err(|e| e.to_string())?;
    tokio::fs::rename(&tmp, &target)
        .await
        .map_err(|e| e.to_string())?;
    Ok(summary)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CommitPayload {
    migration: Uuid,
    run_id: Uuid,
}

/// Starts the commit into the live site: needs a finished dry run of the
/// current plan. Returns the run to poll.
pub async fn start_commit(main: &AppState, actor: Actor, id: Uuid) -> ApiResult<Uuid> {
    let row = load(main, id).await?;
    let errors = plan::validate(&row.plan, &row.inventory, &main.types());
    if !errors.is_empty() {
        return Err(ApiError::validation(
            errors.into_iter().map(|e| (e.path, e.message)).collect(),
        ));
    }
    let status = |run: Option<Uuid>| async move {
        match run {
            Some(r) => {
                sqlx::query_scalar::<_, String>("SELECT status FROM import_runs WHERE id = $1")
                    .bind(r)
                    .fetch_optional(&main.pool)
                    .await
                    .map(|s| s.unwrap_or_default())
            }
            None => Ok(String::new()),
        }
    };
    let dry = status(row.dry_run_id).await?;
    if dry != "done" || row.dry_run_plan.as_deref() != Some(plan_hash(&row.plan).as_str()) {
        return Err(ApiError::conflict(
            "dry_run_needed",
            "Run a dry run of the current plan first, and check its report.",
        ));
    }
    if matches!(
        status(row.commit_run_id).await?.as_str(),
        "queued" | "running"
    ) {
        return Err(ApiError::conflict(
            "commit_running",
            "This migration is already being imported.",
        ));
    }
    // Media as the dry run got it.
    let dry_options: Option<Value> =
        sqlx::query_scalar("SELECT options FROM import_runs WHERE id = $1")
            .bind(row.dry_run_id)
            .fetch_optional(&main.pool)
            .await?;
    let dry_options: Options = dry_options
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let options = Options {
        overwrite: false,
        ..dry_options
    };
    let source = row.doc["source"].as_str().unwrap_or_default().to_string();
    queue_commit(main, actor, id, &source, &options, "migration.commit").await
}

/// Records the run and queues [`COMMIT_JOB`] for it, with an audit entry.
async fn queue_commit(
    main: &AppState,
    actor: Actor,
    id: Uuid,
    source: &str,
    options: &Options,
    action: &str,
) -> ApiResult<Uuid> {
    let run_id = Uuid::now_v7();
    let mut tx = main.pool.begin().await?;
    super::create_run(
        &mut *tx,
        run_id,
        actor.id,
        &format!("import: {source}"),
        options,
    )
    .await?;
    sqlx::query(
        "UPDATE migrations SET commit_run_id = $2, committed_by = $3, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(run_id)
    .bind(actor.id)
    .execute(&mut *tx)
    .await?;
    let payload = serde_json::to_vec(&CommitPayload {
        migration: id,
        run_id,
    })
    .map_err(ApiError::internal)?;
    crate::jobs::enqueue(
        &mut *tx,
        crate::jobs::NewJob {
            max_attempts: 3,
            dedupe_key: Some(format!("import-commit:{run_id}")),
            ..crate::jobs::NewJob::new(COMMIT_JOB, payload)
        },
    )
    .await?;
    crate::audit::record(
        &mut *tx,
        Some(actor.id),
        action,
        Some(&id.to_string()),
        json!({ "run_id": run_id, "source": source }),
    )
    .await?;
    tx.commit().await?;
    Ok(run_id)
}

/// [`COMMIT_JOB`]: imports the migration into the live site. At least once:
/// a re-run (after a crash, or a retry) imports into what's there, and the id
/// map makes items already imported "unchanged". The job's lease is renewed
/// while it runs, so a long import isn't handed to a second worker.
pub async fn run_commit_job(main: &AppState, job: &crate::jobs::ClaimedJob) -> Result<(), String> {
    let p: CommitPayload =
        serde_json::from_slice(&job.payload).map_err(|e| format!("bad commit payload: {e}"))?;
    let row = load(main, p.migration).await.map_err(|e| e.message)?;
    if row.commit_run_id != Some(p.run_id) {
        // A newer commit replaced this one.
        return Ok(());
    }
    let run: Option<(String, Uuid)> =
        sqlx::query_as("SELECT status, actor FROM import_runs WHERE id = $1")
            .bind(p.run_id)
            .fetch_optional(&main.pool)
            .await
            .map_err(|e| e.to_string())?;
    let Some((status, actor_id)) = run else {
        return Err("the commit's run is gone".into());
    };
    if status == "done" {
        return Ok(());
    }
    let role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE id = $1")
        .bind(actor_id)
        .fetch_optional(&main.pool)
        .await
        .map_err(|e| e.to_string())?;
    let actor = Actor {
        id: actor_id,
        role: role
            .as_deref()
            .and_then(crate::auth::Role::parse)
            .ok_or("the admin who started the commit no longer exists")?,
    };
    let options: Value = sqlx::query_scalar("SELECT options FROM import_runs WHERE id = $1")
        .bind(p.run_id)
        .fetch_one(&main.pool)
        .await
        .map_err(|e| e.to_string())?;
    let input = Input {
        wxr: export_path(main, p.migration),
        uploads: row
            .has_uploads
            .then(|| Uploads::Dir(uploads_dir(main, p.migration))),
        options: serde_json::from_value(options).unwrap_or_default(),
        plan: Some(row.plan),
        users: users_source(main, p.migration),
        wp_options: std::fs::read(dir(main, p.migration).join("site-options.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok()),
        plugins: super::plugins::Found::load(&dir(main, p.migration)),
    };
    // Stops with the job, however it ends (aborting the job drops this).
    struct Heartbeat(tokio::task::JoinHandle<()>);
    impl Drop for Heartbeat {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let heartbeat = Heartbeat({
        let pool = main.pool.clone();
        let job_id = job.id;
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                let _ =
                    crate::jobs::extend_lease(&pool, job_id, std::time::Duration::from_secs(300))
                        .await;
            }
        })
    });
    let result = super::run_logged(main, &main.pool, actor, p.run_id, &input).await;
    drop(heartbeat);
    let report = result?;
    // The password hashes aren't needed once the accounts exist here.
    if let Some(path) = users_source(main, p.migration).map(|_| users_path(main, p.migration)) {
        let _ = std::fs::remove_file(path);
    }
    if let Err(e) = check_urls(
        main,
        p.migration,
        p.run_id,
        &input,
        &report,
        main,
        URLS_LIVE,
    )
    .await
    {
        tracing::warn!(run_id = %p.run_id, error = %e, "the live URL check failed");
    }
    Ok(())
}

/// Where a delta import's newer export waits until it's accepted.
pub fn delta_path(state: &AppState, id: Uuid) -> PathBuf {
    dir(state, id).join("export-delta.xml")
}

/// A delta import (E14-14): a newer export of the same site, saved at
/// [`delta_path`], replaces the migration's export and is imported into the
/// live site with the saved plan. Changed items are updated (unless edited
/// here), new ones created, and items the export no longer has go to the
/// trash. Needs a finished commit.
pub async fn start_delta(main: &AppState, actor: Actor, id: Uuid, source: &str) -> ApiResult<Uuid> {
    let row = load(main, id).await?;
    let commit: Option<(String, Value)> =
        sqlx::query_as("SELECT status, options FROM import_runs WHERE id = $1")
            .bind(row.commit_run_id)
            .fetch_optional(&main.pool)
            .await?;
    let previous = match commit {
        Some((status, options)) if status == "done" => options,
        Some((status, _)) if status == "queued" || status == "running" => {
            return Err(ApiError::conflict(
                "commit_running",
                "This migration is already being imported.",
            ));
        }
        _ => {
            return Err(ApiError::conflict(
                "commit_needed",
                "Import into the live site first; a delta import brings over what changed since.",
            ));
        }
    };
    let inv = take_stock(main, id, delta_path(main, id)).await?;
    let site = row.doc["site_url"].as_str().unwrap_or_default();
    if inv.source.site_url.trim_end_matches('/') != site.trim_end_matches('/') {
        return Err(ApiError::field(
            "wxr",
            format!(
                "This export is from {}, not {site}: start a new migration for another site.",
                inv.source.site_url
            ),
        ));
    }
    let types = main.types();
    let plan = plan::normalize(row.plan, &plan::default_plan(&inv, &types));
    let errors = plan::validate(&plan, &inv, &types);
    if !errors.is_empty() {
        return Err(ApiError::validation(
            errors.into_iter().map(|e| (e.path, e.message)).collect(),
        ));
    }
    tokio::fs::rename(delta_path(main, id), export_path(main, id))
        .await
        .map_err(ApiError::internal)?;
    sqlx::query(
        "UPDATE migrations SET inventory = $2, plan = $3, source = $4, has_uploads = $5, updated_at = now()
          WHERE id = $1",
    )
    .bind(id)
    .bind(json!(inv))
    .bind(json!(plan))
    .bind(source)
    .bind(uploads_dir(main, id).is_dir())
    .execute(&main.pool)
    .await?;
    let options = Options {
        overwrite: false,
        remove_missing: true,
        ..serde_json::from_value(previous).unwrap_or_default()
    };
    queue_commit(main, actor, id, source, &options, "migration.delta").await
}
