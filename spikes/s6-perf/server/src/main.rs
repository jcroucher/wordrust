//! `s6-server seed` | `s6-server serve`. Env: S6_DATABASE_URL, S6_ADDR (127.0.0.1:8686),
//! S6_WORKERS (tokio worker threads, default 2 to approximate the 2 vCPU reference box),
//! S6_DB_POOL (default 16), S6_FIXTURE_WASM, S6_MODULE_POOL.
use std::sync::Arc;

use s6_server::{AppState, Config, database_url, router, seed};

fn env_num(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    let workers = env_num("S6_WORKERS", 2);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        let url = database_url();
        seed::ensure_database(&url).await.expect("create database");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(env_num("S6_DB_POOL", 16) as u32)
            .connect(&url)
            .await
            .expect("connect");
        match cmd.as_str() {
            "seed" => {
                let started = std::time::Instant::now();
                let did = seed::seed(&pool).await.expect("seed");
                println!(
                    "seed: {} in {:?}",
                    if did { "created" } else { "already present" },
                    started.elapsed()
                );
            }
            "serve" => {
                seed::seed(&pool).await.expect("seed");
                let app = Arc::new(AppState::new(pool, Config::from_env()).await);
                let addr = std::env::var("S6_ADDR").unwrap_or_else(|_| "127.0.0.1:8686".into());
                let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
                println!(
                    "s6-server listening on http://{addr} with {workers} worker threads (pid {})",
                    std::process::id()
                );
                axum::serve(listener, router(app)).await.unwrap();
            }
            other => eprintln!("unknown command {other}; use seed|serve"),
        }
    });
}
