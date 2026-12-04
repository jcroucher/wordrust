//! Postgres: the pool, core migrations, and object-type tables from the schemas.

use std::str::FromStr;
use std::time::Duration;

use anyhow::Context;
use cms_schema::ddl::{self, Step};
use cms_schema::diff;
use cms_schema::model::ObjectType;
use sha2::{Digest, Sha256};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};

use crate::backfill::{self, BackfillOptions};
use crate::types::TypeRegistry;

/// Core migrations, applied in order. Expand-only: never edit a shipped file, add one.
const CORE_MIGRATIONS: &[(i32, &str, &str)] = &[
    (1, "core", include_str!("../migrations/0001_core.sql")),
    (2, "import", include_str!("../migrations/0002_import.sql")),
    (
        3,
        "extension",
        include_str!("../migrations/0003_extension.sql"),
    ),
    (
        4,
        "releases",
        include_str!("../migrations/0004_releases.sql"),
    ),
    (6, "builder", include_str!("../migrations/0006_builder.sql")),
    (7, "agent", include_str!("../migrations/0007_agent.sql")),
    (8, "mcp", include_str!("../migrations/0008_mcp.sql")),
    (
        9,
        "accounts_email",
        include_str!("../migrations/0009_accounts_email.sql"),
    ),
    (
        10,
        "content",
        include_str!("../migrations/0010_content.sql"),
    ),
    (11, "media", include_str!("../migrations/0011_media.sql")),
    (12, "domain", include_str!("../migrations/0012_domain.sql")),
    (
        14,
        "cache_invalidation",
        include_str!("../migrations/0014_cache_invalidation.sql"),
    ),
    (
        16,
        "email_secrets",
        include_str!("../migrations/0016_email_secrets.sql"),
    ),
    (
        30,
        "backfills",
        include_str!("../migrations/0030_backfills.sql"),
    ),
    (
        31,
        "release_pinning",
        include_str!("../migrations/0031_release_pinning.sql"),
    ),
    (40, "remote", include_str!("../migrations/0040_remote.sql")),
    (
        41,
        "trusted_main",
        include_str!("../migrations/0041_trusted_main.sql"),
    ),
    (
        42,
        "module_installs",
        include_str!("../migrations/0042_module_installs.sql"),
    ),
    (
        43,
        "crate_allowlist",
        include_str!("../migrations/0043_crate_allowlist.sql"),
    ),
    (
        44,
        "perf_overrides",
        include_str!("../migrations/0044_perf_overrides.sql"),
    ),
    (
        45,
        "agent_budget",
        include_str!("../migrations/0045_agent_budget.sql"),
    ),
    (
        46,
        "log_events",
        include_str!("../migrations/0046_log_events.sql"),
    ),
    (
        47,
        "crate_requests",
        include_str!("../migrations/0047_crate_requests.sql"),
    ),
    (
        48,
        "ai_eval_runs",
        include_str!("../migrations/0048_ai_eval_runs.sql"),
    ),
    (
        49,
        "migrations",
        include_str!("../migrations/0049_migrations.sql"),
    ),
    (
        50,
        "dry_runs",
        include_str!("../migrations/0050_dry_runs.sql"),
    ),
    (
        51,
        "import_created",
        include_str!("../migrations/0051_import_created.sql"),
    ),
    (
        52,
        "migration_commit",
        include_str!("../migrations/0052_migration_commit.sql"),
    ),
    (53, "oauth", include_str!("../migrations/0053_oauth.sql")),
    (
        54,
        "mcp_confirmations",
        include_str!("../migrations/0054_mcp_confirmations.sql"),
    ),
    (
        55,
        "theme_drafts",
        include_str!("../migrations/0055_theme_drafts.sql"),
    ),
    (
        56,
        "change_request_scope",
        include_str!("../migrations/0056_change_request_scope.sql"),
    ),
    (
        57,
        "theme_uploads",
        include_str!("../migrations/0057_theme_uploads.sql"),
    ),
    (58, "forms", include_str!("../migrations/0058_forms.sql")),
    (
        59,
        "migration_schemas",
        include_str!("../migrations/0059_migration_schemas.sql"),
    ),
    (
        60,
        "plugin_conversions",
        include_str!("../migrations/0060_plugin_conversions.sql"),
    ),
    (
        61,
        "plugin_conversion_pipeline",
        include_str!("../migrations/0061_plugin_conversion_pipeline.sql"),
    ),
    (
        62,
        "commerce",
        include_str!("../migrations/0062_commerce.sql"),
    ),
];

