//! Compose inspection (E11-01, docs/ops/docker.md "Rules the real file must
//! keep"): cms can't write the site repo and nothing has a Docker socket; the
//! sandbox has no secrets, no production database and no internet.

use std::collections::BTreeSet;

use serde_norway::Value;

fn compose() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/compose.yml");
    serde_norway::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn service<'a>(c: &'a Value, name: &str) -> &'a Value {
    &c["services"][name]
}

/// A service key, falling back to the `<<: *hardened` merge (resolved by
/// compose, not by the YAML parser).
fn field<'a>(svc: &'a Value, key: &str) -> &'a Value {
    if svc[key].is_null() {
        &svc["<<"][key]
    } else {
        &svc[key]
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_sequence()
        .map(|s| {
            s.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn env_keys(v: &Value) -> BTreeSet<String> {
    v["environment"]
        .as_mapping()
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn nothing_mounts_the_docker_socket() {
    let c = compose();
    for (name, svc) in c["services"].as_mapping().unwrap() {
        for v in strings(&svc["volumes"]) {
            assert!(
                !v.contains("docker.sock"),
                "{name:?} mounts the Docker socket: {v}"
            );
        }
        assert_ne!(
            svc["privileged"].as_bool(),
            Some(true),
            "{name:?} is privileged"
        );
    }
}

#[test]
fn cms_reads_the_site_repo_but_cant_write_it() {
    let c = compose();
    let volumes = strings(&service(&c, "cms")["volumes"]);
    let site: Vec<&String> = volumes
        .iter()
        .filter(|v| v.contains("/data/site"))
        .collect();
    assert_eq!(site.len(), 1, "{volumes:?}");
    assert!(site[0].ends_with("/data/site:ro"), "{}", site[0]);
    // The builder is the site's writer.
    let builder = strings(&service(&c, "builder")["volumes"]);
    assert!(
        builder.iter().any(|v| v.ends_with(":/data/site")),
        "{builder:?}"
    );
}

#[test]
fn the_sandbox_is_locked_down() {
    let c = compose();
    let s = service(&c, "sandbox");
    assert_eq!(field(s, "read_only").as_bool(), Some(true));
    assert_eq!(strings(&s["cap_drop"]), ["ALL"]);
    assert!(
        strings(field(s, "security_opt"))
            .iter()
            .any(|o| o.starts_with("no-new-privileges"))
    );
    assert!(s["pids_limit"].as_u64().is_some() && s["mem_limit"].as_str().is_some());
    assert_eq!(s["user"].as_str(), Some("10003:10003"));
    // Only the internal sandbox network.
    assert_eq!(strings(&s["networks"]), ["sandbox"]);
    assert_eq!(c["networks"]["sandbox"]["internal"].as_bool(), Some(true));
    // No secrets: only the listen address.
    assert_eq!(env_keys(s), BTreeSet::from(["SANDBOX_BIND".to_string()]));
    // Worktrees read-only; nothing else from the data root but caches.
    for v in strings(&s["volumes"]) {
        assert!(
            v.ends_with("/worktrees:ro") || v.contains("/cache/"),
            "unexpected sandbox mount {v}"
        );
    }
    // The crate mirror is read-only for jobs; the builder writes it (E11-09).
    let volumes = strings(&s["volumes"]);
    assert!(
        volumes
            .iter()
            .any(|v| v.ends_with("/cache/crates:/mirror:ro")),
        "{volumes:?}"
    );
    let builder = strings(&service(&c, "builder")["volumes"]);
    assert!(
        builder
            .iter()
            .any(|v| v.ends_with("/cache/crates:/data/cache/crates")),
        "{builder:?}"
    );
}

#[test]
fn the_production_database_is_off_the_sandbox_network() {
    let c = compose();
    for name in ["postgres", "cms"] {
        let nets = strings(&service(&c, name)["networks"]);
        assert!(
            !nets.contains(&"sandbox".to_string()),
            "{name} is on the sandbox network"
        );
    }
    let preview = strings(&service(&c, "pg-preview")["networks"]);
    assert!(!preview.contains(&"default".to_string()));
}

#[test]
fn every_service_is_read_only() {
    let c = compose();
    for (name, svc) in c["services"].as_mapping().unwrap() {
        assert_eq!(
            field(svc, "read_only").as_bool(),
            Some(true),
            "{name:?} isn't read-only"
        );
    }
}
