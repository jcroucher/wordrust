//! The registry builder (E08-02, extension-api §8).
//!
//! Collects contracts from core and from module manifests, validates them, solves
//! subscriber order, and produces the deterministic `.cms/registry.json`. A build
//! reports every problem it finds, not just the first, so the agent can fix them
//! in one pass.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use super::capability::{Capability, Described, is_ident};
use super::manifest::{Deprecation, INPUT_TYPES, InputField, Manifest, Subscription};
use crate::types::TypeRegistry;

/// Host contract majors this core supports (ADR-012).
pub const SUPPORTED_CONTRACTS: &[&str] = if cfg!(feature = "wit-v2-preview") {
    &["cms@1", "cms@2"]
} else {
    &["cms@1"]
};
pub const REGISTRY_FORMAT: u32 = 1;

/// Interceptor contracts core runs around every object save (E08-07).
pub const BEFORE_SAVE: &str = "content.before-save@1";
pub const AFTER_SAVE: &str = "content.after-save@1";
/// Filter contracts core applies while rendering (E08-08).
pub const NAVIGATION_ITEMS: &str = "navigation.items.transform@1";
pub const SEO_META: &str = "seo.meta.transform@1";
/// An item's rich text before it renders (E16c-13): `{type, field, doc}`.
pub const RENDER_CONTENT: &str = "render.content.transform@1";

/// Contracts core itself provides.
#[derive(Debug, Clone, Default)]
pub struct CoreContracts {
    /// Event names core emits, e.g. `content.core.page.saved@1`.
    pub events: Vec<String>,
    /// Interceptor contracts core invokes. Subscriptions must name the object
    /// types they intercept (`types`), each covered by an `objects:` grant.
    pub interceptors: Vec<String>,
    /// Filter contracts core applies.
    pub filters: Vec<String>,
}

impl CoreContracts {
    /// The events core emits for the given content types, plus the user events.
    pub fn for_types(types: &TypeRegistry) -> Self {
        let mut events = vec![
            "user.registered@1".to_string(),
            "user.deleted@1".to_string(),
        ];
        for ty in types.all() {
            events.push(saved_event(&ty.id));
            events.push(published_event(&ty.id));
        }
        events.sort();
        Self {
            events,
            interceptors: vec![BEFORE_SAVE.into(), AFTER_SAVE.into()],
            filters: vec![
                NAVIGATION_ITEMS.into(),
                SEO_META.into(),
                RENDER_CONTENT.into(),
            ],
        }
    }
}

/// `content.<type>.saved@1`: any create or update of an object.
pub fn saved_event(type_id: &str) -> String {
    format!("content.{type_id}.saved@1")
}

/// `content.<type>.published@1`: an object became public.
pub fn published_event(type_id: &str) -> String {
    format!("content.{type_id}.published@1")
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    #[error("module {module}: {message}")]
    Module { module: String, message: String },
    #[error("{contract} is provided by both {first} and {second}; a contract has one owner")]
    DuplicateOwner {
        contract: String,
        first: String,
        second: String,
    },
    #[error("module {module} subscribes to {contract}, which no module or core provides")]
    UnknownContract { module: String, contract: String },
    #[error("subscribers of {contract} have an ordering cycle: {modules}")]
    Cycle { contract: String, modules: String },
}