/// One advisory-lock key for all schema changes, so two `cms` processes starting
/// together don't race.
const MIGRATION_LOCK: i64 = 0x636d_735f_6d69_6772; // "cms_migr"

pub async fn connect(url: &str) -> anyhow::Result<PgPool> {
    let tuning = PoolTuning::from_env();
    let options = connect_options(url)?.statement_cache_capacity(tuning.statement_cache);
    PgPoolOptions::new()
        .max_connections(tuning.max_connections)
        .min_connections(tuning.min_connections)
        .acquire_timeout(tuning.acquire_timeout)
        .idle_timeout(tuning.idle_timeout)
        // A pooled connection is pinged before use only when it sat idle
        // for a while; on a busy pool the ping is one round trip per query.
        .test_before_acquire(false)
        .connect_with(options)
        .await
        .context("connecting to Postgres")
}

/// Connection options for `url`, with the OS user when the URL names none.
pub fn connect_options(url: &str) -> anyhow::Result<PgConnectOptions> {
    let mut options = PgConnectOptions::from_str(url).context("parsing the database URL")?;
    // `postgres:///db?host=/tmp` names no user; use the OS user like psql does.
    if !url_has_user(url)
        && let Ok(user) = std::env::var("PGUSER").or_else(|_| std::env::var("USER"))
    {
        options = options.username(&user);
    }
    Ok(options)
}

/// The newest core migration this binary knows (bundles from a newer core
/// can't be imported).
pub fn latest_core_migration() -> i32 {
    CORE_MIGRATIONS.last().map_or(0, |m| m.0)
}

/// Pool settings (E15-08, docs/performance.md §5 "Connections"). Defaults
/// are for the reference box: 2 vCPU with Postgres on the same host, where
/// more connections than ~4× the cores only queue inside Postgres.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolTuning {
    /// `CMS_DB_POOL_MAX` (default 16).
    pub max_connections: u32,
    /// `CMS_DB_POOL_MIN` (default 2): kept open so a burst after a quiet
    /// spell doesn't pay connection setup.
    pub min_connections: u32,
    /// `CMS_DB_ACQUIRE_TIMEOUT_MS` (default 5000).
    pub acquire_timeout: Duration,
    /// `CMS_DB_IDLE_TIMEOUT_S` (default 600).
    pub idle_timeout: Option<Duration>,
    /// `CMS_DB_STATEMENT_CACHE` (default 512): prepared statements kept per
    /// connection. Generated SQL differs per type, list shape and batch
    /// composition, so sqlx's default of 100 churns on a site with a few
    /// types.
    pub statement_cache: usize,
}

impl Default for PoolTuning {
    fn default() -> Self {
        Self {
            max_connections: 16,
            min_connections: 2,
            acquire_timeout: Duration::from_secs(5),
            idle_timeout: Some(Duration::from_secs(600)),
            statement_cache: 512,
        }
    }
}

impl PoolTuning {
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let d = Self::default();
        let num = |k: &str| get(k).and_then(|v| v.trim().parse::<u64>().ok());
        let max_connections = num("CMS_DB_POOL_MAX")
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .unwrap_or(d.max_connections);
        Self {
            max_connections,
            min_connections: num("CMS_DB_POOL_MIN")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(d.min_connections)
                .min(max_connections),
            acquire_timeout: num("CMS_DB_ACQUIRE_TIMEOUT_MS")
                .map(Duration::from_millis)
                .unwrap_or(d.acquire_timeout),
            idle_timeout: match num("CMS_DB_IDLE_TIMEOUT_S") {
                Some(0) => None,
                Some(n) => Some(Duration::from_secs(n)),
                None => d.idle_timeout,
            },
            statement_cache: num("CMS_DB_STATEMENT_CACHE")
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(d.statement_cache),
        }
    }
}

fn url_has_user(url: &str) -> bool {
    url.split_once("://")
        .map(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("").contains('@'))
        .unwrap_or(false)
}

/// Applies pending core migrations, then creates or evolves object-type tables.
pub async fn migrate(pool: &PgPool, types: &TypeRegistry) -> anyhow::Result<()> {
    let mut conn = pool.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *conn)
        .await?;
    let result = async {
        migrate_core(pool).await?;
        apply_types(pool, types).await
    }
    .await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *conn)
        .await?;
    result
}

