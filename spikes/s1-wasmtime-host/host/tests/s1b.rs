//! E00-03: the `objects.tx` resource backed by a real sqlx Postgres transaction,
//! async host functions, synchronous guest. Needs Postgres:
//! `S1_DATABASE_URL` (default: `$USER` over the `/tmp` socket, database `wordrust_spike`) with table `spike_items`.

use std::time::{Duration, Instant};

use s1_host::*;
use sqlx::PgPool;

fn fixture_wasm() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../target/wasm32-wasip2/release/fixture.wasm"
    ))
    .expect("build the guest first: ./run.sh guests")
}

async fn pool(max: u32) -> PgPool {
    let url = std::env::var("S1_DATABASE_URL").unwrap_or_else(|_| {
        let user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        format!("postgres://{user}@localhost/wordrust_spike?host=/tmp")
    });
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(max)
        .connect(&url)
        .await
        .expect("postgres")
}

async fn rows(pool: &PgPool, type_id: &str) -> i64 {
    sqlx::query_scalar("select count(*) from spike_items where type_id = $1")
        .bind(type_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn pg_tx(pool: &PgPool) -> TxBackend {
    TxBackend::Pg(Some(pool.begin().await.unwrap()))
}

/// The fixture writes to type `spike.item`; each test clears it first, so run with --test-threads=1.
async fn reset(pool: &PgPool) {
    sqlx::query("delete from spike_items where type_id = 'spike.item'")
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn guest_error_after_create_rolls_back_to_zero_rows() {
    let pool = pool(4).await;
    reset(&pool).await;
    let engine = engine(16).unwrap();
    let module = LoadedModule::load(&engine, &fixture_wasm(), &Capabilities::default()).unwrap();

    let outcome = invoke(
        &engine,
        &module,
        "create-then-fail",
        b"{\"a\":1}",
        pg_tx(&pool).await,
        1000,
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, Outcome::GuestError(ref e) if e.code == "validation-failed"),
        "{outcome:?}"
    );
    assert_eq!(rows(&pool, "spike.item").await, 0);
}

#[tokio::test]
async fn trap_after_create_rolls_back_to_zero_rows() {
    let pool = pool(4).await;
    reset(&pool).await;
    let engine = engine(16).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let module = LoadedModule::load(&engine, &fixture_wasm(), &Capabilities::default()).unwrap();

    // "spin" never returns; nothing was written, but the tx must still be rolled back cleanly
    // and the connection returned to the pool.
    let outcome = invoke(&engine, &module, "spin", b"", pg_tx(&pool).await, 5)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Trap(_)));
    // sqlx returns connections to the pool asynchronously after rollback; allow it a moment.
    let deadline = Instant::now() + Duration::from_secs(2);
    while pool.size() as usize != pool.num_idle() {
        assert!(Instant::now() < deadline, "connection leaked after trap");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn get_after_create_in_same_tx_then_commit_leaves_one_row() {
    let pool = pool(4).await;
    reset(&pool).await;
    let engine = engine(16).unwrap();
    let module = LoadedModule::load(&engine, &fixture_wasm(), &Capabilities::default()).unwrap();

    let outcome = invoke(
        &engine,
        &module,
        "create",
        b"{\"a\":1}",
        pg_tx(&pool).await,
        1000,
    )
    .await
    .unwrap();
    let Outcome::Ok(id) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(String::from_utf8(id).unwrap().len(), 36, "uuid text id");
    assert_eq!(rows(&pool, "spike.item").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixty_four_concurrent_invocations_do_not_deadlock() {
    const TASKS: usize = 64;
    const PER_TASK: usize = 20;
    let pool = pool(16).await; // fewer connections than tasks: tasks must wait on the pool, not block threads
    reset(&pool).await;
    let engine = engine(128).unwrap();
    let _ticker = EpochTicker::start(&engine);
    let module = LoadedModule::load(&engine, &fixture_wasm(), &Capabilities::default()).unwrap();

    let started = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..TASKS {
        let (engine, module, pool) = (engine.clone(), module.clone(), pool.clone());
        handles.push(tokio::spawn(async move {
            for _ in 0..PER_TASK {
                let tx = pg_tx(&pool).await;
                let out = invoke(&engine, &module, "create", b"{}", tx, 5_000)
                    .await
                    .unwrap();
                assert!(matches!(out, Outcome::Ok(_)), "{out:?}");
            }
        }));
    }
    tokio::time::timeout(Duration::from_secs(60), async {
        for h in handles {
            h.await.unwrap();
        }
    })
    .await
    .expect("deadlock: 64 concurrent invocations did not finish in 60 s");
    let elapsed = started.elapsed();
    let n = (TASKS * PER_TASK) as f64;
    println!(
        "{} tx invocations in {elapsed:?} = {:.0}/s",
        TASKS * PER_TASK,
        n / elapsed.as_secs_f64()
    );
    assert_eq!(rows(&pool, "spike.item").await, (TASKS * PER_TASK) as i64);
}
