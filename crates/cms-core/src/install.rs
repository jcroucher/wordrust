//! The install-ID interlock (ADR-013, `docs/ops/persistence.md` §4.1).
//!
//! An install has one ID, recorded in every store that holds its state:
//!
//! - the database: the `install` settings row, which also lists the stores that
//!   were marked
//! - uploads: `<data>/uploads/.install_id`
//! - the site repo: `<data>/site/.git/cms-install-id` (inside `.git`, so it is
//!   never committed or pushed)
//!
//! On every start `cms` compares them and **refuses to run** when they disagree or
//! when a store that belongs to the install has come back empty. That is the
//! classic rebuild accident: a fresh, empty database (or uploads directory) next
//! to existing data, which would otherwise be initialised as a new site on top of
//! it. Postgres's own data directory isn't marked (Postgres won't `initdb` into a
//! non-empty directory); the database row stands for it.
//!
//! The decision is a pure function ([`decide`]) so every combination is tested.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::data_root::DataRoot;

const SETTINGS_KEY: &str = "install";
const UPLOADS_MARKER: &str = ".install_id";
const SITE_MARKER: &str = ".git/cms-install-id";
const RUNBOOK: &str = "See docs/ops/persistence.md §7.4 (restore) before changing anything.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Store {
    Database,
    Uploads,
    Site,
}

impl fmt::Display for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Store::Database => "the database",
            Store::Uploads => "the uploads directory",
            Store::Site => "the site repository",
        })
    }
}

/// What a store looks like on disk or in the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Doesn't exist (only the site repo can be absent: it's created by `cms init`).
    Absent,
    /// Exists, holds nothing, carries no marker.
    Empty,
    /// Holds data but carries no marker.
    Populated,
    Marked(Uuid),
}

#[derive(Debug, Clone)]
pub struct Observed {
    pub database: Seen,
    pub uploads: Seen,
    pub site: Seen,
    /// The stores the database says were marked for this install.
    pub recorded: Vec<Store>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing anywhere: a new install.
    Fresh,
    /// Data from before the interlock existed (no markers anywhere, populated
    /// database): adopt it under a new ID.
    Adopt,
    /// A consistent install. `mark` lists stores to mark now (an empty uploads
    /// directory or a new site repo joining the install).
    Installed { id: Uuid, mark: Vec<Store> },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InterlockError {
    #[error(
        "refusing to start: the stores belong to different installs ({0}). \
         Something was restored or mounted from another site. {RUNBOOK}"
    )]
    Mismatch(String),
    #[error(
        "refusing to start: {store} is empty, but {other} already holds data{}. \
         It was probably recreated (a new volume, or `down -v`) and needs restoring \
         from backup; starting would initialise a new site on top of existing data. {RUNBOOK}",
        install_suffix(.id)
    )]
    EmptyStore {
        store: Store,
        other: Store,
        id: Option<Uuid>,
    },
    #[error(
        "refusing to start: {store} was part of install {id} but its marker is gone. \
         It was probably replaced by an empty directory. {RUNBOOK}"
    )]
    MarkerMissing { store: Store, id: Uuid },
    #[error("refusing to start: {store} holds data that doesn't belong to install {id}. {RUNBOOK}")]
    Foreign { store: Store, id: Uuid },
}

fn install_suffix(id: &Option<Uuid>) -> String {
    id.map(|id| format!(" (install {id})")).unwrap_or_default()
}