async fn migrate_core(pool: &PgPool) -> anyhow::Result<()> {
    migrate_core_to(pool, i32::MAX).await
}

/// Applies core migrations up to and including `version` (a restore builds
/// the schema a snapshot's data was written for, loads it, then migrates on).
pub async fn migrate_core_to(pool: &PgPool, version: i32) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS core_migrations (
           version integer PRIMARY KEY,
           name text NOT NULL,
           applied_at timestamptz NOT NULL DEFAULT now()
         )",
    )
    .execute(pool)
    .await?;
    let up_to = version;
    for &(version, name, sql) in CORE_MIGRATIONS.iter().filter(|m| m.0 <= up_to) {
        let applied: Option<i32> =
            sqlx::query_scalar("SELECT version FROM core_migrations WHERE version = $1")
                .bind(version)
                .fetch_optional(pool)
                .await?;
        if applied.is_some() {
            continue;
        }
        let mut tx = pool.begin().await?;
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .with_context(|| format!("core migration {version} ({name})"))?;
        sqlx::query("INSERT INTO core_migrations (version, name) VALUES ($1, $2)")
            .bind(version)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::info!(version, name, "applied core migration");
    }
    Ok(())
}

/// The schema hash recorded in `object_types`.
fn schema_hash(ty: &ObjectType) -> anyhow::Result<String> {
    let json = serde_json::to_vec(ty)?;
    Ok(hex::encode(Sha256::digest(&json)))
}

/// Creates or evolves the tables of `types` (expand-only). Backfills a killed
/// process left unfinished (outside any release) are finished first.
pub async fn apply_types(pool: &PgPool, types: &TypeRegistry) -> anyhow::Result<()> {
    let opts = BackfillOptions::default();
    backfill::resume(pool, None, &opts).await?;
    let plan = plan_types(pool, types).await?;
    apply_plan_with(pool, &plan, None, &opts).await
}

/// How one object type gets from its applied schema to the loaded one.
pub struct TypeChange {
    pub ty: std::sync::Arc<ObjectType>,
    hash: String,
    /// The applied version; `None` when the type is new.
    pub from_version: Option<u32>,
    /// `create`, `additive` or `backfill`.
    pub class: &'static str,
    steps: Vec<Step>,
}

/// Compares `types` with what `object_types` records and returns the changes
/// needed, without applying anything. Fails, listing every destructive change,
/// when any type can't be migrated expand-only (data-model §6.3). Types missing
/// from `types` are left alone: their tables stay (expand-only).
pub async fn plan_types(pool: &PgPool, types: &TypeRegistry) -> anyhow::Result<Vec<TypeChange>> {
    let mut plan = Vec::new();
    let mut refused = Vec::new();
    for ty in types.all() {
        let hash = schema_hash(ty)?;
        let applied: Option<(String, i32, serde_json::Value)> =
            sqlx::query_as("SELECT hash, version, schema FROM object_types WHERE id = $1")
                .bind(&ty.id)
                .fetch_optional(pool)
                .await?;
        match applied {
            Some((old_hash, _, _)) if old_hash == hash => {}
            Some((_, version, old)) => {
                let old: ObjectType =
                    serde_json::from_value(old).context("decoding applied schema")?;
                let migration =
                    diff::diff(&old, ty).map_err(|e| anyhow::anyhow!("{}: {e}", ty.id))?;
                let rejected = migration.rejected();
                if !rejected.is_empty() {
                    let why: Vec<String> = rejected
                        .iter()
                        .map(|c| format!("  {}: {}", c.what, c.reason.clone().unwrap_or_default()))
                        .collect();
                    refused.push(format!(
                        "{} v{} → v{} is destructive and not allowed:\n{}",
                        ty.id,
                        migration.from,
                        migration.to,
                        why.join("\n")
                    ));
                    continue;
                }
                let steps = migration.steps();
                let class = if steps.iter().any(|s| matches!(s, Step::Backfill(_))) {
                    "backfill"
                } else {
                    "additive"
                };
                plan.push(TypeChange {
                    ty: ty.clone(),
                    hash,
                    from_version: u32::try_from(version).ok(),
                    class,
                    steps,
                });
            }
            None => plan.push(TypeChange {
                ty: ty.clone(),
                hash,
                from_version: None,
                class: "create",
                steps: ddl::create_type(ty),
            }),
        }
    }
    if !refused.is_empty() {
        anyhow::bail!("{}", refused.join("\n"));
    }
    Ok(plan)
}

