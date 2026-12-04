//! Operator commands: `cms export`, `cms backup …`, `cms reset`,
//! `cms upgrade --postgres` (docs/ops/backups.md, docs/ops/persistence.md §7).
//! `cms import` and `cms backup restore` are `super::restore`.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::{Context, bail};
use cms_core::Config;
use cms_core::ops::{backup as backups, bundle, pg_upgrade, purges, reset as resets};

use super::{BackupCommand, open};

pub async fn export(config: Config, out: Option<PathBuf>) -> anyhow::Result<()> {
    let state = open(&config).await?;
    let (path, m) = bundle::export(&state.config, &state.pool, out.as_deref()).await?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!(
        "exported {}\n  {} tables, {} rows; {} uploads and release files; site repo {}\n  left out: {} rows, and data/secrets/ (host keys)",
        path.display(),
        m.tables.len(),
        m.tables.values().map(|t| t.rows).sum::<i64>(),
        m.blobs.len(),
        m.site
            .as_ref()
            .map(|s| format!("{} refs", s.refs.len()))
            .unwrap_or_else(|| "none".into()),
        m.excluded_table_data.join(", "),
    );
    println!("  {:.1} MB", size as f64 / 1_048_576.0);
    for w in &m.warnings {
        println!("warning: {w}");
    }
    Ok(())
}

pub async fn backup(config: Config, command: BackupCommand) -> anyhow::Result<()> {
    match command {
        BackupCommand::Create { kind, reason } => {
            let state = open(&config).await?;
            let created =
                backups::create(&state.config, &state.pool, &kind, reason.as_deref()).await?;
            if kind == "nightly" {
                backups::prune(&state.config, &state.pool).await?;
            }
            println!("{}", created.dir.display());
            for w in &created.manifest.warnings {
                eprintln!("warning: {w}");
            }
            Ok(())
        }
        BackupCommand::List => {
            let root = config.data_root();
            let all = backups::list(&root)?;
            if all.is_empty() {
                println!("no backups in {}", root.backups().display());
            }
            for (_, m) in all {
                println!(
                    "{:<34} {:<9} {}  {:>8} rows  {:>6} blobs  {}",
                    m.id,
                    m.kind,
                    m.created_at.format("%Y-%m-%d %H:%M"),
                    m.tables.values().map(|t| t.rows).sum::<i64>(),
                    m.blobs.len(),
                    m.reason.unwrap_or_default()
                );
            }
            Ok(())
        }
        BackupCommand::Verify {
            backup,
            scratch_url,
        } => {
            let root = config.data_root();
            let given = std::path::Path::new(&backup);
            // An export bundle: unpack it (checking every entry) and verify that.
            let (dir, staging) = if given.is_file() {
                let staging = root
                    .root()
                    .join("imports")
                    .join(format!("verify-{}", uuid::Uuid::now_v7().simple()));
                let dir = staging.join("snapshot");
                std::fs::create_dir_all(&staging)?;
                if let Err(e) = bundle::extract(given, &dir) {
                    let _ = std::fs::remove_dir_all(&staging);
                    bail!("FAIL  bundle: {e:#}");
                }
                (dir, Some(staging))
            } else {
                (backups::resolve(&root, &backup)?, None)
            };
            let checks = backups::verify(&config, &dir, scratch_url.as_deref()).await;
            if let Some(s) = staging {
                let _ = std::fs::remove_dir_all(s);
            }
            let checks = checks?;
            let mut failed = 0;
            for c in &checks {
                println!(
                    "{}  {:<18} {}",
                    if c.ok { "ok  " } else { "FAIL" },
                    c.name,
                    c.detail
                );
                failed += usize::from(!c.ok);
            }
            if failed > 0 {
                bail!("{} failed {failed} check(s)", dir.display());
            }
            println!("{} verified", dir.display());
            Ok(())
        }
        BackupCommand::Prune => {
            let state = open(&config).await?;
            let removed = backups::prune(&state.config, &state.pool).await?;
            println!("removed {} backup(s)", removed.len());
            for id in removed {
                println!("  {id}");
            }
            Ok(())
        }
        BackupCommand::Purges => {
            let root = config.data_root();
            let all = purges::statuses(&root, chrono::Utc::now())?;
            if all.is_empty() {
                println!("no module purges");
            }
            for (e, status) in all {
                let state = match status {
                    purges::Status::Waiting => format!(
                        "waiting: backups hold the data until {} (cancel with `cms backup purge-cancel {}`)",
                        e.due().format("%Y-%m-%d %H:%M UTC"),
                        e.id
                    ),
                    purges::Status::Due => "backups rewritten".to_string(),
                    purges::Status::Cancelled(at) => {
                        format!("cancelled {}", at.format("%Y-%m-%d %H:%M UTC"))
                    }
                };
                println!(
                    "{}  {:<16} purged {}  {state}",
                    e.id,
                    e.module,
                    e.at.format("%Y-%m-%d %H:%M UTC")
                );
            }
            Ok(())
        }
        BackupCommand::PurgeCancel { id } => {
            let state = open(&config).await?;
            let root = config.data_root();
            let (entry, rewritten) = purges::cancel(&root, id)?;
            cms_core::audit::record(
                &state.pool,
                None,
                "module.purge_cancelled",
                Some(&entry.module),
                serde_json::json!({ "purge": entry.id, "rewritten": rewritten }),
            )
            .await?;
            println!(
                "cancelled the purge of {} ({}). Backups not yet rewritten keep its data, and a restore \
                 won't erase it again.",
                entry.module, entry.id
            );
            if !rewritten.is_empty() {
                println!(
                    "already rewritten without it: {} (these no longer hold the data)",
                    rewritten.join(", ")
                );
            }
            println!(
                "The live data is still gone. To get it back: `cms reset`, then `cms backup restore` a \
                 backup taken before {} (`cms backup list`).",
                entry.at.format("%Y-%m-%d %H:%M UTC")
            );
            Ok(())
        }
        BackupCommand::Scrub { scratch_url } => {
            let state = open(&config).await?;
            let done = purges::scrub(&state.config, &state.pool, scratch_url.as_deref()).await?;
            if done.is_empty() {
                println!("nothing to scrub");
            }
            for s in done {
                println!(
                    "{:<40} {} items, {} related rows removed ({}){}",
                    s.snapshot,
                    s.items,
                    s.related,
                    s.modules.join(", "),
                    if s.offsite {
                        "; off-host copy replaced"
                    } else {
                        ""
                    }
                );
            }
            Ok(())
        }
        BackupCommand::Restore { backup } => {
            let dir = backups::resolve(&config.data_root(), &backup)?;
            // The stores must be empty (after `cms reset`, or a new data root
            // with the backup copied in); data/backups/ itself doesn't count.
            super::restore(&config, &dir, true).await
        }
    }
}