/// Decides whether the stores form one consistent install.
pub fn decide(o: &Observed) -> Result<Decision, InterlockError> {
    let stores = [
        (Store::Database, o.database),
        (Store::Uploads, o.uploads),
        (Store::Site, o.site),
    ];
    let marked: Vec<(Store, Uuid)> = stores
        .iter()
        .filter_map(|&(s, seen)| match seen {
            Seen::Marked(id) => Some((s, id)),
            _ => None,
        })
        .collect();

    if let Some(&(_, first)) = marked.first() {
        if marked.iter().any(|&(_, id)| id != first) {
            let list: Vec<String> = marked.iter().map(|(s, id)| format!("{s}: {id}")).collect();
            return Err(InterlockError::Mismatch(list.join(", ")));
        }
        let id = first;
        // The database is authoritative: it must carry the ID.
        match o.database {
            Seen::Marked(_) => {}
            Seen::Empty | Seen::Absent => {
                let other = marked[0].0;
                return Err(InterlockError::EmptyStore {
                    store: Store::Database,
                    other,
                    id: Some(id),
                });
            }
            Seen::Populated => {
                return Err(InterlockError::Foreign {
                    store: Store::Database,
                    id,
                });
            }
        }
        let mut mark = Vec::new();
        for (store, seen) in [(Store::Uploads, o.uploads), (Store::Site, o.site)] {
            let recorded = o.recorded.contains(&store);
            match seen {
                Seen::Marked(_) if !recorded => mark.push(store),
                Seen::Marked(_) => {}
                Seen::Populated if recorded => {
                    return Err(InterlockError::MarkerMissing { store, id });
                }
                Seen::Populated => return Err(InterlockError::Foreign { store, id }),
                Seen::Empty | Seen::Absent if recorded => {
                    return Err(InterlockError::EmptyStore {
                        store,
                        other: Store::Database,
                        id: Some(id),
                    });
                }
                // An empty uploads directory joins the install. An empty site
                // directory doesn't: the marker lives in `.git/`, and `cms init`
                // creates the repo there (it must find the directory empty).
                Seen::Empty if store == Store::Uploads => mark.push(store),
                Seen::Empty | Seen::Absent => {}
            }
        }
        return Ok(Decision::Installed { id, mark });
    }

    let blank = |s: Seen| matches!(s, Seen::Absent | Seen::Empty);
    if blank(o.database) && blank(o.uploads) && blank(o.site) {
        return Ok(Decision::Fresh);
    }
    if o.database == Seen::Populated {
        return Ok(Decision::Adopt);
    }
    // An empty database next to populated uploads or a populated repo.
    let other = if o.uploads == Seen::Populated {
        Store::Uploads
    } else {
        Store::Site
    };
    Err(InterlockError::EmptyStore {
        store: Store::Database,
        other,
        id: None,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct Recorded {
    id: Uuid,
    #[serde(default)]
    stores: Vec<Store>,
}

/// Runs the interlock against the real stores and applies its decision (writing
/// markers for a fresh or adopted install). Returns the install ID.
///
/// Call after migrations (the `settings` table must exist) and after
/// [`DataRoot::ensure_layout`].
pub async fn check(pool: &PgPool, root: &DataRoot) -> anyhow::Result<Uuid> {
    let recorded = read_recorded(pool).await?;
    let observed = Observed {
        database: observe_database(pool, recorded.as_ref()).await?,
        uploads: observe_uploads(&root.uploads())?,
        site: observe_site(&root.site())?,
        recorded: recorded
            .as_ref()
            .map(|r| r.stores.clone())
            .unwrap_or_default(),
    };
    let decision = decide(&observed)?;
    match decision {
        Decision::Installed { id, mark } => {
            for store in mark {
                mark_store(pool, root, id, store).await?;
            }
            Ok(id)
        }
        Decision::Fresh | Decision::Adopt => {
            if decision == Decision::Adopt {
                tracing::warn!("adopting existing data that predates the install-ID interlock");
            }
            let id = claim_database(pool).await?;
            mark_store(pool, root, id, Store::Uploads).await?;
            if observed.site == Seen::Populated {
                mark_store(pool, root, id, Store::Site).await?;
            }
            tracing::info!(%id, "install ID recorded");
            Ok(id)
        }
    }
}

/// Marks the site repo as part of install `id` (`cms init`, after creating it).
pub async fn mark_site(pool: &PgPool, root: &DataRoot, id: Uuid) -> anyhow::Result<()> {
    mark_store(pool, root, id, Store::Site).await
}

/// Records `id` as the install that a restore (`cms import`, `cms backup
/// restore`) just wrote into the database, uploads and (when `site`) the site
/// repo. This is the sanctioned bypass of the interlock (§4.1): the restore
/// checked that the data root was empty first, and writes every marker
/// consistently.
pub async fn record_restored(
    pool: &PgPool,
    root: &DataRoot,
    id: Uuid,
    site: bool,
) -> anyhow::Result<()> {
    let mut stores = vec![Store::Database, Store::Uploads];
    write_marker(&root.uploads().join(UPLOADS_MARKER), id)?;
    if site {
        write_marker(&root.site().join(SITE_MARKER), id)?;
        stores.push(Store::Site);
    }
    let value = serde_json::to_value(Recorded { id, stores })?;
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(SETTINGS_KEY)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

fn write_marker(path: &Path, id: Uuid) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, format!("{id}\n"))
}

/// The install ID in the site repo's marker, if any.
pub fn site_marker(root: &DataRoot) -> Option<Uuid> {
    read_marker(&root.site().join(SITE_MARKER))
}

async fn read_recorded(pool: &PgPool) -> anyhow::Result<Option<Recorded>> {
    let Some(value) = crate::settings::get(pool, SETTINGS_KEY).await? else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_value(value).map_err(|e| {
        anyhow::anyhow!("the install settings row is corrupt ({e}). {RUNBOOK}")
    })?))
}