/// Applies a plan from [`plan_types`] under the schema advisory lock. With
/// `release`, each type's migration is journalled in `migration_runs` (E10-04);
/// a migration with backfill steps is journalled either way, so the backfill
/// can be resumed (E10-08).
pub async fn apply_plan(
    pool: &PgPool,
    plan: &[TypeChange],
    release: Option<uuid::Uuid>,
) -> anyhow::Result<()> {
    apply_plan_with(pool, plan, release, &BackfillOptions::default()).await
}

/// [`apply_plan`] with explicit backfill options. When a backfill stops early
/// (the test hook), the error is a [`backfill::Stopped`].
pub async fn apply_plan_with(
    pool: &PgPool,
    plan: &[TypeChange],
    release: Option<uuid::Uuid>,
    opts: &BackfillOptions,
) -> anyhow::Result<()> {
    for change in plan {
        let backfill = backfill::steps(&change.steps);
        let run = match release {
            release_id if release_id.is_some() || !backfill.is_empty() => {
                let id = uuid::Uuid::now_v7();
                sqlx::query(
                    "INSERT INTO migration_runs (id, release_id, type_id, from_version, to_version, class)
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(id)
                .bind(release_id)
                .bind(&change.ty.id)
                .bind(change.from_version.and_then(|v| i32::try_from(v).ok()))
                .bind(i32::try_from(change.ty.version)?)
                .bind(change.class)
                .execute(pool)
                .await?;
                Some(id)
            }
            _ => None,
        };
        let journal = run
            .filter(|_| !backfill.is_empty())
            .map(|id| (id, &backfill[..]));
        let result = run_steps(pool, &change.ty, &change.hash, &change.steps, journal)
            .await
            .with_context(|| format!("applying schema {}", change.ty.id));
        match (run, &result) {
            // The schema is recorded and the backfill journalled: the runner
            // marks the run done (or failed) when it finishes.
            (Some(id), Ok(())) if !backfill.is_empty() => {
                backfill::run(pool, id, opts)
                    .await
                    .with_context(|| format!("backfilling {}", change.ty.id))?;
            }
            (Some(id), _) => {
                let (status, error) = match &result {
                    Ok(()) => ("done", None),
                    Err(e) => ("failed", Some(format!("{e:#}"))),
                };
                sqlx::query(
                    "UPDATE migration_runs SET status = $2, error = $3, finished_at = now() WHERE id = $1",
                )
                .bind(id)
                .bind(status)
                .bind(error)
                .execute(pool)
                .await?;
            }
            (None, _) => {}
        }
        result?;
        tracing::info!(type_id = %change.ty.id, version = change.ty.version, class = change.class, "applied object type");
    }
    Ok(())
}

/// Takes the schema advisory lock for the duration of `f` (so a deploy and a
/// starting process never migrate at once).
pub async fn with_schema_lock<T>(
    pool: &PgPool,
    f: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let mut conn = pool.acquire().await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *conn)
        .await?;
    let result = f.await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *conn)
        .await?;
    result
}