fn module_error(module: &str, message: impl Into<String>) -> RegistryError {
    RegistryError::Module {
        module: module.to_string(),
        message: message.into(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandEntry {
    pub owner: String,
    pub permission: String,
    pub errors: Vec<String>,
    pub destructive: bool,
    pub input: Option<String>,
    pub output: Option<String>,
    /// The admin action's name (E07-04).
    pub label: Option<String>,
    /// The admin input form, in field order (E07-04).
    pub fields: indexmap::IndexMap<String, InputField>,
    pub minor: u32,
    pub deprecated: Option<Deprecation>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryEntry {
    pub owner: String,
    pub permission: String,
    pub input: Option<String>,
    pub output: Option<String>,
    pub minor: u32,
    pub deprecated: Option<Deprecation>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventEntry {
    /// `core` or a module id.
    pub owner: String,
    /// Subscribing modules, by module id.
    pub subscribers: Vec<String>,
    pub minor: u32,
    pub deprecated: Option<Deprecation>,
}

/// One module's subscription to an interceptor or filter contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Subscriber {
    pub module: String,
    /// Object types an interceptor runs for; empty for filters.
    pub types: Vec<String>,
    /// Filters only: a failure fails the request instead of being skipped.
    pub fail_closed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobEntry {
    pub module: String,
    pub max_attempts: Option<u32>,
    pub cron: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleEntry {
    pub version: String,
    pub contract: String,
    pub license: String,
    pub capabilities: Vec<Described>,
    pub requires: Value,
    pub origin: Value,
}

/// The validated registry. Cheap to clone behind an `Arc`.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub modules: BTreeMap<String, ModuleEntry>,
    pub commands: BTreeMap<String, CommandEntry>,
    pub queries: BTreeMap<String, QueryEntry>,
    pub events: BTreeMap<String, EventEntry>,
    /// Interceptor contract → subscribers in solved order.
    pub interceptors: BTreeMap<String, Vec<Subscriber>>,
    /// Filter contract → subscribers in solved order.
    pub filters: BTreeMap<String, Vec<Subscriber>>,
    pub jobs: BTreeMap<String, JobEntry>,
    pub manifests: Vec<Manifest>,
}

impl Registry {
    /// Builds and validates the registry. Returns every error found.
    pub fn build(core: &CoreContracts, manifests: &[Manifest]) -> Result<Self, Vec<RegistryError>> {
        let mut errors = Vec::new();
        let mut reg = Registry::default();
        let mut sorted: Vec<&Manifest> = manifests.iter().collect();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));

        for event in &core.events {
            reg.events.insert(
                event.clone(),
                EventEntry {
                    owner: "core".into(),
                    subscribers: Vec::new(),
                    minor: 0,
                    deprecated: None,
                },
            );
        }

        let ids: BTreeSet<&str> = sorted.iter().map(|m| m.id.as_str()).collect();
        let mut seen = BTreeSet::new();
        for m in &sorted {
            if !seen.insert(m.id.as_str()) {
                errors.push(module_error(&m.id, "appears twice"));
                continue;
            }
            validate_module(m, &ids, &mut errors);
            let capabilities = m
                .capabilities
                .iter()
                .filter_map(|raw| match Capability::describe(raw) {
                    Ok(d) => Some(d),
                    Err(e) => {
                        errors.push(module_error(&m.id, e));
                        None
                    }
                })
                .collect::<Vec<_>>();
            check_wildcards(m, &capabilities, &mut errors);
            if let Err(e) = crate::theme_slots::parse(m) {
                errors.push(module_error(&m.id, e));
            }
            reg.modules.insert(
                m.id.clone(),
                ModuleEntry {
                    version: m.version.clone(),
                    contract: m.contract.clone(),
                    license: m.license.clone(),
                    capabilities,
                    requires: json!(m.requires),
                    origin: json!(m.origin),
                },
            );
            register_provides(m, &mut reg, &mut errors);
        }
        check_requires_cycles(&sorted, &mut errors);

        // Subscriptions need every provider registered first.
        let mut interceptor_subs: BTreeMap<String, Vec<(&str, &Subscription)>> = BTreeMap::new();
        let mut filter_subs: BTreeMap<String, Vec<(&str, &Subscription)>> = BTreeMap::new();
        for m in &sorted {
            for event in &m.subscribes.events {
                match reg.events.get_mut(event) {
                    Some(entry) => entry.subscribers.push(m.id.clone()),
                    None => errors.push(RegistryError::UnknownContract {
                        module: m.id.clone(),
                        contract: event.clone(),
                    }),
                }
            }
            for sub in &m.subscribes.interceptors {
                interceptor_subs
                    .entry(sub.name.clone())
                    .or_default()
                    .push((&m.id, sub));
            }
            for sub in &m.subscribes.filters {
                filter_subs
                    .entry(sub.name.clone())
                    .or_default()
                    .push((&m.id, sub));
            }
        }
        for (contract, subs) in interceptor_subs {
            if let Some(list) = solve(&contract, &subs, &core.interceptors, &sorted, &mut errors) {
                reg.interceptors.insert(contract, list);
            }
        }
        for (contract, subs) in filter_subs {
            if let Some(list) = solve(&contract, &subs, &core.filters, &sorted, &mut errors) {
                reg.filters.insert(contract, list);
            }
        }
        for entry in reg.events.values_mut() {
            entry.subscribers.sort();
        }
        reg.manifests = sorted.into_iter().cloned().collect();

        if errors.is_empty() {
            Ok(reg)
        } else {
            Err(errors)
        }
    }

    pub fn command(&self, name: &str) -> Option<&CommandEntry> {
        self.commands.get(name)
    }

    pub fn query(&self, name: &str) -> Option<&QueryEntry> {
        self.queries.get(name)
    }

    pub fn event_subscribers(&self, name: &str) -> &[String] {
        self.events
            .get(name)
            .map(|e| e.subscribers.as_slice())
            .unwrap_or(&[])
    }

    pub fn job(&self, name: &str) -> Option<&JobEntry> {
        self.jobs.get(name)
    }

    /// The interceptors of `contract` that run for `type_id`, in order.
    pub fn interceptors_for(&self, contract: &str, type_id: &str) -> Vec<&Subscriber> {
        self.interceptors
            .get(contract)
            .into_iter()
            .flatten()
            .filter(|s| s.types.iter().any(|t| t == type_id))
            .collect()
    }

    /// The filters of `contract`, in order.
    pub fn filters_for(&self, contract: &str) -> &[Subscriber] {
        self.filters.get(contract).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The registry as `.cms/registry.json` (extension-api §8). Deterministic:
    /// every map is ordered and no timestamps are included.
    pub fn to_json(&self) -> Value {
        let mut contracts = serde_json::Map::new();
        for (name, c) in &self.commands {
            contracts.insert(
                name.clone(),
                {
                    let mut entry = json!({
                        "kind": "command", "owner": c.owner, "permission": c.permission,
                        "input": c.input, "output": c.output, "errors": c.errors,
                        "exposure": { "rest": format!("POST /api/v1/commands/{name}"), "mcp": mcp_name(name) },
                        "annotations": { "destructive": c.destructive },
                    });
                    // Only when declared, so existing registries stay byte-identical.
                    if let Some(label) = &c.label {
                        entry["label"] = json!(label);
                    }
                    if !c.fields.is_empty() {
                        entry["input_fields"] = json!(c.fields);
                    }
                    versioning(&mut entry, c.minor, c.deprecated.as_ref());
                    entry
                },
            );
        }
        for (name, q) in &self.queries {
            let mut entry = json!({
                "kind": "query", "owner": q.owner, "permission": q.permission,
                "input": q.input, "output": q.output,
                "exposure": { "rest": format!("GET /api/v1/queries/{name}"), "mcp": mcp_name(name) },
            });
            versioning(&mut entry, q.minor, q.deprecated.as_ref());
            contracts.insert(name.clone(), entry);
        }
        for (name, e) in &self.events {
            let mut entry = json!({
                "kind": "event", "owner": e.owner,
                "subscribers": e.subscribers.iter().map(|m| json!({ "module": m })).collect::<Vec<_>>(),
            });
            versioning(&mut entry, e.minor, e.deprecated.as_ref());
            contracts.insert(name.clone(), entry);
        }
        for (kind, map) in [
            ("interceptor", &self.interceptors),
            ("filter", &self.filters),
        ] {
            for (name, subs) in map {
                let subscribers: Vec<Value> = subs
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let mut entry = json!({ "module": s.module, "order": i });
                        if !s.types.is_empty() {
                            entry["types"] = json!(s.types);
                        }
                        if s.fail_closed {
                            entry["fail_closed"] = json!(true);
                        }
                        entry
                    })
                    .collect();
                contracts.insert(
                    name.clone(),
                    json!({ "kind": kind, "owner": "core", "subscribers": subscribers }),
                );
            }
        }
        let egress: BTreeSet<String> = self
            .modules
            .values()
            .flat_map(|m| &m.capabilities)
            .filter_map(|d| match &d.capability {
                Capability::Http { host, .. } => Some(host.clone()),
                _ => None,
            })
            .collect();
        json!({
            "format": REGISTRY_FORMAT,
            "core": { "version": env!("CARGO_PKG_VERSION"), "contracts": SUPPORTED_CONTRACTS },
            "modules": self.modules,
            "contracts": contracts,
            "jobs": self.jobs,
            "egress_allow_list": egress,
        })
    }

    /// `.cms/manifest.json`: the higher-level site map used for agent context.
    pub fn manifest_json(&self) -> Value {
        json!({
            "format": REGISTRY_FORMAT,
            "modules": self.manifests.iter().map(|m| json!({
                "id": m.id, "version": m.version, "description": m.description,
                "object_types": m.provides.object_types,
                "commands": m.provides.commands, "queries": m.provides.queries,
            })).collect::<Vec<_>>(),
        })
    }

    /// Writes `.cms/registry.json` and `.cms/manifest.json` under `site_dir`.
    pub fn write(&self, site_dir: &Path) -> std::io::Result<()> {
        let dir = site_dir.join(".cms");
        std::fs::create_dir_all(&dir)?;
        let pretty = |v: &Value| serde_json::to_vec_pretty(v).unwrap_or_default();
        std::fs::write(dir.join("registry.json"), pretty(&self.to_json()))?;
        std::fs::write(dir.join("manifest.json"), pretty(&self.manifest_json()))
    }
}

/// `minor` and `deprecated` (with the earliest removal), only when set, so
/// registries without them stay byte-identical.
fn versioning(entry: &mut Value, minor: u32, deprecated: Option<&Deprecation>) {
    if minor > 0 {
        entry["minor"] = json!(minor);
    }
    if let Some(d) = deprecated {
        entry["deprecated"] = d.to_json();
    }
}

/// The MCP tool name for a contract: dots and `@` aren't allowed in tool names (S3).
pub fn mcp_name(contract: &str) -> String {
    contract.replace(['.', '-'], "_").replace('@', "_v")
}

/// `<ns>.<name>[.<name>…]@<major>`, all lowercase.
pub fn is_contract_name(s: &str) -> bool {
    let Some((path, major)) = s.rsplit_once('@') else {
        return false;
    };
    let segments: Vec<&str> = path.split('.').collect();
    segments.len() >= 2
        && segments.iter().all(|seg| is_ident(seg))
        && !major.is_empty()
        && major.chars().all(|c| c.is_ascii_digit())
}

fn owned_by(module: &str, name: &str) -> bool {
    name.strip_prefix(module)
        .is_some_and(|rest| rest.starts_with('.'))
}

fn validate_module(m: &Manifest, ids: &BTreeSet<&str>, errors: &mut Vec<RegistryError>) {
    if !is_ident(&m.id) || m.id.contains('-') {
        errors.push(module_error(&m.id, "the id must match [a-z][a-z0-9_]*"));
    }
    if m.id == "core" || m.id.starts_with("core_") {
        errors.push(module_error(&m.id, "the core namespace is reserved"));
    }
    if !SUPPORTED_CONTRACTS.contains(&m.contract.as_str()) {
        errors.push(module_error(
            &m.id,
            format!(
                "targets contract {}, but this core supports {}",
                m.contract,
                SUPPORTED_CONTRACTS.join(", ")
            ),
        ));
    }
    if m.version.split('.').count() != 3 || !m.version.split('.').all(|p| p.parse::<u64>().is_ok())
    {
        errors.push(module_error(
            &m.id,
            format!("version {} isn't MAJOR.MINOR.PATCH", m.version),
        ));
    }
    for dep in m.requires.modules.keys() {
        if !ids.contains(dep.as_str()) {
            errors.push(module_error(
                &m.id,
                format!("requires module {dep}, which isn't installed"),
            ));
        }
    }
    for name in m
        .provides
        .commands
        .iter()
        .chain(&m.provides.queries)
        .chain(&m.provides.events)
    {
        if !is_contract_name(name) {
            errors.push(module_error(
                &m.id,
                format!("{name} isn't a contract name like {}.thing@1", m.id),
            ));
        } else if !owned_by(&m.id, name) {
            errors.push(module_error(
                &m.id,
                format!("{name} must start with “{}.”", m.id),
            ));
        }
    }
    for name in &m.provides.commands {
        if !m.commands.contains_key(name) {
            errors.push(module_error(
                &m.id,
                format!(
                    "command {name} has no [commands.\"{name}\"] section (it needs a permission)"
                ),
            ));
        }
    }
    for name in m.commands.keys() {
        if !m.provides.commands.contains(name) {
            errors.push(module_error(
                &m.id,
                format!("[commands.\"{name}\"] isn't listed in provides.commands"),
            ));
        }
    }
    for name in &m.provides.queries {
        if !m.queries.contains_key(name) {
            errors.push(module_error(
                &m.id,
                format!("query {name} has no [queries.\"{name}\"] section (it needs a permission)"),
            ));
        }
    }
    for name in m.queries.keys() {
        if !m.provides.queries.contains(name) {
            errors.push(module_error(
                &m.id,
                format!("[queries.\"{name}\"] isn't listed in provides.queries"),
            ));
        }
    }
    for name in m.events.keys() {
        if !m.provides.events.contains(name) {
            errors.push(module_error(
                &m.id,
                format!("[events.\"{name}\"] isn't listed in provides.events"),
            ));
        }
    }
    let deprecations = m
        .commands
        .iter()
        .map(|(n, c)| (n, &c.deprecated))
        .chain(m.queries.iter().map(|(n, q)| (n, &q.deprecated)))
        .chain(m.events.iter().map(|(n, e)| (n, &e.deprecated)));
    for (name, d) in deprecations {
        let Some(d) = d else { continue };
        if super::contracts::core_minor(&d.since).is_none() {
            errors.push(module_error(
                &m.id,
                format!(
                    "{name}: deprecated.since `{}` must be a core version (MAJOR.MINOR)",
                    d.since
                ),
            ));
        }
        if let Some(r) = &d.replacement
            && (!is_contract_name(r) || r == name)
        {
            errors.push(module_error(
                &m.id,
                format!("{name}: deprecated.replacement `{r}` must be another contract name"),
            ));
        }
    }
    for (name, job) in &m.jobs {
        if !owned_by(&m.id, name) {
            errors.push(module_error(
                &m.id,
                format!("job {name} must start with “{}.”", m.id),
            ));
        }
        if let Some(expr) = &job.cron
            && let Err(e) = crate::jobs::parse_cron(expr)
        {
            errors.push(module_error(&m.id, format!("job {name}: {e}")));
        }
    }
    if !m.jobs.is_empty() && !m.capabilities.iter().any(|c| c == "jobs") {
        errors.push(module_error(
            &m.id,
            "declares [jobs] but not the jobs capability",
        ));
    }
    for ty in &m.provides.object_types {
        if !owned_by(&m.id, ty) {
            errors.push(module_error(
                &m.id,
                format!("object type {ty} must start with “{}.”", m.id),
            ));
        }
    }
}

/// Wildcards (`ns.*`) only for the module's own namespace (extension-api §4.2).
fn check_wildcards(m: &Manifest, caps: &[Described], errors: &mut Vec<RegistryError>) {
    for d in caps {
        if let Capability::Objects {
            namespace,
            name: None,
            ..
        } = &d.capability
            && namespace != &m.id
        {
            errors.push(module_error(
                &m.id,
                format!(
                    "{} uses a wildcard on another namespace; name the types exactly",
                    d.raw
                ),
            ));
        }
        if let Capability::Objects {
            namespace,
            name: Some(name),
            access,
        } = &d.capability
            && namespace == "core"
            && name == "user"
            && *access != super::capability::Access::Read
        {
            errors.push(module_error(
                &m.id,
                "users can only be read by modules; writes go through core",
            ));
        }
    }
}

/// A command's admin form fields: known types, identifier names, a target for
/// `ref` and options for `enum` (E07-04).
fn check_input_fields(
    m: &Manifest,
    contract: &str,
    spec: &super::manifest::CommandSpec,
    errors: &mut Vec<RegistryError>,
) {
    for (name, f) in &spec.fields {
        let problem = if !is_ident(name) || name.contains('-') {
            Some("the name must match [a-z][a-z0-9_]*".to_string())
        } else if !INPUT_TYPES.contains(&f.ty.as_str()) {
            Some(format!(
                "unknown type {}; use one of {}",
                f.ty,
                INPUT_TYPES.join(", ")
            ))
        } else if f.ty == "ref" && f.to.as_deref().is_none_or(str::is_empty) {
            Some("a ref field needs `to`".into())
        } else if f.ty == "enum" && f.options.is_empty() {
            Some("an enum field needs `options`".into())
        } else {
            None
        };
        if let Some(p) = problem {
            errors.push(module_error(
                &m.id,
                format!("{contract} input field {name}: {p}"),
            ));
        }
    }
}

fn register_provides(m: &Manifest, reg: &mut Registry, errors: &mut Vec<RegistryError>) {
    for (name, spec) in &m.commands {
        if let Some(existing) = reg.commands.get(name) {
            errors.push(RegistryError::DuplicateOwner {
                contract: name.clone(),
                first: existing.owner.clone(),
                second: m.id.clone(),
            });
            continue;
        }
        reg.commands.insert(
            name.clone(),
            CommandEntry {
                owner: m.id.clone(),
                permission: spec.permission.clone(),
                errors: spec.errors.clone(),
                destructive: spec.destructive,
                input: spec.input.clone(),
                output: spec.output.clone(),
                label: spec.label.clone(),
                fields: spec.fields.clone(),
                minor: spec.minor,
                deprecated: spec.deprecated.clone(),
            },
        );
        check_input_fields(m, name, spec, errors);
    }
    for (name, spec) in &m.queries {
        if let Some(existing) = reg.queries.get(name) {
            errors.push(RegistryError::DuplicateOwner {
                contract: name.clone(),
                first: existing.owner.clone(),
                second: m.id.clone(),
            });
            continue;
        }
        reg.queries.insert(
            name.clone(),
            QueryEntry {
                owner: m.id.clone(),
                permission: spec.permission.clone(),
                input: spec.input.clone(),
                output: spec.output.clone(),
                minor: spec.minor,
                deprecated: spec.deprecated.clone(),
            },
        );
    }
    for name in &m.provides.events {
        if let Some(existing) = reg.events.get(name) {
            errors.push(RegistryError::DuplicateOwner {
                contract: name.clone(),
                first: existing.owner.clone(),
                second: m.id.clone(),
            });
            continue;
        }
        reg.events.insert(
            name.clone(),
            EventEntry {
                owner: m.id.clone(),
                subscribers: Vec::new(),
                minor: m.events.get(name).map_or(0, |e| e.minor),
                deprecated: m.events.get(name).and_then(|e| e.deprecated.clone()),
            },
        );
    }
    for (name, spec) in &m.jobs {
        reg.jobs.insert(
            name.clone(),
            JobEntry {
                module: m.id.clone(),
                max_attempts: spec.max_attempts,
                cron: spec.cron.clone(),
            },
        );
    }
}

fn check_requires_cycles(manifests: &[&Manifest], errors: &mut Vec<RegistryError>) {
    let edges: Vec<(String, Vec<String>)> = manifests
        .iter()
        .map(|m| (m.id.clone(), m.requires.modules.keys().cloned().collect()))
        .collect();
    let constraints: Vec<(String, String)> = edges
        .iter()
        .flat_map(|(id, deps)| deps.iter().map(move |d| (d.clone(), id.clone())))
        .collect();
    let nodes: Vec<String> = edges.iter().map(|(id, _)| id.clone()).collect();
    if let Err(cycle) = topo_order(&nodes, &constraints) {
        errors.push(RegistryError::Cycle {
            contract: "requires.modules".into(),
            modules: cycle.join(" → "),
        });
    }
}

/// Checks the subscriptions to one interceptor or filter contract and puts them
/// in order. `None` (with errors pushed) when the contract is unknown, a
/// subscription is invalid, or the order has a cycle.
fn solve(
    contract: &str,
    subs: &[(&str, &Subscription)],
    known: &[String],
    manifests: &[&Manifest],
    errors: &mut Vec<RegistryError>,
) -> Option<Vec<Subscriber>> {
    if !known.iter().any(|k| k == contract) {
        for (module, _) in subs {
            errors.push(RegistryError::UnknownContract {
                module: module.to_string(),
                contract: contract.to_string(),
            });
        }
        return None;
    }
    let interceptor = contract == BEFORE_SAVE || contract == AFTER_SAVE;
    let before = errors.len();
    for (module, sub) in subs {
        if interceptor {
            if sub.types.is_empty() {
                errors.push(module_error(
                    module,
                    format!(
                        "its {contract} interceptor must list the object types it runs for (`types`)"
                    ),
                ));
            }
            let manifest = manifests.iter().find(|m| m.id == *module);
            // Both hooks need write access: before-save can change the data,
            // and after-save can veto, which blocks every save of the type.
            for ty in &sub.types {
                if !manifest.is_some_and(|m| grants_object(m, ty, true)) {
                    errors.push(module_error(
                        module,
                        format!(
                            "intercepts {ty} for {contract} without write access to it (`objects:{ty}:rw` or `publish`)"
                        ),
                    ));
                }
            }
            if sub.fail_closed.is_some() {
                errors.push(module_error(
                    module,
                    format!(
                        "`fail_closed` is for filters; interceptors always fail closed ({contract})"
                    ),
                ));
            }
        } else {
            if !sub.types.is_empty() {
                errors.push(module_error(
                    module,
                    format!("`types` is for interceptors; filters run for every call ({contract})"),
                ));
            }
            // A filter changes what every visitor sees, and a fail-closed one
            // can take pages down: both are capabilities the approver sees.
            let fail_closed = sub.fail_closed == Some(true);
            let manifest = manifests.iter().find(|m| m.id == *module);
            if !manifest.is_some_and(|m| grants_filter(m, contract, fail_closed)) {
                let need = if fail_closed {
                    format!("filter:{contract}:fail-closed")
                } else {
                    format!("filter:{contract}")
                };
                errors.push(module_error(
                    module,
                    format!("filters {contract} without the `{need}` capability"),
                ));
            }
        }
    }
    let order = match order_subscribers(contract, subs) {
        Ok(order) => order,
        Err(e) => {
            errors.push(e);
            return None;
        }
    };
    if errors.len() > before {
        return None;
    }
    Some(
        order
            .into_iter()
            .filter_map(|module| {
                let (_, sub) = subs.iter().find(|(m, _)| *m == module)?;
                Some(Subscriber {
                    module,
                    types: sub.types.clone(),
                    fail_closed: sub.fail_closed.unwrap_or(false),
                })
            })
            .collect(),
    )
}

/// Whether `m` may subscribe a filter to `contract`: `filter:<contract>`, or
/// `filter:<contract>:fail-closed` (which also covers the plain form).
fn grants_filter(m: &Manifest, contract: &str, fail_closed: bool) -> bool {
    m.capabilities.iter().any(|raw| {
        matches!(
            Capability::parse(raw),
            Ok(Capability::Filter { contract: c, fail_closed: f }) if c == contract && (f || !fail_closed)
        )
    })
}

/// Whether `m` holds an `objects:` capability covering `type_id`; with
/// `write`, one that allows writing it (`rw` or `publish`).
fn grants_object(m: &Manifest, type_id: &str, write: bool) -> bool {
    let Some((ns, name)) = type_id.split_once('.') else {
        return false;
    };
    m.capabilities.iter().any(|raw| {
        matches!(
            Capability::parse(raw),
            Ok(Capability::Objects { namespace, name: n, access })
                if namespace == ns
                    && n.as_deref().is_none_or(|n| n == name)
                    && (!write || access != super::capability::Access::Read)
        )
    })
}

/// Orders the subscribers of one interceptor or filter contract: `before`/`after`
/// constraints, ties broken by module id, `before = ["*"]` means first (only one
/// module may claim it). Constraints naming modules that don't subscribe are ignored.
pub fn order_subscribers(
    contract: &str,
    subs: &[(&str, &Subscription)],
) -> Result<Vec<String>, RegistryError> {
    let nodes: Vec<String> = subs.iter().map(|(m, _)| m.to_string()).collect();
    let present: BTreeSet<&str> = subs.iter().map(|(m, _)| *m).collect();
    let mut constraints = Vec::new();
    let firsts: Vec<&str> = subs
        .iter()
        .filter(|(_, s)| s.before.iter().any(|b| b == "*"))
        .map(|(m, _)| *m)
        .collect();
    if firsts.len() > 1 {
        return Err(RegistryError::Cycle {
            contract: contract.to_string(),
            modules: format!("{} all claim to run first", firsts.join(", ")),
        });
    }
    for (module, sub) in subs {
        for b in &sub.before {
            if b == "*" {
                for other in &present {
                    if other != module {
                        constraints.push((module.to_string(), other.to_string()));
                    }
                }
            } else if present.contains(b.as_str()) {
                constraints.push((module.to_string(), b.clone()));
            }
        }
        for a in &sub.after {
            if present.contains(a.as_str()) {
                constraints.push((a.clone(), module.to_string()));
            }
        }
    }
    topo_order(&nodes, &constraints).map_err(|cycle| RegistryError::Cycle {
        contract: contract.to_string(),
        modules: cycle.join(" → "),
    })
}

/// Kahn's algorithm with a sorted ready set, so ties break by name. On failure
/// returns one cycle as a path that starts and ends on the same node.
fn topo_order(nodes: &[String], edges: &[(String, String)]) -> Result<Vec<String>, Vec<String>> {
    let mut indegree: BTreeMap<&str, usize> = nodes.iter().map(|n| (n.as_str(), 0)).collect();
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (from, to) in edges {
        if indegree.contains_key(from.as_str()) && indegree.contains_key(to.as_str()) {
            out.entry(from.as_str()).or_default().push(to.as_str());
            *indegree.entry(to.as_str()).or_default() += 1;
        }
    }
    let mut ready: BTreeSet<&str> = indegree
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(n, _)| *n)
        .collect();
    let mut order = Vec::new();
    while let Some(n) = ready.pop_first() {
        order.push(n.to_string());
        for next in out.get(n).into_iter().flatten() {
            if let Some(d) = indegree.get_mut(next) {
                *d -= 1;
                if *d == 0 {
                    ready.insert(next);
                }
            }
        }
    }
    if order.len() == nodes.len() {
        Ok(order)
    } else {
        let done: BTreeSet<&str> = order.iter().map(String::as_str).collect();
        Err(find_cycle(&indegree, edges, &done))
    }
}

/// Every node Kahn's algorithm left over still has a predecessor that was left
/// over too, so walking predecessors (the smallest name first, for a stable
/// message) from any of them must come back round to a node already seen.
fn find_cycle(
    indegree: &BTreeMap<&str, usize>,
    edges: &[(String, String)],
    done: &BTreeSet<&str>,
) -> Vec<String> {
    let left = |n: &str| indegree.contains_key(n) && !done.contains(n);
    let mut preds: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (from, to) in edges {
        if left(from) && left(to) {
            preds.entry(to.as_str()).or_default().insert(from.as_str());
        }
    }
    let Some(start) = indegree.keys().copied().find(|n| left(n)) else {
        return Vec::new();
    };
    let mut walk = vec![start];
    let mut node = start;
    loop {
        let Some(prev) = preds.get(node).and_then(|p| p.first().copied()) else {
            return walk.iter().map(|n| n.to_string()).collect();
        };
        if let Some(at) = walk.iter().position(|n| *n == prev) {
            // walk[at..] is the cycle, followed backwards: turn it round and
            // start it at its smallest name.
            let mut cycle: Vec<String> = walk[at..].iter().rev().map(|n| n.to_string()).collect();
            let first = (0..cycle.len()).min_by_key(|&i| &cycle[i]).unwrap_or(0);
            cycle.rotate_left(first);
            cycle.push(cycle[0].clone());
            return cycle;
        }
        walk.push(prev);
        node = prev;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> Manifest {
        Manifest::parse(text).expect("fixture manifest parses")
    }

    fn core() -> CoreContracts {
        CoreContracts {
            events: vec!["user.deleted@1".into(), "content.core.page.saved@1".into()],
            interceptors: vec![BEFORE_SAVE.into(), AFTER_SAVE.into()],
            filters: vec![
                NAVIGATION_ITEMS.into(),
                SEO_META.into(),
                RENDER_CONTENT.into(),
            ],
        }
    }

    const EVENTS: &str = r#"
id = "events"
version = "1.0.0"
contract = "cms@1"
license = "Apache-2.0"
capabilities = ["objects:events.*:rw", "objects:core.user:r", "jobs", "email:send"]
provides = { object_types = ["events.event"], commands = ["events.rsvp@1"], queries = ["events.upcoming@1"] }
subscribes = { events = ["user.deleted@1"] }

[commands."events.rsvp@1"]
permission = "authenticated"
errors = ["event_full"]

[queries."events.upcoming@1"]
permission = "public"

[jobs]
"events.send-confirmation" = { max_attempts = 5 }
"events.reminders" = { cron = "0 0 9 * * *" }
"#;

    #[test]
    fn builds_the_events_module() {
        let reg = Registry::build(&core(), &[manifest(EVENTS)]).expect("valid");
        assert_eq!(reg.command("events.rsvp@1").unwrap().owner, "events");
        assert_eq!(reg.query("events.upcoming@1").unwrap().permission, "public");
        assert_eq!(reg.event_subscribers("user.deleted@1"), ["events"]);
        assert_eq!(
            reg.job("events.reminders").unwrap().cron.as_deref(),
            Some("0 0 9 * * *")
        );
        let caps = &reg.modules["events"].capabilities;
        assert!(
            caps.iter()
                .all(|c| !c.label.is_empty() && !c.description.is_empty())
        );
    }

    #[test]
    fn output_is_deterministic() {
        let other = EVENTS
            .replace("id = \"events\"", "id = \"tickets\"")
            .replace("events.", "tickets.")
            .replace("objects:events", "objects:tickets");
        let a = Registry::build(&core(), &[manifest(EVENTS), manifest(&other)]).unwrap();
        let b = Registry::build(&core(), &[manifest(&other), manifest(EVENTS)]).unwrap();
        assert_eq!(
            serde_json::to_string(&a.to_json()).unwrap(),
            serde_json::to_string(&b.to_json()).unwrap()
        );
    }

    #[test]
    fn two_owners_of_a_command_fail() {
        let thief = r#"
id = "thief"
version = "1.0.0"
contract = "cms@1"
license = "MIT"
provides = { commands = ["events.rsvp@1"] }
[commands."events.rsvp@1"]
permission = "public"
"#;
        let errs = Registry::build(&core(), &[manifest(EVENTS), manifest(thief)]).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| matches!(e, RegistryError::DuplicateOwner { .. })),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.to_string().contains("must start with “thief.”")),
            "{errs:?}"
        );
    }

    #[test]
    fn unknown_subscription_fails() {
        let text = EVENTS.replace("user.deleted@1", "user.exploded@1");
        let errs = Registry::build(&core(), &[manifest(&text)]).unwrap_err();
        assert!(
            errs.iter().any(|e| matches!(e, RegistryError::UnknownContract { contract, .. } if contract == "user.exploded@1")),
            "{errs:?}"
        );
    }

    fn subscriber(id: &str, caps: &str, subscribes: &str) -> Manifest {
        manifest(&format!(
            "id = \"{id}\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\n\
             capabilities = [{caps}]\n{subscribes}\n"
        ))
    }

    #[test]
    fn interceptors_and_filters_are_solved_in_order() {
        let a = subscriber(
            "alpha",
            r#""objects:events.event:rw", "filter:navigation.items.transform@1:fail-closed""#,
            r#"[[subscribes.interceptors]]
name = "content.before-save@1"
types = ["events.event"]
after = ["beta"]
[[subscribes.filters]]
name = "navigation.items.transform@1"
fail_closed = true"#,
        );
        let b = subscriber(
            "beta",
            r#""objects:events.event:rw", "filter:navigation.items.transform@1""#,
            r#"[[subscribes.interceptors]]
name = "content.before-save@1"
types = ["events.event"]
[[subscribes.filters]]
name = "navigation.items.transform@1""#,
        );
        let reg = Registry::build(&core(), &[a, b, manifest(EVENTS)]).expect("valid");
        let order: Vec<&str> = reg
            .interceptors_for(BEFORE_SAVE, "events.event")
            .iter()
            .map(|s| s.module.as_str())
            .collect();
        assert_eq!(order, ["beta", "alpha"]);
        assert!(reg.interceptors_for(BEFORE_SAVE, "core.article").is_empty());
        let filters = reg.filters_for(NAVIGATION_ITEMS);
        assert_eq!(filters[0].module, "alpha");
        assert!(filters[0].fail_closed && !filters[1].fail_closed);
        let json = reg.to_json();
        assert_eq!(
            json["contracts"][BEFORE_SAVE]["subscribers"][0],
            json!({ "module": "beta", "order": 0, "types": ["events.event"] })
        );
    }

    #[test]
    fn a_read_grant_can_neither_change_nor_block_a_save() {
        for contract in [BEFORE_SAVE, AFTER_SAVE] {
            let reader = subscriber(
                "reader",
                r#""objects:events.event:r""#,
                &format!(
                    "[[subscribes.interceptors]]\nname = \"{contract}\"\ntypes = [\"events.event\"]"
                ),
            );
            let errs = Registry::build(&core(), &[reader, manifest(EVENTS)]).unwrap_err();
            assert!(
                errs.iter().any(|e| e.to_string().contains(&format!(
                    "intercepts events.event for {contract} without write access to it (`objects:events.event:rw` or `publish`)"
                ))),
                "{contract}: {errs:?}"
            );
            let writer = subscriber(
                "writer",
                r#""objects:events.event:rw""#,
                &format!(
                    "[[subscribes.interceptors]]\nname = \"{contract}\"\ntypes = [\"events.event\"]"
                ),
            );
            let reg = Registry::build(&core(), &[writer, manifest(EVENTS)]).expect("valid");
            assert_eq!(reg.interceptors_for(contract, "events.event").len(), 1);
        }
    }

    #[test]
    fn a_filter_needs_its_capability_and_fail_closed_the_stronger_one() {
        let sub = |caps: &str, fail_closed: bool| {
            subscriber(
                "shaper",
                caps,
                &format!(
                    "[[subscribes.filters]]\nname = \"navigation.items.transform@1\"\nfail_closed = {fail_closed}"
                ),
            )
        };
        let built = |m| Registry::build(&core(), &[m]);
        let err = |r: Result<Registry, Vec<RegistryError>>| {
            r.unwrap_err()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(
            err(built(sub("", false)))
                .contains("filters navigation.items.transform@1 without the `filter:navigation.items.transform@1` capability")
        );
        assert!(
            err(built(sub(r#""filter:navigation.items.transform@1""#, true)))
                .contains("`filter:navigation.items.transform@1:fail-closed`")
        );
        // Another contract's grant doesn't cover this one.
        assert!(built(sub(r#""filter:seo.meta.transform@1""#, false)).is_err());
        assert!(built(sub(r#""filter:navigation.items.transform@1""#, false)).is_ok());
        assert!(
            built(sub(
                r#""filter:navigation.items.transform@1:fail-closed""#,
                true
            ))
            .is_ok()
        );
        assert!(
            built(sub(
                r#""filter:navigation.items.transform@1:fail-closed""#,
                false
            ))
            .is_ok()
        );
    }

    #[test]
    fn bad_interceptor_subscriptions_fail() {
        // No types; a type without a grant; fail_closed on an interceptor; types
        // on a filter; an unknown interceptor contract.
        let m = subscriber(
            "nosy",
            r#""objects:nosy.*:rw""#,
            r#"[[subscribes.interceptors]]
name = "content.before-save@1"
[[subscribes.interceptors]]
name = "content.after-save@1"
types = ["core.article"]
fail_closed = true
[[subscribes.interceptors]]
name = "commerce.order.validate@1"
types = ["nosy.thing"]
[[subscribes.filters]]
name = "seo.meta.transform@1"
types = ["core.article"]"#,
        );
        let errs = Registry::build(&core(), &[m]).unwrap_err();
        let msgs: Vec<String> = errs.iter().map(ToString::to_string).collect();
        for needle in [
            "must list the object types",
            "intercepts core.article for content.after-save@1 without write access",
            "interceptors always fail closed",
            "`types` is for interceptors",
            "commerce.order.validate@1, which no module or core provides",
        ] {
            assert!(
                msgs.iter().any(|m| m.contains(needle)),
                "{needle}: {msgs:?}"
            );
        }
    }

    #[test]
    fn an_interceptor_cycle_fails_the_build_with_its_path() {
        let sub = |id: &str, after: &str| {
            subscriber(
                id,
                &format!("\"objects:{id}.*:rw\", \"objects:events.event:r\""),
                &format!(
                    "[[subscribes.interceptors]]\nname = \"content.before-save@1\"\ntypes = [\"events.event\"]\nafter = [\"{after}\"]"
                ),
            )
        };
        let errs =
            Registry::build(&core(), &[sub("a", "c"), sub("b", "a"), sub("c", "b")]).unwrap_err();
        assert!(
            errs.iter().any(|e| e.to_string()
                == "subscribers of content.before-save@1 have an ordering cycle: a → b → c → a"),
            "{errs:?}"
        );
    }

    #[test]
    fn bad_capabilities_fail() {
        let text = EVENTS.replace(
            "\"email:send\"",
            "\"network:request:unrestricted\", \"objects:core.*:rw\"",
        );
        let errs = Registry::build(&core(), &[manifest(&text)]).unwrap_err();
        let msgs: Vec<String> = errs.iter().map(ToString::to_string).collect();
        assert!(
            msgs.iter()
                .any(|m| m.contains("network:request:unrestricted")),
            "{msgs:?}"
        );
        assert!(
            msgs.iter()
                .any(|m| m.contains("wildcard on another namespace")),
            "{msgs:?}"
        );
    }

    #[test]
    fn requires_cycles_fail() {
        let a = r#"
id = "a"
version = "1.0.0"
contract = "cms@1"
license = "MIT"
requires = { modules = { b = "^1" } }
"#;
        let b = a
            .replace("id = \"a\"", "id = \"b\"")
            .replace("b = \"^1\"", "a = \"^1\"");
        let errs = Registry::build(&core(), &[manifest(a), manifest(&b)]).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| matches!(e, RegistryError::Cycle { .. })),
            "{errs:?}"
        );
    }

    fn sub(before: &[&str], after: &[&str]) -> Subscription {
        Subscription {
            name: "x.y@1".into(),
            before: before.iter().map(|s| s.to_string()).collect(),
            after: after.iter().map(|s| s.to_string()).collect(),
            types: vec![],
            fail_closed: None,
        }
    }

    #[test]
    fn subscribers_are_ordered_with_deterministic_ties() {
        let (a, b, c) = (sub(&[], &["c"]), sub(&[], &[]), sub(&[], &[]));
        let order = order_subscribers("x.y@1", &[("a", &a), ("b", &b), ("c", &c)]).unwrap();
        assert_eq!(order, ["b", "c", "a"]);
        let first = sub(&["*"], &[]);
        let order = order_subscribers("x.y@1", &[("a", &a), ("z", &first), ("c", &c)]).unwrap();
        assert_eq!(order[0], "z");
    }

    #[test]
    fn ordering_cycles_fail() {
        let (a, b) = (sub(&["b"], &[]), sub(&["a"], &[]));
        let err = order_subscribers("x.y@1", &[("a", &a), ("b", &b)]).unwrap_err();
        assert!(matches!(err, RegistryError::Cycle { .. }));
        let (x, y) = (sub(&["*"], &[]), sub(&["*"], &[]));
        assert!(order_subscribers("x.y@1", &[("x", &x), ("y", &y)]).is_err());
    }

    #[test]
    fn a_cycle_error_prints_the_cycle_path() {
        // a before b, b before c, c before a; d runs after a (it depends on the
        // cycle but isn't in it, so it isn't named); e is unconstrained.
        let (a, b, c) = (sub(&["b"], &[]), sub(&["c"], &[]), sub(&["a"], &[]));
        let (d, e) = (sub(&[], &["a"]), sub(&[], &[]));
        let subs = [("a", &a), ("b", &b), ("c", &c), ("d", &d), ("e", &e)];
        let err = order_subscribers("x.y@1", &subs).unwrap_err();
        assert_eq!(
            err.to_string(),
            "subscribers of x.y@1 have an ordering cycle: a → b → c → a"
        );
    }

    mod ordering_props {
        use super::super::topo_order;
        use proptest::prelude::*;

        /// Up to 12 nodes and random edges from lower to higher index: always a DAG.
        fn dag() -> impl Strategy<Value = (Vec<String>, Vec<(String, String)>)> {
            (2usize..12).prop_flat_map(|n| {
                let nodes: Vec<String> = (0..n).map(|i| format!("m{i:02}")).collect();
                let edges = proptest::collection::vec((0..n, 0..n), 0..30).prop_map(move |pairs| {
                    pairs
                        .into_iter()
                        .filter(|(a, b)| a < b)
                        .map(|(a, b)| (format!("m{a:02}"), format!("m{b:02}")))
                        .collect::<Vec<_>>()
                });
                (Just(nodes), edges)
            })
        }

        proptest! {
            #[test]
            fn every_edge_is_respected_and_the_order_is_stable(
                (nodes, edges) in dag(),
                seed in any::<u64>(),
            ) {
                let order = topo_order(&nodes, &edges).unwrap();
                prop_assert_eq!(order.len(), nodes.len());
                let at = |n: &str| order.iter().position(|o| o == n).unwrap();
                for (from, to) in &edges {
                    prop_assert!(at(from) < at(to), "{from} before {to}: {order:?}");
                }
                // Input order doesn't matter: the same graph shuffled sorts the same.
                let mut shuffled_nodes = nodes.clone();
                let mut shuffled_edges = edges.clone();
                let mut r = seed;
                let mut next = |len: usize| { r = r.wrapping_mul(6364136223846793005).wrapping_add(1); (r >> 33) as usize % len };
                for i in (1..shuffled_nodes.len()).rev() { let j = next(i + 1); shuffled_nodes.swap(i, j); }
                for i in (1..shuffled_edges.len().max(1)).rev() { let j = next(i + 1); shuffled_edges.swap(i, j); }
                prop_assert_eq!(topo_order(&shuffled_nodes, &shuffled_edges).unwrap(), order);
            }

            #[test]
            fn a_back_edge_is_reported_as_a_real_cycle(
                (nodes, mut edges) in dag(),
                pick in any::<prop::sample::Index>(),
            ) {
                prop_assume!(!edges.is_empty());
                // A back edge to the start of a forward edge closes a cycle.
                let (from, to) = edges[pick.index(edges.len())].clone();
                edges.push((to, from));
                let cycle = topo_order(&nodes, &edges).unwrap_err();
                prop_assert!(cycle.len() >= 3 && cycle.first() == cycle.last(), "{cycle:?}");
                for w in cycle.windows(2) {
                    prop_assert!(
                        edges.contains(&(w[0].clone(), w[1].clone())),
                        "{} → {} isn't an edge: {cycle:?}", w[0], w[1]
                    );
                }
            }
        }
    }

    #[test]
    fn contract_names() {
        assert!(is_contract_name("events.rsvp@1"));
        assert!(is_contract_name("content.core.page.saved@1"));
        assert!(!is_contract_name("rsvp@1"));
        assert!(!is_contract_name("events.rsvp"));
        assert!(!is_contract_name("Events.rsvp@1"));
        assert_eq!(mcp_name("events.rsvp@1"), "events_rsvp_v1");
    }
}
