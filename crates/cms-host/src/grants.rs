//! What a module may do, from its manifest's capabilities (extension-api §4).
//!
//! Two layers enforce it here:
//!
//! - **Link time** (E09-03): [`Grants::interfaces`] names the host interfaces
//!   the linker defines; anything else the component imports fails before it
//!   runs. [`import_gaps`] explains such failures in plain words first.
//! - **Call time** (E09-04): every object call checks [`Grants::can_read`],
//!   [`Grants::can_write`] or [`Grants::can_publish`] for the type.

use cms_core::extension::Manifest;
use cms_core::extension::capability::{Access, Capability};
use wasmtime::Engine;
use wasmtime::component::Component;

/// One `objects:` grant.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ObjectGrant {
    namespace: String,
    /// `None` for `namespace.*`.
    name: Option<String>,
    access: Access,
}

impl ObjectGrant {
    fn covers(&self, type_id: &str) -> bool {
        let Some((ns, name)) = type_id.split_once('.') else {
            return false;
        };
        ns == self.namespace && self.name.as_deref().is_none_or(|n| n == name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    objects: Vec<ObjectGrant>,
    pub email: bool,
    pub jobs: bool,
    /// Hosts from `http:<host>` capabilities.
    pub http_hosts: Vec<String>,
}

impl Grants {
    pub fn from_manifest(manifest: &Manifest) -> Result<Self, Vec<String>> {
        let mut grants = Grants::default();
        let mut errors = Vec::new();
        for raw in &manifest.capabilities {
            match Capability::parse(raw) {
                Ok(Capability::Objects {
                    namespace,
                    name,
                    access,
                }) => grants.objects.push(ObjectGrant {
                    namespace,
                    name,
                    access,
                }),
                Ok(Capability::EmailSend) => grants.email = true,
                Ok(Capability::Jobs) => grants.jobs = true,
                Ok(Capability::Http { host, .. }) => grants.http_hosts.push(host),
                // Declared and approved, but no host interface uses them yet.
                Ok(_) => {}
                Err(e) => errors.push(e),
            }
        }
        if errors.is_empty() {
            Ok(grants)
        } else {
            Err(errors)
        }
    }

    fn access(&self, type_id: &str) -> Option<Access> {
        self.objects
            .iter()
            .filter(|g| g.covers(type_id))
            .map(|g| g.access)
            .max_by_key(|a| match a {
                Access::Read => 0,
                Access::ReadWrite => 1,
                Access::Publish => 2,
            })
    }

    pub fn can_read(&self, type_id: &str) -> bool {
        self.access(type_id).is_some()
    }

    pub fn can_write(&self, type_id: &str) -> bool {
        matches!(
            self.access(type_id),
            Some(Access::ReadWrite | Access::Publish)
        )
    }

    /// Moving an item to or from a public status needs `objects:<t>:publish` (S0).
    pub fn can_publish(&self, type_id: &str) -> bool {
        self.access(type_id) == Some(Access::Publish)
    }

    /// The `cms:host` interfaces the linker defines for this module.
    pub fn interfaces(&self) -> Vec<&'static str> {
        let mut out = vec!["types", "objects", "settings", "log", "context"];
        if self.email {
            out.push("email");
        }
        if self.jobs {
            out.push("jobs");
        }
        if !self.http_hosts.is_empty() {
            out.push("http-egress");
        }
        out
    }
}

/// WASI interfaces a module may import. Rust's standard library needs these
/// (S1); filesystem and sockets are never linked.
const WASI_ALLOWED: &[&str] = &[
    "wasi:io/",
    "wasi:clocks/",
    "wasi:random/",
    "wasi:cli/environment",
    "wasi:cli/exit",
    "wasi:cli/stdin",
    "wasi:cli/stdout",
    "wasi:cli/stderr",
    "wasi:cli/terminal-",
];

/// An import the module needs but won't get, explained for the person approving it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportGap {
    pub import: String,
    pub message: String,
}

impl std::fmt::Display for ImportGap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Compares what the component imports with what the manifest grants, before
/// linking. An empty result means the linker will satisfy every import.
pub fn import_gaps(engine: &Engine, component: &Component, grants: &Grants) -> Vec<ImportGap> {
    let allowed = grants.interfaces();
    let mut gaps = Vec::new();
    for (name, _) in component.component_type().imports(engine) {
        if let Some(rest) = name.strip_prefix("cms:host/") {
            let interface = rest.split('@').next().unwrap_or(rest);
            if allowed.contains(&interface) {
                continue;
            }
            let message = match interface {
                "email" => format!(
                    "The module sends email ({name}), but module.toml doesn't declare the `email:send` capability."
                ),
                "jobs" => format!(
                    "The module queues background jobs ({name}), but module.toml doesn't declare the `jobs` capability."
                ),
                "http-egress" => format!(
                    "The module makes outbound HTTP requests ({name}), but module.toml doesn't declare any `http:<host>` capability."
                ),
                _ => format!("The module imports {name}, which this host doesn't provide."),
            };
            gaps.push(ImportGap {
                import: name.to_string(),
                message,
            });
        } else if name.starts_with("wasi:") {
            if WASI_ALLOWED.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let what = if name.starts_with("wasi:filesystem") {
                "the file system"
            } else if name.starts_with("wasi:sockets") {
                "network sockets"
            } else {
                "a system interface"
            };
            gaps.push(ImportGap {
                import: name.to_string(),
                message: format!(
                    "The module uses {what} ({name}). Modules never get {what}; store data with objects and use http-egress for the network."
                ),
            });
        } else {
            gaps.push(ImportGap {
                import: name.to_string(),
                message: format!("The module imports {name}, which this host doesn't provide."),
            });
        }
    }
    gaps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(caps: &[&str]) -> Manifest {
        let caps: Vec<String> = caps.iter().map(|c| format!("\"{c}\"")).collect();
        Manifest::parse(&format!(
            "id = \"events\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\ncapabilities = [{}]\n",
            caps.join(", ")
        ))
        .expect("manifest parses")
    }

    #[test]
    fn object_grants_match_by_namespace_and_name() {
        let g = Grants::from_manifest(&manifest(&[
            "objects:events.*:rw",
            "objects:core.article:r",
            "objects:shop.order:publish",
        ]))
        .expect("valid");
        assert!(g.can_write("events.rsvp"));
        assert!(!g.can_publish("events.event"));
        assert!(g.can_read("core.article"));
        assert!(!g.can_write("core.article"));
        assert!(!g.can_read("core.page"));
        assert!(g.can_publish("shop.order"));
        assert!(!g.can_read("shop.customer"));
    }

    #[test]
    fn interfaces_follow_capabilities() {
        let none = Grants::from_manifest(&manifest(&[])).expect("valid");
        assert!(!none.interfaces().contains(&"email"));
        let all = Grants::from_manifest(&manifest(&["email:send", "jobs", "http:api.example.com"]))
            .expect("valid");
        assert!(all.interfaces().contains(&"email"));
        assert!(all.interfaces().contains(&"jobs"));
        assert!(all.interfaces().contains(&"http-egress"));
    }

    #[test]
    fn bad_capabilities_are_reported() {
        let errors = Grants::from_manifest(&manifest(&["objects:events:rw", "http:*"]))
            .expect_err("invalid");
        assert_eq!(errors.len(), 2);
    }
}
