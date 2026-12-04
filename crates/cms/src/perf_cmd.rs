//! `cms perf`: the perf harness's server-side commands (E15-01, E15-07).
//! The load scenarios themselves run from `scripts/perf/run.sh`.

use std::path::PathBuf;

use clap::Subcommand;
use cms_core::AppState;
use cms_core::objects::plan_gate::{self, GateConfig};
use cms_core::perf::{self, SeedConfig};

#[derive(Subcommand)]
pub enum PerfCommand {
    /// Seed an empty site with the deterministic perf data set
    /// (docs/performance.md §8) and write the files the scenarios read.
    Seed {
        #[arg(long, default_value_t = 10_000)]
        articles: i64,
        #[arg(long, default_value_t = 1_000)]
        pages: i64,
        #[arg(long, default_value_t = 1_000)]
        users: i64,
        /// Writes one article URL per line (`<base><path>`), for `oha --urls-from-file`.
        #[arg(long)]
        urls_out: Option<PathBuf>,
        /// Writes one session cookie per line (`cms_session=…`) for the
        /// logged-in scenario.
        #[arg(long)]
        sessions_out: Option<PathBuf>,
        /// Also opens a store with 20 products and writes one cart cookie
        /// per line (`cms_cart=…`) for the checkout scenario (M9 DoD 9.5).
        #[arg(long)]
        carts_out: Option<PathBuf>,
        /// Writes the cart-update scenario's form body (sets the first
        /// line's quantity).
        #[arg(long)]
        cart_update_out: Option<PathBuf>,
    },
    /// The query-plan gate (E15-07): EXPLAIN every generated query shape
    /// against the data (seed it first) and exit 1 on a large seq scan or sort.
    PlanGate {
        /// Seq scans over tables above this many rows fail.
        #[arg(long, default_value_t = 1000.0)]
        seq_scan_rows: f64,
        /// Sorts over more than this many rows fail.
        #[arg(long, default_value_t = 1000.0)]
        sort_rows: f64,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
}

pub async fn run(state: AppState, command: PerfCommand) -> anyhow::Result<()> {
    match command {
        PerfCommand::Seed {
            articles,
            pages,
            users,
            urls_out,
            sessions_out,
            carts_out,
            cart_update_out,
        } => {
            let config = SeedConfig {
                articles,
                pages,
                users,
                ..SeedConfig::default()
            };
            let report = if perf::is_seeded(&state).await? {
                println!("already seeded; writing the scenario files only");
                perf::SeedReport {
                    article_paths: perf::article_paths(&state).await?,
                    config,
                    seconds: 0.0,
                }
            } else {
                let report = perf::seed(&state, &config).await?;
                println!(
                    "seeded {} published articles, {pages} pages, {users} users in {:.1} s",
                    report.article_paths.len(),
                    report.seconds
                );
                report
            };
            if let Some(path) = urls_out {
                let base = state.config.base().to_string();
                let lines: String = report
                    .article_paths
                    .iter()
                    .map(|p| format!("{base}{p}\n"))
                    .collect();
                std::fs::write(&path, lines)?;
                println!("wrote {}", path.display());
            }
            if let Some(path) = sessions_out {
                let lines: String = (1..=users)
                    .map(|n| format!("cms_session={}\n", perf::session_token(n)))
                    .collect();
                std::fs::write(&path, lines)?;
                println!("wrote {}", path.display());
            }
            if let Some(path) = carts_out {
                const CARTS: i64 = 100;
                let variant = perf::seed_store(&state, CARTS).await?;
                let lines: String = (1..=CARTS)
                    .map(|n| format!("cms_cart={}\n", perf::cart_token(n)))
                    .collect();
                std::fs::write(&path, lines)?;
                println!("wrote {} (a store with 20 products)", path.display());
                if let Some(body) = cart_update_out {
                    std::fs::write(&body, format!("qty.{variant}=2"))?;
                    println!("wrote {}", body.display());
                }
            }
            Ok(())
        }
        PerfCommand::PlanGate {
            seq_scan_rows,
            sort_rows,
            json,
        } => {
            let config = GateConfig {
                seq_scan_rows,
                sort_rows,
                ..GateConfig::default()
            };
            let report = plan_gate::run(&state, &config).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                for v in &report.violations {
                    println!("{v}\n");
                }
                println!(
                    "{} shapes checked, {} violations",
                    report.checked.len(),
                    report.violations.len()
                );
            }
            anyhow::ensure!(report.violations.is_empty(), "the query-plan gate failed");
            Ok(())
        }
    }
}
