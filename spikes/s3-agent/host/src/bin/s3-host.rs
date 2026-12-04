//! `s3-host rsvp-check --wasm events.wasm --module-toml module.toml`
//! The hidden concurrency acceptance test for the Event RSVP task: 50 distinct
//! users RSVP concurrently to an event with capacity 10. Prints a JSON report;
//! exits non-zero unless exactly 10 succeed, the other 40 fail with
//! `event_full`, and exactly 10 confirmation jobs were enqueued.

use std::time::Instant;

use clap::{Parser, Subcommand, ValueEnum};
use s3_host::*;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Iso {
    ReadCommitted,
    Serializable,
}

#[derive(Subcommand)]
enum Cmd {
    RsvpCheck {
        #[arg(long)]
        wasm: String,
        #[arg(long)]
        module_toml: String,
        #[arg(long, default_value_t = 50)]
        users: usize,
        #[arg(long, default_value_t = 10)]
        capacity: i64,
        #[arg(long, value_enum, default_value_t = Iso::Serializable)]
        isolation: Iso,
        #[arg(long, default_value_t = 50)]
        max_attempts: u32,
    },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let Cmd::RsvpCheck {
        wasm,
        module_toml,
        users,
        capacity,
        isolation,
        max_attempts,
    } = Cli::parse().cmd;
    let report = run(
        &wasm,
        &module_toml,
        users,
        capacity,
        isolation,
        max_attempts,
    )
    .await;
    match report {
        Ok((json, pass)) => {
            println!("{json}");
            if pass {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            }
        }
        Err(e) => {
            println!(
                "{}",
                serde_json::json!({ "pass": false, "error": format!("{e:#}") })
            );
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(
    wasm: &str,
    module_toml: &str,
    users: usize,
    capacity: i64,
    iso: Iso,
    max_attempts: u32,
) -> wasmtime::Result<(serde_json::Value, bool)> {
    let pool = connect(None).await?;
    migrate(&pool).await?;
    let engine = engine(256)?;
    let _ticker = EpochTicker::start(&engine);
    let caps = Capabilities::from_module_toml(&std::fs::read_to_string(module_toml)?);
    let module = LoadedModule::load(&engine, &std::fs::read(wasm)?, &caps)?;

    let (event_id,): (String,) = sqlx::query_as(
        "insert into objects (type_id, data) values ('events.event', $1) returning id::text",
    )
    .bind(serde_json::json!({
        "title": "Hidden-test meetup", "slug": "hidden-test-meetup", "status": "published",
        "locale": "en", "starts_at": 1_760_000_000_000i64, "capacity": capacity, "tags": []
    }))
    .fetch_one(&pool)
    .await?;
    let jobs_before: (i64,) = sqlx::query_as("select count(*) from jobs")
        .fetch_one(&pool)
        .await?;

    let isolation = match iso {
        Iso::ReadCommitted => Isolation::ReadCommitted,
        Iso::Serializable => Isolation::Serializable,
    };
    let input = cms_sdk::types::encode(&serde_json::json!({ "event_id": event_id }));
    let started = Instant::now();
    let mut handles = Vec::new();
    for u in 0..users {
        let (engine, module, pool, input) =
            (engine.clone(), module.clone(), pool.clone(), input.clone());
        handles.push(tokio::spawn(async move {
            let user = format!("hidden-user-{u}");
            invoke(
                &engine,
                &module,
                &pool,
                Kind::Command("events.rsvp@1"),
                &input,
                Some(&user),
                isolation,
                max_attempts,
            )
            .await
        }));
    }
    let (mut ok, mut full, mut other, mut attempts, mut traps) = (0, 0, Vec::new(), 0u32, 0);
    for h in handles {
        match h.await? {
            Ok(Invoked {
                outcome,
                attempts: a,
            }) => {
                attempts += a;
                match outcome {
                    Outcome::Ok(_) => ok += 1,
                    Outcome::GuestError(e) if e.code == "event_full" => full += 1,
                    Outcome::GuestError(e) => other.push(format!("{}: {}", e.code, e.message)),
                    Outcome::Trap(t) => {
                        traps += 1;
                        other.push(format!("trap: {t:#}"));
                    }
                }
            }
            Err(e) => other.push(format!("host error: {e:#}")),
        }
    }
    let elapsed_ms = started.elapsed().as_millis();
    let (stored,): (i64,) = sqlx::query_as(
        "select count(*) from objects where type_id = 'events.rsvp' and data->>'event' = $1",
    )
    .bind(&event_id)
    .fetch_one(&pool)
    .await?;
    let jobs_after: (i64,) =
        sqlx::query_as("select count(*) from jobs where name = 'events.send-confirmation'")
            .fetch_one(&pool)
            .await?;
    let (all_jobs,): (i64,) = sqlx::query_as("select count(*) from jobs")
        .fetch_one(&pool)
        .await?;
    let new_jobs = all_jobs - jobs_before.0;
    let expected = capacity.min(users as i64);
    let pass = ok as i64 == expected
        && stored == expected
        && full as i64 == users as i64 - expected
        && new_jobs == expected;
    other.truncate(5);
    Ok((
        serde_json::json!({
            "pass": pass, "isolation": format!("{:?}", isolation), "users": users, "capacity": capacity,
            "succeeded": ok, "event_full": full, "rsvps_stored": stored, "jobs_enqueued": new_jobs,
            "confirmation_jobs_total": jobs_after.0, "traps": traps, "other_errors": other,
            "attempts_total": attempts, "elapsed_ms": elapsed_ms,
        }),
        pass,
    ))
}