async fn observe_database(pool: &PgPool, recorded: Option<&Recorded>) -> anyhow::Result<Seen> {
    if let Some(r) = recorded {
        return Ok(Seen::Marked(r.id));
    }
    let populated: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users) OR EXISTS (SELECT 1 FROM media)
             OR EXISTS (SELECT 1 FROM routes)",
    )
    .fetch_one(pool)
    .await?;
    Ok(if populated {
        Seen::Populated
    } else {
        Seen::Empty
    })
}

fn observe_uploads(uploads: &Path) -> anyhow::Result<Seen> {
    if let Some(id) = read_marker(&uploads.join(UPLOADS_MARKER)) {
        return Ok(Seen::Marked(id));
    }
    if !uploads.exists() {
        return Ok(Seen::Absent);
    }
    Ok(if has_file(&uploads.join("originals"), 3)? {
        Seen::Populated
    } else {
        Seen::Empty
    })
}

fn observe_site(site: &Path) -> anyhow::Result<Seen> {
    if let Some(id) = read_marker(&site.join(SITE_MARKER)) {
        return Ok(Seen::Marked(id));
    }
    if !site.exists() {
        return Ok(Seen::Absent);
    }
    Ok(if crate::site_repo::is_blank(site)? {
        Seen::Empty
    } else {
        Seen::Populated
    })
}