/// Runs the first three of the migration phases (data-model §6.3): one
/// transaction of `Tx` steps, each `Concurrent` step alone, then one
/// transaction of `Post` steps that also records the new schema and, given
/// `journal` (a migration run and its backfill steps), journals the backfill
/// for [`backfill::run`], so the schema is never recorded without it.
async fn run_steps(
    pool: &PgPool,
    ty: &ObjectType,
    hash: &str,
    steps: &[Step],
    journal: Option<(uuid::Uuid, &[backfill::BackfillStep])>,
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    for s in steps.iter().filter(|s| matches!(s, Step::Tx(_))) {
        exec(&mut tx, s.sql()).await?;
    }
    tx.commit().await?;
    for s in steps.iter().filter(|s| matches!(s, Step::Concurrent(_))) {
        sqlx::raw_sql(AssertSqlSafe(s.sql().to_string()))
            .execute(pool)
            .await?;
    }
    let mut tx = pool.begin().await?;
    for s in steps.iter().filter(|s| matches!(s, Step::Post(_))) {
        exec(&mut tx, s.sql()).await?;
    }
    if !ty.is_taxonomy() {
        // Cache invalidation (E15-04) and listing indexes (E15-07), migration 0014.
        exec(&mut tx, &cache_trigger_sql(ty)).await?;
        for sql in listing_index_sql(ty) {
            exec(&mut tx, &sql).await?;
        }
    }
    sqlx::query(
        "INSERT INTO object_types (id, version, hash, schema) VALUES ($1, $2, $3, $4)
         ON CONFLICT (id) DO UPDATE
           SET version = EXCLUDED.version, hash = EXCLUDED.hash,
               schema = EXCLUDED.schema, applied_at = now()",
    )
    .bind(&ty.id)
    .bind(i32::try_from(ty.version)?)
    .bind(hash)
    .bind(serde_json::to_value(ty)?)
    .execute(&mut *tx)
    .await?;
    match journal {
        Some((run, backfill)) => {
            sqlx::query("UPDATE migration_runs SET backfill = $2 WHERE id = $1")
                .bind(run)
                .bind(serde_json::to_value(backfill)?)
                .execute(&mut *tx)
                .await?;
        }
        None => anyhow::ensure!(
            !steps.iter().any(|s| matches!(s, Step::Backfill(_))),
            "a migration with backfill steps needs a migration run to journal them"
        ),
    }
    tx.commit().await?;
    Ok(())
}

/// The trigger that sends an object table's writes to the caches.
fn cache_trigger_sql(ty: &ObjectType) -> String {
    format!(
        "CREATE OR REPLACE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON {} \
         FOR EACH ROW EXECUTE FUNCTION cms_cache_object('{}')",
        ty.table(),
        ty.id.replace('\'', "''")
    )
}

/// Indexes for the ordered lists every type gets (E15-07, found by the
/// query-plan gate): public lists newest first (sticky first when the type
/// has a `sticky` column), and the admin and REST lists by last change.
/// Without them each list page sorts every public row.
pub fn listing_index_sql(ty: &ObjectType) -> Vec<String> {
    use cms_schema::model::{Class, Storage, storage};
    let t = ty.table();
    let mut out = vec![format!(
        "CREATE INDEX IF NOT EXISTS {t}_updated_idx ON {t} (updated_at DESC, id DESC)"
    )];
    if ty.class == Class::Editorial {
        const PUBLIC: &str = "WHERE status IN ('published', 'scheduled')";
        out.push(format!(
            "CREATE INDEX IF NOT EXISTS {t}_public_listing_idx ON {t} (published_at DESC NULLS LAST, id DESC) {PUBLIC}"
        ));
        if let Some(f) = ty.fields.get("sticky")
            && let Storage::Column { column, .. } = storage(ty, "sticky", f)
        {
            out.push(format!(
                "CREATE INDEX IF NOT EXISTS {t}_sticky_listing_idx ON {t} (({column} IS TRUE) DESC, published_at DESC NULLS LAST, id DESC) {PUBLIC}"
            ));
        }
    }
    out
}

async fn exec(tx: &mut Transaction<'_, Postgres>, sql: &str) -> anyhow::Result<()> {
    sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
        .execute(&mut **tx)
        .await
        .with_context(|| format!("executing:\n{sql}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PoolTuning, url_has_user};

    #[test]
    fn pool_tuning_reads_the_environment() {
        assert_eq!(PoolTuning::from_lookup(|_| None), PoolTuning::default());
        let t = PoolTuning::from_lookup(|k| match k {
            "CMS_DB_POOL_MAX" => Some("8".into()),
            "CMS_DB_POOL_MIN" => Some("20".into()),
            "CMS_DB_IDLE_TIMEOUT_S" => Some("0".into()),
            "CMS_DB_STATEMENT_CACHE" => Some("64".into()),
            _ => None,
        });
        assert_eq!(t.max_connections, 8);
        assert_eq!(t.min_connections, 8, "never more than the max");
        assert_eq!(t.idle_timeout, None);
        assert_eq!(t.statement_cache, 64);
        let bad = PoolTuning::from_lookup(|k| (k == "CMS_DB_POOL_MAX").then(|| "0".into()));
        assert_eq!(bad.max_connections, 16);
    }

    #[test]
    fn detects_user_in_url() {
        assert!(!url_has_user("postgres:///wordrust?host=/tmp"));
        assert!(url_has_user("postgres://me:pw@localhost/db"));
        assert!(!url_has_user("postgres://localhost/db?options=a@b"));
    }
}