pub async fn reset(config: Config, confirm: Option<String>) -> anyhow::Result<()> {
    let state = open(&config).await?;
    let name = resets::site_name(&state.pool).await?;
    let typed = match confirm {
        Some(c) => c,
        None => {
            eprintln!(
                "This resets the site: the database, uploads, site repo and releases are \
                 deleted after a final backup into {}.\nOnly deleting the data root destroys \
                 data for good; the backup lets you undo this with `cms backup restore`.\n\n\
                 Type the site's name ({name}) to continue:",
                config.data_root().backups().display()
            );
            std::io::stderr().flush().ok();
            let mut line = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut line)
                .context("reading the confirmation")?;
            line
        }
    };
    let report = resets::reset(&state.config, &state.pool, &typed).await?;
    println!(
        "reset done. Final backup: {}\nThe next start is a fresh install. To undo it, run \
         `cms backup restore <that directory>` before anything else.",
        report.backup.display()
    );
    Ok(())
}

pub async fn upgrade(config: Config, postgres: bool, target: Option<String>) -> anyhow::Result<()> {
    if !postgres {
        bail!(
            "core upgrades run on the host, where compose is: `deploy/wordrust upgrade` takes the \
             pre-flight backup (`cms backup create --kind preflight`) and aborts if it fails. \
             For a Postgres major upgrade: `cms upgrade --postgres --target <url>`."
        );
    }
    let target = target.context("pass --target with the new, empty database's URL")?;
    let state = open(&config).await?;
    let r = pg_upgrade::upgrade(&state.config, &state.pool, &target).await?;
    println!(
        "copied PostgreSQL {} -> {} and verified {} tables ({} rows): counts and checksums match.\n  pre-flight backup: {}\nNext: point CMS_DATABASE_URL (or compose's postgres service) at the new server, \
         then start cms. The old data directory is untouched; keep it until the site checks out.",
        r.source_major,
        r.target_major,
        r.tables,
        r.rows,
        r.backup.display()
    );
    Ok(())
}