/// Whether `dir` holds any regular file within `depth` levels.
fn has_file(dir: &Path, depth: u32) -> std::io::Result<bool> {
    if !dir.is_dir() {
        return Ok(false);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_file() || (ty.is_dir() && depth > 0 && has_file(&entry.path(), depth - 1)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_marker(path: &Path) -> Option<Uuid> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

/// Records a new ID in the database, or returns the one a concurrent `cms`
/// process recorded first.
async fn claim_database(pool: &PgPool) -> anyhow::Result<Uuid> {
    let fresh = Recorded {
        id: Uuid::now_v7(),
        stores: vec![Store::Database],
    };
    sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING")
        .bind(SETTINGS_KEY)
        .bind(serde_json::to_value(&fresh)?)
        .execute(pool)
        .await?;
    Ok(read_recorded(pool).await?.map(|r| r.id).unwrap_or(fresh.id))
}

async fn mark_store(pool: &PgPool, root: &DataRoot, id: Uuid, store: Store) -> anyhow::Result<()> {
    let path: PathBuf = match store {
        Store::Database => return Ok(()),
        Store::Uploads => root.uploads().join(UPLOADS_MARKER),
        Store::Site => root.site().join(SITE_MARKER),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, format!("{id}\n"))?;
    // Append the store to the recorded list (jsonb, so concurrent appends are
    // idempotent: the list is a set).
    sqlx::query(
        "UPDATE settings SET value = jsonb_set(value, '{stores}',
             (SELECT coalesce(jsonb_agg(DISTINCT s), '[]'::jsonb)
                FROM jsonb_array_elements(coalesce(value->'stores', '[]'::jsonb) || $2) s)),
             updated_at = now()
         WHERE key = $1",
    )
    .bind(SETTINGS_KEY)
    .bind(json!([store]))
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Seen::*;
    use Store::*;

    fn obs(database: Seen, uploads: Seen, site: Seen, recorded: &[Store]) -> Observed {
        Observed {
            database,
            uploads,
            site,
            recorded: recorded.to_vec(),
        }
    }

    #[test]
    fn a_clean_root_initialises() {
        assert_eq!(decide(&obs(Empty, Empty, Absent, &[])), Ok(Decision::Fresh));
        assert_eq!(decide(&obs(Empty, Absent, Empty, &[])), Ok(Decision::Fresh));
    }

    #[test]
    fn an_empty_database_next_to_populated_data_refuses() {
        for (uploads, site) in [
            (Populated, Absent),
            (Empty, Populated),
            (Populated, Populated),
        ] {
            let err = decide(&obs(Empty, uploads, site, &[])).unwrap_err();
            assert!(
                matches!(
                    err,
                    InterlockError::EmptyStore {
                        store: Database,
                        ..
                    }
                ),
                "{err}"
            );
        }
    }

    #[test]
    fn an_empty_database_next_to_marked_data_refuses() {
        let id = Uuid::now_v7();
        let err = decide(&obs(Empty, Marked(id), Marked(id), &[])).unwrap_err();
        assert!(
            matches!(err, InterlockError::EmptyStore { store: Database, id: Some(e), .. } if e == id)
        );
        assert!(err.to_string().contains("refusing to start"));
    }

    #[test]
    fn mismatched_ids_refuse() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let err = decide(&obs(Marked(a), Marked(b), Absent, &[Database, Uploads])).unwrap_err();
        assert!(matches!(err, InterlockError::Mismatch(_)), "{err}");
        let err = decide(&obs(
            Marked(a),
            Marked(a),
            Marked(b),
            &[Database, Uploads, Site],
        ));
        assert!(matches!(err, Err(InterlockError::Mismatch(_))));
    }

    #[test]
    fn a_recreated_uploads_dir_refuses() {
        let id = Uuid::now_v7();
        let err = decide(&obs(Marked(id), Empty, Absent, &[Database, Uploads])).unwrap_err();
        assert!(
            matches!(err, InterlockError::EmptyStore { store: Uploads, .. }),
            "{err}"
        );
        let err = decide(&obs(Marked(id), Populated, Absent, &[Database, Uploads])).unwrap_err();
        assert!(matches!(
            err,
            InterlockError::MarkerMissing { store: Uploads, .. }
        ));
    }

    #[test]
    fn a_lost_site_repo_refuses() {
        let id = Uuid::now_v7();
        let rec = [Database, Uploads, Site];
        for site in [Absent, Empty] {
            let err = decide(&obs(Marked(id), Marked(id), site, &rec)).unwrap_err();
            assert!(
                matches!(err, InterlockError::EmptyStore { store: Site, .. }),
                "{err}"
            );
        }
    }

    #[test]
    fn foreign_data_refuses() {
        let id = Uuid::now_v7();
        let err = decide(&obs(
            Marked(id),
            Marked(id),
            Populated,
            &[Database, Uploads],
        ))
        .unwrap_err();
        assert!(matches!(err, InterlockError::Foreign { store: Site, .. }));
        let err = decide(&obs(Populated, Marked(id), Absent, &[])).unwrap_err();
        assert!(matches!(
            err,
            InterlockError::Foreign {
                store: Database,
                ..
            }
        ));
    }

    #[test]
    fn a_consistent_install_runs() {
        let id = Uuid::now_v7();
        let rec = [Database, Uploads, Site];
        assert_eq!(
            decide(&obs(Marked(id), Marked(id), Marked(id), &rec)),
            Ok(Decision::Installed { id, mark: vec![] })
        );
        // No site repo yet (`cms init` not run): fine.
        assert_eq!(
            decide(&obs(Marked(id), Marked(id), Absent, &[Database, Uploads])),
            Ok(Decision::Installed { id, mark: vec![] })
        );
        // An empty site directory (made by compose before `cms init`) is left alone.
        assert_eq!(
            decide(&obs(Marked(id), Marked(id), Empty, &[Database, Uploads])),
            Ok(Decision::Installed { id, mark: vec![] })
        );
        // A new site repo marked by `cms init` joins the install.
        assert_eq!(
            decide(&obs(
                Marked(id),
                Marked(id),
                Marked(id),
                &[Database, Uploads]
            )),
            Ok(Decision::Installed {
                id,
                mark: vec![Site]
            })
        );
    }

    #[test]
    fn data_from_before_the_interlock_is_adopted() {
        assert_eq!(
            decide(&obs(Populated, Populated, Absent, &[])),
            Ok(Decision::Adopt)
        );
        assert_eq!(
            decide(&obs(Populated, Empty, Absent, &[])),
            Ok(Decision::Adopt)
        );
    }

    /// Every combination either decides or refuses; none panics, and an empty
    /// database is never initialised next to data that exists.
    #[test]
    fn full_matrix() {
        let id = Uuid::now_v7();
        let seen = [Absent, Empty, Populated, Marked(id), Marked(Uuid::now_v7())];
        let recs: [&[Store]; 3] = [&[], &[Database, Uploads], &[Database, Uploads, Site]];
        for db in seen {
            for up in seen {
                for site in seen {
                    for rec in recs {
                        let r = decide(&obs(db, up, site, rec));
                        let has_data = |s: Seen| matches!(s, Populated | Marked(_));
                        if matches!(db, Absent | Empty) && (has_data(up) || has_data(site)) {
                            assert!(r.is_err(), "{db:?} {up:?} {site:?} {rec:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_site_dir_before_init_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        assert_eq!(observe_site(&site).unwrap(), Absent);
        std::fs::create_dir_all(site.join(".worktrees")).unwrap();
        std::fs::create_dir_all(site.join(".git/wordrust")).unwrap();
        std::fs::write(site.join(".git/wordrust/handoff.key"), "k").unwrap();
        assert_eq!(observe_site(&site).unwrap(), Empty);
        std::fs::write(site.join("site.toml"), "x").unwrap();
        assert_eq!(observe_site(&site).unwrap(), Populated);
    }
}
