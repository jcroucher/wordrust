//! The crate mirror (E11-09) against a fixture upstream: a sparse index,
//! downloads, the crates.io versions API and OSV, served locally. The crates
//! are real (`cargo package`), and real offline cargo builds resolve them
//! through the synced mirror.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use builder::mirror::{self, Availability, MirrorState, Upstream};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

struct Fixture {
    /// Sparse index files by path.
    index: std::collections::BTreeMap<String, String>,
    /// `.crate` bytes by `<name>-<version>`.
    archives: std::collections::BTreeMap<String, Vec<u8>>,
    /// The versions API: publish times for crates whose index lines have none.
    api: std::collections::BTreeMap<String, Value>,
}

fn now() -> DateTime<Utc> {
    "2026-10-19T00:00:00Z".parse().unwrap()
}

/// `cargo package` for a dependency-free crate; returns the `.crate` bytes.
fn package(dir: &Path, name: &str, version: &str) -> Vec<u8> {
    let src = dir.join(format!("{name}-{version}"));
    std::fs::create_dir_all(src.join("src")).unwrap();
    std::fs::write(
        src.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\
             description = \"fixture\"\nlicense = \"MIT\"\n\n[workspace]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        src.join("src/lib.rs"),
        format!("pub fn version() -> &'static str {{ \"{version}\" }}\n"),
    )
    .unwrap();
    let out = Command::new("cargo")
        .args(["package", "--no-verify", "--allow-dirty", "--offline", "-q"])
        .current_dir(&src)
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read(src.join(format!("target/package/{name}-{version}.crate"))).unwrap()
}

fn line(
    name: &str,
    version: &str,
    bytes: &[u8],
    pubtime: Option<DateTime<Utc>>,
    yanked: bool,
) -> String {
    let mut v = json!({
        "name": name, "vers": version, "deps": [], "features": {},
        "cksum": hex::encode(Sha256::digest(bytes)), "yanked": yanked,
    });
    if let Some(t) = pubtime {
        v["pubtime"] = json!(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    }
    v.to_string()
}

async fn serve(fixture: Fixture) -> String {
    let state = Arc::new(fixture);
    let app = Router::new()
        .route(
            "/index/{*path}",
            get(|State(f): State<Arc<Fixture>>, UrlPath(p): UrlPath<String>| async move {
                f.index.get(&p).cloned().ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/dl/{name}/{file}",
            get(|State(f): State<Arc<Fixture>>, UrlPath((_, file)): UrlPath<(String, String)>| async move {
                let key = file.trim_end_matches(".crate").to_string();
                f.archives.get(&key).cloned().ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/api/v1/crates/{name}/versions",
            get(|State(f): State<Arc<Fixture>>, UrlPath(name): UrlPath<String>| async move {
                f.api.get(&name).map(|v| v.to_string()).ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/osv/v1/querybatch",
            post(|body: String| async move {
                let q: Value = serde_json::from_str(&body).unwrap();
                let results: Vec<Value> = q["queries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|q| {
                        let key = (q["package"]["name"].as_str().unwrap(), q["version"].as_str().unwrap());
                        match key {
                            ("gamma", "0.1.0") => json!({ "vulns": [{ "id": "RUSTSEC-2099-0001" }] }),
                            ("alpha", "0.1.0") => json!({ "vulns": [{ "id": "RUSTSEC-2099-0002" }] }),
                            _ => json!({}),
                        }
                    })
                    .collect();
                json!({ "results": results }).to_string()
            }),
        )
        .route(
            "/osv/v1/vulns/{id}",
            get(|UrlPath(id): UrlPath<String>| async move {
                match id.as_str() {
                    "RUSTSEC-2099-0002" => json!({ "id": id, "database_specific": { "informational": "unmaintained" } }),
                    _ => json!({ "id": id }),
                }
                .to_string()
            }),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn upstream(base: &str) -> Upstream {
    Upstream {
        index_url: format!("{base}/index/"),
        download_url: format!("{base}/dl/{{crate}}/{{crate}}-{{version}}.crate"),
        api_url: Some(format!("{base}/api/v1")),
        osv_url: Some(format!("{base}/osv")),
    }
}

/// An offline `cargo build` of a crate depending on `dep`, with only the
/// mirror as its registry. Returns stderr on failure.
fn build_with(mirror_dir: &Path, work: &Path, dep: &str) -> Result<(), String> {
    let name = format!("consumer{}", uuid::Uuid::now_v7().simple());
    let dir = work.join(&name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [dependencies]\n{dep}\n\n[workspace]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    let home = work.join(format!("{name}-cargo-home"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), mirror::cargo_config(mirror_dir)).unwrap();
    let rustup = std::env::var("RUSTUP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap()).join(".rustup"));
    let out = Command::new("cargo")
        .args(["build", "--offline", "-q"])
        .current_dir(&dir)
        .env("CARGO_HOME", &home)
        .env("RUSTUP_HOME", rustup)
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

#[tokio::test]
async fn the_mirror_serves_only_allow_listed_cooled_down_unflagged_crates() {
    let tmp = tempfile::tempdir().unwrap();
    let pkgs = tmp.path().join("pkgs");
    let alpha1 = package(&pkgs, "alpha", "0.1.0");
    let alpha2 = package(&pkgs, "alpha", "0.2.0");
    let beta = package(&pkgs, "beta", "0.1.0");
    let gamma = package(&pkgs, "gamma", "0.1.0");
    let delta = package(&pkgs, "delta", "0.1.0");
    let eps1 = package(&pkgs, "eps", "1.0.0");
    let eps11 = package(&pkgs, "eps", "1.1.0");
    let old = now() - Duration::days(30);
    let mut fx = Fixture {
        index: Default::default(),
        archives: Default::default(),
        api: Default::default(),
    };
    fx.index.insert(
        mirror::index_path("alpha"),
        [
            line("alpha", "0.1.0", &alpha1, Some(old), false),
            // Two days old: still cooling.
            line(
                "alpha",
                "0.2.0",
                &alpha2,
                Some(now() - Duration::days(2)),
                false,
            ),
        ]
        .join("\n"),
    );
    fx.index.insert(
        mirror::index_path("beta"),
        line("beta", "0.1.0", &beta, Some(old), false),
    );
    // No pubtime in the index: the API has it.
    fx.index.insert(
        mirror::index_path("gamma"),
        line("gamma", "0.1.0", &gamma, None, false),
    );
    fx.api.insert(
        "gamma".into(),
        json!({ "versions": [{ "num": "0.1.0", "created_at": old.to_rfc3339() }] }),
    );
    // The archive served isn't the one the index vouches for.
    fx.index.insert(
        mirror::index_path("delta"),
        line("delta", "0.1.0", &delta, Some(old), false),
    );
    // Two versions on one compatible line: only the newer is kept, unless pinned.
    fx.index.insert(
        mirror::index_path("eps"),
        [
            line("eps", "1.0.0", &eps1, Some(old), false),
            line("eps", "1.1.0", &eps11, Some(old), false),
        ]
        .join("\n"),
    );
    for (key, bytes) in [
        ("eps-1.0.0", &eps1),
        ("eps-1.1.0", &eps11),
        ("alpha-0.1.0", &alpha1),
        ("alpha-0.2.0", &alpha2),
        ("beta-0.1.0", &beta),
        ("gamma-0.1.0", &gamma),
        ("delta-0.1.0", &beta),
    ] {
        fx.archives.insert(key.into(), bytes.clone());
    }
    let base = serve(fx).await;

    let dir = tmp.path().join("crates");
    let allowed: BTreeSet<String> = ["alpha", "gamma", "delta", "eps"].map(String::from).into();
    let none = BTreeSet::new();
    let report = mirror::sync(&dir, &upstream(&base), &allowed, &none, now())
        .await
        .unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!((report.available, report.held_back), (2, 3), "{report:?}");

    let state = MirrorState::load(&dir).unwrap().unwrap();
    let alpha = state.version("alpha", "0.1.0").unwrap();
    assert_eq!(alpha.availability, Availability::Available);
    assert_eq!(
        alpha.notices,
        ["RUSTSEC-2099-0002"],
        "informational: shown, not blocking"
    );
    assert_eq!(
        state.version("alpha", "0.2.0").unwrap().availability,
        Availability::Cooling {
            until: now() + Duration::days(5)
        }
    );
    assert_eq!(
        state.version("gamma", "0.1.0").unwrap().availability,
        Availability::Advisory {
            ids: vec!["RUSTSEC-2099-0001".into()]
        }
    );
    assert_eq!(
        state.version("delta", "0.1.0").unwrap().availability,
        Availability::ChecksumMismatch
    );
    assert!(state.version("beta", "0.1.0").is_none());
    assert_eq!(
        state.version("eps", "1.1.0").unwrap().availability,
        Availability::Available
    );
    assert_eq!(
        state.version("eps", "1.0.0").unwrap().availability,
        Availability::NotKept
    );
    assert!(!dir.join("eps-1.0.0.crate").exists(), "not downloaded");
    assert!(dir.join("alpha-0.1.0.crate").is_file());
    for absent in ["alpha-0.2.0", "beta-0.1.0", "gamma-0.1.0", "delta-0.1.0"] {
        assert!(!dir.join(format!("{absent}.crate")).exists(), "{absent}");
    }

    // Real builds, offline, with the mirror as the only registry.
    let work = tmp.path().join("work");
    build_with(&dir, &work, "alpha = \"0.1\"").unwrap();
    let cooling = build_with(&dir, &work, "alpha = \"=0.2.0\"").unwrap_err();
    assert!(cooling.contains("alpha"), "{cooling}");
    let not_allowed = build_with(&dir, &work, "beta = \"0.1\"").unwrap_err();
    assert!(not_allowed.contains("beta"), "{not_allowed}");
    let flagged = build_with(&dir, &work, "gamma = \"0.1\"").unwrap_err();
    assert!(flagged.contains("gamma"), "{flagged}");

    // The gate explains each refusal from the lockfile.
    let lock = |name: &str, version: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"{}\"\n",
            mirror::CRATES_IO_SOURCE
        )
    };
    let lockfile = [
        "version = 4\n".to_string(),
        lock("alpha", "0.1.0"),
        lock("alpha", "0.2.0"),
        lock("beta", "0.1.0"),
        lock("gamma", "0.1.0"),
        "[[package]]\nname = \"evil\"\nversion = \"1.0.0\"\nsource = \"git+https://example.com/evil#abc\"\n".into(),
        "[[package]]\nname = \"site-types\"\nversion = \"0.1.0\"\n".into(),
    ]
    .join("\n");
    let diags = mirror::check_lockfile(&lockfile, &state, &state.allowed).unwrap();
    let messages: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (d.level.as_str(), d.message.as_str()))
        .collect();
    assert_eq!(messages.len(), 5, "{messages:#?}");
    assert!(messages.contains(&("warning", "alpha 0.1.0: advisory notice RUSTSEC-2099-0002")));
    assert!(messages.iter().any(|(l, m)| *l == "error"
        && m.starts_with("alpha 0.2.0 was published less than 7 days ago")
        && m.contains("2026-10-24")));
    assert!(
        messages
            .iter()
            .any(|(l, m)| *l == "error" && m.starts_with("beta isn't on the crate allow-list"))
    );
    assert!(messages.contains(&(
        "error",
        "gamma 0.1.0 has a security advisory (RUSTSEC-2099-0001)"
    )));
    assert!(
        messages
            .iter()
            .any(|(l, m)| *l == "error" && m.starts_with("evil 1.0.0 comes from git+"))
    );

    // The same through the checks gate: a red `crates` step.
    let wt = tmp.path().join("site");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("Cargo.lock"), &lockfile).unwrap();
    let config = builder::checks::ChecksConfig {
        artifacts_dir: tmp.path().join("artifacts"),
        mirror: Some(mirror::MirrorConfig {
            dir: dir.clone(),
            upstream: upstream(&base),
        }),
        ..Default::default()
    };
    let backend =
        builder::sandbox::local::LocalUnsafeDev::new(true, &tmp.path().join("cache"), None)
            .unwrap();
    let report = builder::checks::run(&backend, "cr_crates", &wt, "0000", &config).await;
    assert!(!report.ok);
    let step = report.steps.iter().find(|s| s.name == "crates").unwrap();
    assert_eq!(step.status, builder::checks::StepStatus::Failed);
    assert_eq!(
        step.summary,
        "Failed: 4 crates aren't available from the mirror."
    );
    std::fs::write(
        wt.join("Cargo.lock"),
        ["version = 4\n".to_string(), lock("alpha", "0.1.0")].join("\n"),
    )
    .unwrap();
    let report = builder::checks::run(&backend, "cr_crates", &wt, "0001", &config).await;
    assert!(report.ok, "{:?}", report.steps);

    // A week later, with no advisory data reachable: alpha 0.2.0 is new to
    // the advisory check, so it waits; 0.1.0 stays available.
    let mut offline = upstream(&base);
    offline.osv_url = Some("http://127.0.0.1:9/osv".into());
    let report = mirror::sync(&dir, &offline, &allowed, &none, now() + Duration::days(7))
        .await
        .unwrap();
    assert!(
        report.errors.iter().any(|e| e.starts_with("advisories:")),
        "{report:?}"
    );
    let state = MirrorState::load(&dir).unwrap().unwrap();
    assert_eq!(
        state.version("alpha", "0.1.0").unwrap().availability,
        Availability::Available
    );
    assert_eq!(
        state.version("alpha", "0.2.0").unwrap().availability,
        Availability::Unchecked
    );
    // With advisories back, it's served.
    let report = mirror::sync(
        &dir,
        &upstream(&base),
        &allowed,
        &none,
        now() + Duration::days(7),
    )
    .await
    .unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    build_with(&dir, &work, "alpha = \"=0.2.0\"").unwrap();

    // A lock pinning a version the mirror passed over (or never saw) names it
    // for a sync; versions already judged, and crates not allowed, aren't.
    let state = MirrorState::load(&dir).unwrap().unwrap();
    let candidate = [
        "version = 4\n".to_string(),
        lock("eps", "1.0.0"),
        lock("eps", "0.9.0"),
        lock("alpha", "0.2.0"),
        lock("beta", "0.1.0"),
    ]
    .concat();
    assert_eq!(
        mirror::unfetched_locks(&candidate, Some(&state), &allowed),
        [("eps", "0.9.0"), ("eps", "1.0.0")]
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .into()
    );
    assert_eq!(
        mirror::unfetched_locks(&candidate, None, &allowed).len(),
        3,
        "no mirror yet: every allowed lock"
    );

    // A version the site's lockfile pins is kept too.
    let pinned: BTreeSet<(String, String)> = mirror::locked_versions(&lock("eps", "1.0.0"));
    mirror::sync(
        &dir,
        &upstream(&base),
        &allowed,
        &pinned,
        now() + Duration::days(7),
    )
    .await
    .unwrap();
    let state = MirrorState::load(&dir).unwrap().unwrap();
    assert_eq!(
        state.version("eps", "1.0.0").unwrap().availability,
        Availability::Available
    );
    build_with(&dir, &work, "eps = \"=1.0.0\"").unwrap();
    assert!(
        !mirror::unfetched_locks(&lock("eps", "1.0.0"), Some(&state), &allowed)
            .contains(&("eps".into(), "1.0.0".into()))
    );
}

#[test]
fn the_default_allow_list_is_the_sdks_dependency_closure() {
    let lock: toml::Table = toml::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/Cargo.lock"
        ))
        .unwrap(),
    )
    .unwrap();
    let closure: BTreeSet<&str> = lock["package"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p.get("source").and_then(|s| s.as_str()) == Some(mirror::CRATES_IO_SOURCE))
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    let defaults: BTreeSet<&str> = mirror::DEFAULT_ALLOWED.iter().copied().collect();
    assert_eq!(closure, defaults);
}
