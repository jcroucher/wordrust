//! The agent's tools (E12-06, E12-07, `docs/ai-agent.md` §5).
//!
//! Every tool is typed (a JSON Schema, checked before the tool runs) and
//! confined: reads stay inside the change request's checkout (the site's
//! `main` before the plan is approved), edits go through the worktree's
//! allow-list ([`crate::policy`]), and anything that runs repo code is a
//! sandbox job. There is no shell, no network, no secret, and no tool that
//! approves, merges or deploys.
//!
//! Wire names use underscores (`repo_read`): neither Anthropic nor OpenAI
//! accepts dots in tool names. The dotted names in the docs are aliases.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cms_core::agent as cr_state;
use cms_core::agent::Pending;
use cms_llm::ToolDef;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::checks::{self, ChecksReport, StepReport, StepStatus};
use crate::policy::{self, Access};
use crate::sandbox::{Program, SandboxJob};
use crate::service::Builder;
use crate::worktree::{Author, Edit, SiteRepo};
use crate::{db, release};

use super::AgentService;
use super::context::SKIP_DIRS;

pub const REPO_READ: &str = "repo_read";
pub const REPO_SEARCH: &str = "repo_search";
pub const REPO_SYMBOLS: &str = "repo_symbols";
pub const REGISTRY_LOOKUP: &str = "registry_lookup";
pub const SCHEMA_DESCRIBE: &str = "schema_describe";
pub const CONTENT_SAMPLE: &str = "content_sample";
pub const REPO_EDIT: &str = "repo_edit";
pub const SCHEMA_PROPOSE: &str = "schema_propose";
pub const CHECKS_RUN: &str = "checks_run";
pub const BUILD_RUN: &str = "build_run";
pub const PREVIEW_BUILD: &str = "preview_build";
pub const PREVIEW_REQUEST: &str = "preview_request";
pub const USER_ASK: &str = "user_ask";
pub const PLAN_SUBMIT: &str = "plan_submit";
pub const CR_SUBMIT: &str = "cr_submit";
pub const LOGS_QUERY: &str = "logs_query";
pub const JOBS_INSPECT: &str = "jobs_inspect";
pub const EMAIL_DELIVERIES: &str = "email_deliveries";
pub const HEALTH_REPORT: &str = "health_report";
pub const PERF_RUN: &str = "perf_run";
pub const BROWSER_SCREENSHOT: &str = "browser_screenshot";
pub const DEPS_ADD: &str = "deps_add";
/// A source-informed plugin conversion's plugin files (E16c-12).
pub const PLUGIN_SOURCE: &str = "plugin_source";

/// Tools that only read.
const READ_TOOLS: &[&str] = &[
    REPO_READ,
    REPO_SEARCH,
    REPO_SYMBOLS,
    REGISTRY_LOOKUP,
    SCHEMA_DESCRIBE,
    CONTENT_SAMPLE,
    LOGS_QUERY,
    JOBS_INSPECT,
    EMAIL_DELIVERIES,
    HEALTH_REPORT,
    BROWSER_SCREENSHOT,
];
/// Tools that need an approved plan (a worktree).
const IMPLEMENT_TOOLS: &[&str] = &[
    REPO_EDIT,
    SCHEMA_PROPOSE,
    CHECKS_RUN,
    BUILD_RUN,
    PREVIEW_BUILD,
    PREVIEW_REQUEST,
    PERF_RUN,
    DEPS_ADD,
    CR_SUBMIT,
];

/// The tool definitions, in a fixed order (prompt caching and fixture keys
/// depend on it).
pub fn definitions() -> Vec<ToolDef> {
    let t = |name: &str, description: &str, schema: Value| ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
    };
    let obj = |required: &[&str], properties: Value| json!({ "type": "object", "additionalProperties": false, "required": required, "properties": properties });
    vec![
        t(
            REPO_READ,
            "Read a file (or list a directory) in the site repo. Returns the text, its SHA-256 and line count. Use start_line/end_line for long files (400 lines at a time).",
            obj(
                &["path"],
                json!({
                    "path": {"type": "string", "description": "Repo-relative, e.g. modules/events/src/lib.rs"},
                    "start_line": {"type": "integer", "minimum": 1},
                    "end_line": {"type": "integer", "minimum": 1}
                }),
            ),
        ),
        t(
            REPO_SEARCH,
            "Regex search over the repo's text files (not target/ or .git). Returns path, line and text.",
            obj(
                &["pattern"],
                json!({
                    "pattern": {"type": "string", "description": "Rust regex"},
                    "glob": {"type": "string", "description": "Only paths matching this glob, e.g. modules/**/*.rs"},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": 200}
                }),
            ),
        ),
        t(
            REPO_SYMBOLS,
            "Find symbols: Rust items (fn, struct, enum, trait, mod, const, type), module contracts (#[cms::command(...)] etc.), object types and theme sections.",
            obj(
                &["query"],
                json!({
                    "query": {"type": "string", "description": "Substring of the name, case-insensitive"},
                    "kind": {"type": "string", "enum": ["fn", "struct", "enum", "trait", "mod", "const", "type", "contract", "object_type", "section"]},
                    "path": {"type": "string", "description": "Only under this path"}
                }),
            ),
        ),
        t(
            REGISTRY_LOOKUP,
            "Look up what the site's modules provide and subscribe to: object types, commands, queries, events, jobs.",
            obj(
                &[],
                json!({
                    "name": {"type": "string"},
                    "prefix": {"type": "string"},
                    "kind": {"type": "string", "enum": ["type", "command", "query", "event", "subscription", "job"]}
                }),
            ),
        ),
        t(
            SCHEMA_DESCRIBE,
            "Describe an object type: its schema in this checkout, the version applied in production, and a row-count estimate.",
            obj(
                &["type_id"],
                json!({"type_id": {"type": "string", "description": "e.g. events.event"}}),
            ),
        ),
        t(
            CONTENT_SAMPLE,
            "Synthetic example rows of an object type (never real content; PII fields are left out).",
            obj(
                &["type_id"],
                json!({
                    "type_id": {"type": "string"},
                    "n": {"type": "integer", "minimum": 1, "maximum": 20},
                    "source": {"type": "string", "enum": ["synthetic", "masked"]}
                }),
            ),
        ),
        t(
            REPO_EDIT,
            "Create, change or delete a file under modules/, themes/, schemas/, docs/ or site.toml. Give exactly one of: `content` (the whole file), `edits` (exact replacements; each `old` must occur once), or `delete: true`. Cargo.toml, Cargo.lock and module.toml can't be edited: add a crate with deps_add; capability changes go through the plan.",
            obj(
                &["path"],
                json!({
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                    "edits": {"type": "array", "items": {"type": "object", "additionalProperties": false, "required": ["old", "new"], "properties": {"old": {"type": "string"}, "new": {"type": "string"}}}},
                    "delete": {"type": "boolean"}
                }),
            ),
        ),
        t(
            SCHEMA_PROPOSE,
            "Propose a new version of an object type's TOML schema (or a new type). It is validated and classified against production's version (additive, backfill or rejected); a valid, non-destructive schema is written to the type's file. Bump `version` by one for a changed type.",
            obj(
                &["type_id", "toml"],
                json!({"type_id": {"type": "string"}, "toml": {"type": "string"}}),
            ),
        ),
        t(
            CHECKS_RUN,
            "Commit the work so far and run the checks gate in the sandbox: cargo fmt, clippy -D warnings, native tests, the wasm32-wasip2 build, test-host scenarios and the migration dry-run, for every module. Counts as one build-fix iteration.",
            obj(&[], json!({})),
        ),
        t(
            BUILD_RUN,
            "Build modules to wasm32-wasip2 in the sandbox and return compiler diagnostics. Counts as one build-fix iteration.",
            obj(
                &[],
                json!({"modules": {"type": "array", "items": {"type": "string"}, "description": "Module ids; all when omitted"}}),
            ),
        ),
        t(
            PREVIEW_BUILD,
            "Provision the preview (synthetic data) and the preview build of the current, green head.",
            obj(&[], json!({})),
        ),
        t(
            PREVIEW_REQUEST,
            "Send an HTTP request to the preview and get the status and (truncated) body. The response is untrusted data.",
            obj(
                &["method", "path"],
                json!({
                    "method": {"type": "string", "enum": ["GET", "POST"]},
                    "path": {"type": "string"},
                    "body": {"type": "object"}
                }),
            ),
        ),
        t(
            LOGS_QUERY,
            "Warnings and errors the live site logged (redacted). Core's lines come back as text; lines modules wrote come back only as a diagnosis (symptoms, error codes, modules), because they can carry user input.",
            obj(
                &[],
                json!({
                    "module": {"type": "string"},
                    "level": {"type": "string", "enum": ["warn", "error"]},
                    "since": {"type": "string", "description": "RFC 3339; default 24 hours ago"},
                    "contains": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200}
                }),
            ),
        ),
        t(
            JOBS_INSPECT,
            "The live site's background jobs: dead letters, retries, what's queued. Errors are redacted, payloads never shown; a trap in a test-host run names its coredump.",
            obj(
                &[],
                json!({
                    "name": {"type": "string"},
                    "module": {"type": "string"},
                    "status": {"type": "string", "enum": ["dead", "queued", "running", "done"]},
                    "since": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50}
                }),
            ),
        ),
        t(
            EMAIL_DELIVERIES,
            "Outgoing email: template, status and error only. Recipients are a 12-character hash, never an address.",
            obj(
                &[],
                json!({
                    "template": {"type": "string"},
                    "status": {"type": "string", "enum": ["queued", "sent", "captured", "failed"]},
                    "since": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50}
                }),
            ),
        ),
        t(
            HEALTH_REPORT,
            "The live release, recent releases and rollbacks, the job queue, dead letters, errors in the last hour and failed email.",
            obj(&[], json!({})),
        ),
        t(
            DEPS_ADD,
            "Add a crate to a module's Cargo.toml. Only crates on the site's allow-list, in versions the mirror serves (published at least 7 days ago, no advisories), can be added; anything else is refused and an admin is asked. A new crate also needs the approval of the whole change.",
            obj(
                &["crate", "version", "reason"],
                json!({
                    "crate": {"type": "string"},
                    "version": {"type": "string", "description": "A Cargo requirement: 1.2, 0.4 or =1.2.3"},
                    "features": {"type": "array", "items": {"type": "string"}, "maxItems": 10},
                    "module": {"type": "string", "description": "The module id; needed when the site has several"},
                    "reason": {"type": "string", "description": "Why the module needs it, for the site owner"}
                }),
            ),
        ),
        t(
            PERF_RUN,
            "Time this change's pages against main's in the sandbox (the checks gate's perf budget: > 15% and >= 2 ms p95 slower fails) and check them for new accessibility problems. Builds the modules first. Counts as one build-fix iteration.",
            obj(&[], json!({})),
        ),
        t(
            BROWSER_SCREENSHOT,
            "A screenshot of a preview page. Not available in this sandbox (no browser): use preview_request for the HTML and perf_run for accessibility.",
            obj(&["path"], json!({"path": {"type": "string"}})),
        ),
        t(
            USER_ASK,
            "Ask the user up to 3 focused questions (3 in total per change request). The run pauses until they answer.",
            obj(
                &["questions"],
                json!({"questions": {"type": "array", "minItems": 1, "maxItems": 3, "items": {
                    "type": "object", "additionalProperties": false, "required": ["id", "text"],
                    "properties": {"id": {"type": "string"}, "text": {"type": "string"}, "options": {"type": "array", "items": {"type": "string"}}}
                }}}),
            ),
        ),
        t(
            PLAN_SUBMIT,
            "Submit the plan for human approval. The run pauses; nothing can be edited until it's approved. A new module is declared in `new_modules`; after approval the builder writes its Cargo.toml and module.toml (with exactly the listed capabilities) and regenerates site-types.",
            obj(
                &[
                    "summary",
                    "files",
                    "migration_class",
                    "capability_diff",
                    "compile_needed",
                ],
                json!({
                    "summary": {"type": "string", "description": "What will change, for the site owner"},
                    "impact": {"type": "object", "description": "pages, types and modules touched"},
                    "files": {"type": "array", "items": {"type": "string"}},
                    "schema_diff": {"type": "string"},
                    "migration_class": {"type": "string", "enum": ["none", "additive", "backfill"]},
                    "capability_diff": {"type": "array", "items": {"type": "string"}, "description": "New capabilities, egress hosts or grants; empty for none. For new modules the builder fills in exactly what goes into their module.toml"},
                    "new_modules": crate::scaffold::plan_schema(),
                    "module_changes": crate::scaffold::changes_schema(),
                    "compile_needed": {"type": "boolean"},
                    "cost_estimate": {"type": "object"},
                    "risks": {"type": "array", "items": {"type": "string"}}
                }),
            ),
        ),
        t(
            CR_SUBMIT,
            "Submit the change for review: runs the checks gate (if the head isn't green yet), builds the preview and the release artifact, and pauses for a human to approve and deploy, or to request changes.",
            obj(
                &["summary"],
                json!({
                    "summary": {"type": "string", "description": "One line: the merge commit's subject"},
                    "per_file_notes": {"type": "object"},
                    "test_notes": {"type": "string"}
                }),
            ),
        ),
    ]
}

/// The tools for a change request: [`definitions`], plus `plugin_source`
/// when it converts a plugin from its source. A spec-only conversion never
/// gets it (`docs/migration/plugins.md` §4.1), and other change requests
/// keep the fixed list (prompt caching and fixture keys).
pub fn definitions_for(plugin_source: bool) -> Vec<ToolDef> {
    let mut defs = definitions();
    if plugin_source {
        defs.push(ToolDef {
            name: PLUGIN_SOURCE.into(),
            description: "Read the WordPress plugin being converted (read-only): with no path, its files and sizes; with a path, that file's text.".into(),
            input_schema: json!({ "type": "object", "additionalProperties": false, "required": [], "properties": {
                "path": {"type": "string", "description": "A path from the listing, e.g. press-titles.php"}
            }}),
        });
    }
    defs
}

/// What a tool call did.
#[derive(Debug)]
pub enum Exec {
    /// A result for the model.
    Done { content: String, is_error: bool },
    /// Wait for a human (the result comes from their answer).
    Pause(Box<Pending>),
    /// A result, then the run stops (iteration limit).
    Stop { content: String, reason: String },
}

fn ok(v: Value) -> Exec {
    Exec::Done {
        content: v.to_string(),
        is_error: false,
    }
}

pub fn error_json(code: &str, message: impl std::fmt::Display) -> String {
    json!({ "error": { "code": code, "message": message.to_string() } }).to_string()
}

fn err(code: &str, message: impl std::fmt::Display) -> Exec {
    Exec::Done {
        content: error_json(code, message),
        is_error: true,
    }
}

/// Checks `input` against one of our (flat) tool schemas: required keys,
/// no unknown keys, and the JSON type of each property.
pub fn validate(schema: &Value, input: &Value) -> Result<(), String> {
    let Some(obj) = input.as_object() else {
        return Err("the input must be a JSON object".into());
    };
    let props = schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for r in schema["required"].as_array().into_iter().flatten() {
        let r = r.as_str().unwrap_or_default();
        if !obj.contains_key(r) {
            return Err(format!("`{r}` is required"));
        }
    }
    for (k, v) in obj {
        let Some(p) = props.get(k) else {
            return Err(format!("unknown field `{k}`"));
        };
        let ty = p["type"].as_str().unwrap_or("any");
        let fits = match ty {
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "boolean" => v.is_boolean(),
            "array" => v.is_array(),
            "object" => v.is_object(),
            _ => true,
        };
        if !fits {
            return Err(format!("`{k}` must be a {ty}"));
        }
        if let (Some(allowed), Some(s)) = (p["enum"].as_array(), v.as_str())
            && !allowed.iter().any(|a| a == s)
        {
            return Err(format!(
                "`{k}` must be one of {}",
                Value::Array(allowed.clone())
            ));
        }
        if let (Some(max), Some(a)) = (p["maxItems"].as_u64(), v.as_array())
            && a.len() as u64 > max
        {
            return Err(format!("`{k}` takes at most {max} items"));
        }
        if let (Some(max), Some(n)) = (p["maximum"].as_u64(), v.as_u64())
            && n > max
        {
            return Err(format!("`{k}` must be at most {max}"));
        }
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// `**/*.rs`-style glob → anchored regex.
fn glob_regex(glob: &str) -> Result<Regex, String> {
    let mut re = String::from("^");
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                re.push_str(".*");
                i += 1;
                if chars.get(i + 1) == Some(&'/') {
                    i += 1;
                }
            }
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    Regex::new(&re).map_err(|e| format!("bad glob: {e}"))
}

/// Text files under `root`, relative paths sorted, skipping build output and
/// git internals, never following symlinks.
fn files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            !e.file_name()
                .to_str()
                .is_some_and(|n| SKIP_DIRS.contains(&n))
        })
        .flatten()
    {
        if e.file_type().is_file()
            && let Ok(rel) = e.path().strip_prefix(root)
            && let Some(rel) = rel.to_str()
        {
            out.push((rel.to_string(), e.path().to_path_buf()));
        }
    }
    out
}

fn read_text(path: &Path) -> Option<String> {
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_file() || m.len() > 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The schema files in a checkout: (relative path, type id).
fn schema_files(root: &Path) -> Vec<(String, String)> {
    files(root)
        .into_iter()
        .filter(|(rel, _)| {
            rel.ends_with(".toml")
                && (rel.starts_with("schemas/")
                    || (rel.starts_with("modules/") && rel.contains("/schemas/")))
        })
        .filter_map(|(rel, path)| {
            let t: toml::Table = toml::from_str(&read_text(&path)?).ok()?;
            Some((rel, t.get("id")?.as_str()?.to_string()))
        })
        .collect()
}

/// One agent session's view of a change request while tools run.
pub struct Session<'a> {
    pub b: &'a Builder,
    pub agent: &'a AgentService,
    pub cr: String,
    /// The change request's state, kept in step with our own transitions.
    pub status: String,
    pub iterations: u32,
    pub questions: u32,
    /// The failing steps of the last gate run, for the iteration-limit summary.
    pub last_failures: Vec<String>,
    /// The plugin conversion this change request carries out (E16c-12):
    /// the scaffold's licence and origin, and what `plugin_source` reads
    /// when it's source-informed.
    pub conversion: Option<std::sync::Arc<crate::conversion::Conversion>>,
}

impl Session<'_> {
    /// Whether the agent may read the plugin's code.
    pub fn source_informed(&self) -> bool {
        self.conversion
            .as_ref()
            .is_some_and(|c| c.source_informed())
    }

    fn worktree(&self) -> anyhow::Result<crate::worktree::CrWorktree> {
        Ok(SiteRepo::open(&self.b.site)?.worktree(&self.cr)?)
    }

    /// Where reads go: the worktree once there is one, else `main`.
    fn root(&self) -> PathBuf {
        match self.worktree() {
            Ok(wt) => wt.path,
            Err(_) => self.b.site.clone(),
        }
    }

    /// Runs one tool call.
    pub async fn exec(&mut self, name: &str, input: &Value) -> Exec {
        let Some(def) = definitions_for(self.source_informed())
            .into_iter()
            .find(|d| d.name == name)
        else {
            return err("UNKNOWN_TOOL", format!("there is no tool `{name}`"));
        };
        if !input.is_object() {
            return err(
                "INVALID_JSON",
                "the tool input wasn't a JSON object (it may have been cut off); send the call again",
            );
        }
        if let Err(e) = validate(&def.input_schema, input) {
            return err("INVALID_INPUT", e);
        }
        let implementing = self.status == cr_state::IMPLEMENTING;
        if IMPLEMENT_TOOLS.contains(&name) && !implementing {
            return err(
                "NOT_YET",
                "this tool is available once the plan is approved; submit the plan with plan_submit",
            );
        }
        if name == PLAN_SUBMIT && self.status != cr_state::INTAKE {
            return err("NOT_NOW", "the plan has already been approved");
        }
        let result = match name {
            REPO_READ => self.repo_read(input),
            REPO_SEARCH => self.repo_search(input),
            REPO_SYMBOLS => self.repo_symbols(input),
            REGISTRY_LOOKUP => self.registry_lookup(input),
            SCHEMA_DESCRIBE => self.schema_describe(input).await,
            CONTENT_SAMPLE => self.content_sample(input),
            REPO_EDIT => self.repo_edit(input),
            SCHEMA_PROPOSE => self.schema_propose(input),
            CHECKS_RUN => return self.checks_run().await,
            BUILD_RUN => return self.build_run(input).await,
            PREVIEW_BUILD => self.preview_build().await,
            PREVIEW_REQUEST => return self.preview_request(input).await,
            USER_ASK => return self.user_ask(input),
            PLAN_SUBMIT => return self.plan_submit(input).await,
            CR_SUBMIT => return self.cr_submit(input).await,
            LOGS_QUERY => self.logs_query(input).await,
            JOBS_INSPECT => self.jobs_inspect(input).await,
            EMAIL_DELIVERIES => self.email_deliveries(input).await,
            HEALTH_REPORT => self.health_report().await,
            PERF_RUN => return self.perf_run().await,
            DEPS_ADD => self.deps_add(input).await,
            PLUGIN_SOURCE => self.plugin_source(input),
            BROWSER_SCREENSHOT => {
                return err(
                    "UNAVAILABLE",
                    "there's no browser in this sandbox; use preview_request for the page's HTML and perf_run for its accessibility checks",
                );
            }
            _ => unreachable!("every defined tool is handled"),
        };
        match result {
            Ok(v) => ok(v),
            Err(e) => err("FAILED", format!("{e:#}")),
        }
    }

    /// `plugin_source`: the plugin's files, or one file's text.
    fn plugin_source(&self, input: &Value) -> anyhow::Result<Value> {
        let conv = self
            .conversion
            .as_ref()
            .filter(|c| c.source_informed())
            .ok_or_else(|| {
                anyhow::anyhow!("this change request doesn't convert a plugin from its source")
            })?;
        let plugin = cms_plugconv::archive::read(&conv.bytes)?;
        match input["path"].as_str() {
            None => Ok(json!({
                "files": plugin.files.iter().map(|(p, t)| json!({ "path": p, "bytes": t.len() })).collect::<Vec<_>>(),
                "other": plugin.other,
            })),
            Some(path) => {
                let text = plugin
                    .files
                    .get(path)
                    .ok_or_else(|| anyhow::anyhow!("the plugin has no readable file {path}"))?;
                Ok(json!({ "path": path, "text": text, "lines": text.lines().count() }))
            }
        }
    }

    fn repo_read(&self, input: &Value) -> anyhow::Result<Value> {
        let rel = input["path"].as_str().unwrap_or_default();
        let root = self.root();
        let path = policy::resolve(&root, rel, Access::Read)?;
        let meta =
            std::fs::metadata(&path).map_err(|_| anyhow::anyhow!("“{rel}” doesn't exist"))?;
        if meta.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(&path)?
                .flatten()
                .filter(|e| {
                    !e.file_name()
                        .to_str()
                        .is_some_and(|n| SKIP_DIRS.contains(&n))
                })
                .map(|e| {
                    let dir = e.file_type().is_ok_and(|t| t.is_dir());
                    format!(
                        "{}{}",
                        e.file_name().to_string_lossy(),
                        if dir { "/" } else { "" }
                    )
                })
                .collect();
            names.sort();
            return Ok(json!({ "entries": names }));
        }
        let text = read_text(&path)
            .ok_or_else(|| anyhow::anyhow!("“{rel}” isn't a text file of at most 1 MiB"))?;
        let lines: Vec<&str> = text.lines().collect();
        let start = input["start_line"].as_u64().unwrap_or(1).max(1) as usize;
        let end = input["end_line"]
            .as_u64()
            .map(|e| e as usize)
            .unwrap_or(start + 399)
            .min(lines.len())
            .min(start + 1999);
        let content = if start > lines.len() {
            String::new()
        } else {
            lines[start - 1..end].join("\n")
        };
        Ok(json!({
            "path": rel,
            "content": content,
            "start_line": start,
            "end_line": end,
            "lines": lines.len(),
            "truncated": start > 1 || end < lines.len(),
            "sha": sha256(text.as_bytes()),
        }))
    }

    fn repo_search(&self, input: &Value) -> anyhow::Result<Value> {
        let re = Regex::new(input["pattern"].as_str().unwrap_or_default())
            .map_err(|e| anyhow::anyhow!("bad regex: {e}"))?;
        let glob = input["glob"]
            .as_str()
            .map(glob_regex)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let max = input["max_results"].as_u64().unwrap_or(100).min(200) as usize;
        let mut matches = Vec::new();
        let mut truncated = false;
        'files: for (rel, path) in files(&self.root()) {
            if glob.as_ref().is_some_and(|g| !g.is_match(&rel)) {
                continue;
            }
            let Some(text) = read_text(&path) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    if matches.len() == max {
                        truncated = true;
                        break 'files;
                    }
                    let text: String = line.chars().take(300).collect();
                    matches.push(json!({ "path": rel, "line": i + 1, "text": text }));
                }
            }
        }
        Ok(json!({ "matches": matches, "truncated": truncated }))
    }

    fn repo_symbols(&self, input: &Value) -> anyhow::Result<Value> {
        let query = input["query"].as_str().unwrap_or_default().to_lowercase();
        let kind = input["kind"].as_str();
        let under = input["path"].as_str().unwrap_or("");
        let item = Regex::new(
            r"^\s*(?:pub(?:\([a-z]+\))?\s+)?(fn|struct|enum|trait|mod|const|type)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )?;
        let contract = Regex::new(r#"#\[cms::(command|query|on|job)\("([^"]+)""#)?;
        let mut out = Vec::new();
        let root = self.root();
        for (rel, path) in files(&root) {
            if !rel.starts_with(under) {
                continue;
            }
            let mut push = |name: &str, k: &str, line: usize, sig: &str| {
                if name.to_lowercase().contains(&query) && kind.is_none_or(|w| w == k) {
                    out.push(json!({ "name": name, "kind": k, "path": rel, "line": line, "signature": sig.trim() }));
                }
            };
            if rel.ends_with(".rs") {
                let Some(text) = read_text(&path) else {
                    continue;
                };
                for (i, l) in text.lines().enumerate() {
                    if let Some(c) = item.captures(l) {
                        push(&c[2], &c[1], i + 1, l);
                    }
                    if let Some(c) = contract.captures(l) {
                        push(&c[2], "contract", i + 1, l);
                    }
                }
            } else if rel.ends_with(".jinja") && rel.contains("/sections/") {
                let name = Path::new(&rel)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                push(&name, "section", 1, &rel.clone());
            }
        }
        for (rel, id) in schema_files(&root) {
            if rel.starts_with(under)
                && id.to_lowercase().contains(&query)
                && kind.is_none_or(|k| k == "object_type")
            {
                out.push(json!({ "name": id, "kind": "object_type", "path": rel, "line": 1, "signature": "" }));
            }
        }
        out.truncate(200);
        Ok(json!({ "symbols": out }))
    }

    fn registry_lookup(&self, input: &Value) -> anyhow::Result<Value> {
        let root = self.root();
        let mut entries = Vec::new();
        for m in checks::discover_modules(&root)? {
            let text =
                std::fs::read_to_string(root.join("modules").join(&m.dir).join("module.toml"))?;
            let manifest = cms_core::extension::Manifest::parse(&text)
                .map_err(|e| anyhow::anyhow!("{}: {e}", m.id))?;
            let mut add = |kind: &str, name: &str, detail: Value| {
                entries.push(
                    json!({ "kind": kind, "name": name, "module": manifest.id, "detail": detail }),
                );
            };
            for t in &manifest.provides.object_types {
                add("type", t, Value::Null);
            }
            for c in &manifest.provides.commands {
                add("command", c, json!(manifest.commands.get(c)));
            }
            for q in &manifest.provides.queries {
                add("query", q, json!(manifest.queries.get(q)));
            }
            for e in &manifest.provides.events {
                add("event", e, Value::Null);
            }
            for e in &manifest.subscribes.events {
                add("subscription", e, Value::Null);
            }
            for j in manifest.jobs.keys() {
                add("job", j, Value::Null);
            }
            entries.push(
                json!({ "kind": "module", "name": manifest.id, "module": manifest.id,
                "detail": { "version": manifest.version, "capabilities": manifest.capabilities } }),
            );
        }
        let name = input["name"].as_str();
        let prefix = input["prefix"].as_str();
        let kind = input["kind"].as_str();
        entries.retain(|e| {
            let n = e["name"].as_str().unwrap_or_default();
            name.is_none_or(|x| x == n)
                && prefix.is_none_or(|p| n.starts_with(p))
                && kind.is_none_or(|k| e["kind"] == k)
        });
        Ok(json!({ "entries": entries }))
    }

    async fn schema_describe(&self, input: &Value) -> anyhow::Result<Value> {
        let id = input["type_id"].as_str().unwrap_or_default();
        let types = db::load_types(&self.b.core_schemas, &self.root())?;
        let ty = types
            .all()
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| anyhow::anyhow!("there is no object type `{id}`"))?;
        // Production metadata only: the applied version, never rows.
        let applied: Option<i32> =
            sqlx::query_scalar("SELECT version FROM object_types WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.b.pool)
                .await?;
        let rows: Option<i64> = if ty.is_taxonomy() {
            None
        } else {
            sqlx::query_scalar(
                "SELECT GREATEST(reltuples, 0)::bigint FROM pg_class WHERE oid = to_regclass($1)",
            )
            .bind(ty.table())
            .fetch_optional(&self.b.pool)
            .await?
        };
        Ok(json!({
            "schema": serde_json::to_value(ty.as_ref())?,
            "git_version": ty.version,
            "applied_version": applied,
            "drift": applied.is_some_and(|a| a as u32 != ty.version),
            "row_count_estimate": rows,
        }))
    }

    fn content_sample(&self, input: &Value) -> anyhow::Result<Value> {
        if input["source"].as_str() == Some("masked") {
            anyhow::bail!("masked samples of real content aren't available yet; use synthetic");
        }
        let id = input["type_id"].as_str().unwrap_or_default();
        let n = input["n"].as_u64().unwrap_or(5).min(20) as usize;
        let types = db::load_types(&self.b.core_schemas, &self.root())?;
        let ty = types
            .content(id)
            .ok_or_else(|| anyhow::anyhow!("there is no content type `{id}`"))?;
        // Made-up ids for every type, so references have something to point at.
        let created: BTreeMap<String, Vec<Uuid>> = types
            .all()
            .iter()
            .map(|t| (t.id.clone(), (0..3).map(|_| Uuid::nil()).collect()))
            .collect();
        let pii: Vec<&String> = ty
            .fields
            .iter()
            .filter(|(_, f)| f.pii())
            .map(|(k, _)| k)
            .collect();
        let mut rows = Vec::new();
        for i in 0..n {
            let mut row = cms_core::synthetic::row(ty, i, Uuid::nil(), &created)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            for k in &pii {
                row.remove(k.as_str());
            }
            rows.push(Value::Object(row));
        }
        Ok(json!({ "rows": rows, "source": "synthetic", "omitted_pii_fields": pii }))
    }

    fn repo_edit(&self, input: &Value) -> anyhow::Result<Value> {
        let rel = input["path"].as_str().unwrap_or_default();
        let wt = self.worktree()?;
        let given = [
            input.get("content").is_some(),
            input.get("edits").is_some(),
            input.get("delete").is_some(),
        ]
        .iter()
        .filter(|x| **x)
        .count();
        anyhow::ensure!(
            given == 1,
            "give exactly one of `content`, `edits` or `delete`"
        );
        let before = wt.read(rel).ok();
        if input["delete"].as_bool() == Some(true) {
            wt.delete(rel)?;
            return Ok(json!({ "path": rel, "deleted": true }));
        }
        if let Some(content) = input["content"].as_str() {
            wt.write(rel, content)?;
        } else {
            let edits: Vec<Edit> = serde_json::from_value(input["edits"].clone())?;
            anyhow::ensure!(!edits.is_empty(), "`edits` is empty");
            wt.edit(rel, &edits)?;
        }
        let after = wt.read(rel)?;
        let (old_lines, new_lines) = (
            before.as_deref().map(|b| b.lines().count()).unwrap_or(0),
            after.lines().count(),
        );
        Ok(json!({
            "path": rel,
            "created": before.is_none(),
            "lines": new_lines,
            "line_delta": new_lines as i64 - old_lines as i64,
            "sha": sha256(after.as_bytes()),
        }))
    }

    fn schema_propose(&self, input: &Value) -> anyhow::Result<Value> {
        let id = input["type_id"].as_str().unwrap_or_default();
        let text = input["toml"].as_str().unwrap_or_default();
        let ty = match cms_schema::load::parse(&format!("{id}.toml"), text) {
            Ok(t) => t,
            Err(errors) => {
                let errors: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                return Ok(
                    json!({ "valid": false, "errors": errors, "classification": "rejected", "written": false }),
                );
            }
        };
        anyhow::ensure!(ty.id == id, "the TOML's id is `{}`, not `{id}`", ty.id);
        let wt = self.worktree()?;
        let main = db::load_types(&self.b.core_schemas, &self.b.site)?;
        let (classification, steps, errors): (String, Vec<String>, Vec<String>) =
            match main.all().iter().find(|t| t.id == id) {
                None => ("create".into(), Vec::new(), Vec::new()),
                Some(old) => match cms_schema::diff::diff(old, &ty) {
                    Err(e) => ("rejected".into(), Vec::new(), vec![e.to_string()]),
                    Ok(m) => {
                        let rejected: Vec<String> = m
                            .rejected()
                            .iter()
                            .map(|c| {
                                format!("{}: {}", c.what, c.reason.clone().unwrap_or_default())
                            })
                            .collect();
                        if rejected.is_empty() {
                            (
                                m.class.to_string(),
                                m.steps().iter().map(|s| s.sql().to_string()).collect(),
                                Vec::new(),
                            )
                        } else {
                            ("rejected".into(), Vec::new(), rejected)
                        }
                    }
                },
            };
        let written = if classification == "rejected" {
            None
        } else {
            // A new type goes next to the module that owns its namespace.
            let ns = id.split('.').next().unwrap_or_default();
            let rel = schema_files(&wt.path)
                .into_iter()
                .find(|(_, tid)| tid == id)
                .map(|(rel, _)| rel)
                .unwrap_or_else(|| {
                    if wt
                        .path
                        .join("modules")
                        .join(ns)
                        .join("module.toml")
                        .is_file()
                    {
                        format!("modules/{ns}/schemas/{id}.toml")
                    } else {
                        format!("schemas/{id}.toml")
                    }
                });
            wt.write(&rel, text)?;
            Some(rel)
        };
        let site_types = if written.is_some() {
            self.refresh_generated()
        } else {
            Vec::new()
        };
        Ok(json!({
            "valid": errors.is_empty(),
            "errors": errors,
            "classification": classification,
            "steps": steps,
            "written": written,
            "regenerated": site_types,
        }))
    }

    /// Counts a build-fix iteration, or stops the run at the cap.
    fn iteration(&mut self) -> Option<Exec> {
        let max = self.agent.config.max_iterations;
        if self.iterations >= max {
            let summary = format!(
                "iteration_limit: {max} build/check runs used without a green, submitted change. Still failing: {}",
                if self.last_failures.is_empty() {
                    "nothing recorded".to_string()
                } else {
                    self.last_failures.join("; ")
                }
            );
            return Some(Exec::Stop {
                content: error_json("ITERATION_LIMIT", &summary),
                reason: summary,
            });
        }
        self.iterations += 1;
        None
    }

    fn remember(&mut self, report: &ChecksReport) {
        self.last_failures = report
            .failed_steps()
            .map(|s| match &s.module {
                Some(m) => format!("{} ({m}): {}", s.name, s.summary),
                None => format!("{}: {}", s.name, s.summary),
            })
            .collect();
    }

    async fn gate(&mut self) -> Result<ChecksReport, Exec> {
        if let Some(stop) = self.iteration() {
            return Err(stop);
        }
        self.refresh_generated();
        match self.b.run_checks(&self.cr).await {
            Ok(r) => {
                self.remember(&r);
                if !r.ok {
                    tracing::warn!(change_request = %self.cr, failed = ?self.last_failures, "checks red");
                }
                Ok(r)
            }
            Err(e) => Err(err("SANDBOX", format!("{e:#}"))),
        }
    }

    async fn checks_run(&mut self) -> Exec {
        match self.gate().await {
            Ok(r) => Exec::Done {
                is_error: !r.ok,
                content: report_for_model(&r).to_string(),
            },
            Err(e) => e,
        }
    }

    /// `deps_add` (E12-14): adds an allow-listed crate the mirror serves to a
    /// module's Cargo.toml (a builder-owned file); anything else is refused
    /// with the reason, and a crate off the allow-list becomes a request an
    /// admin can approve. Never edits the allow-list itself.
    async fn deps_add(&self, input: &Value) -> anyhow::Result<Value> {
        let name = input["crate"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let req = input["version"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        let reason = input["reason"].as_str().unwrap_or_default().trim();
        anyhow::ensure!(
            crate::mirror::valid_crate_name(&name),
            "“{name}” isn't a crate name"
        );
        anyhow::ensure!(!reason.is_empty(), "say why the module needs it");
        let features: Vec<String> = input["features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect();
        anyhow::ensure!(
            features.iter().all(|f| !f.is_empty()
                && f.len() <= 64
                && f.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/'))),
            "a feature name isn't valid"
        );
        let Some(mirror) = &self.b.checks.mirror else {
            anyhow::bail!("this builder has no crate mirror, so no crate can be added");
        };
        let allowed = crate::mirror::allow_list(&self.b.pool).await?;
        if !allowed.contains(&name) {
            sqlx::query(
                "INSERT INTO crate_requests (name, change_request, version, reason) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (name, change_request) DO UPDATE SET version = EXCLUDED.version,
                   reason = EXCLUDED.reason, requested_at = now()",
            )
            .bind(&name)
            .bind(&self.cr)
            .bind(&req)
            .bind(reason)
            .execute(&self.b.pool)
            .await?;
            return Ok(json!({
                "status": "denied",
                "in_mirror": false,
                "reason": format!(
                    "{name} isn't on the site's crate allow-list. The site owner has been asked to approve it on this change's card; until they do (and the mirror syncs, which can take a day), do without it."
                ),
            }));
        }
        let state = crate::mirror::MirrorState::load(&mirror.dir)?.unwrap_or_default();
        let versions = state.crates.get(&name).cloned().unwrap_or_default();
        let matching: Vec<(&String, &crate::mirror::VersionState)> = versions
            .iter()
            .filter(|(v, _)| crate::mirror::satisfies(&req, v))
            .collect();
        let newest = crate::mirror::newest(
            matching
                .iter()
                .filter(|(_, s)| s.availability == crate::mirror::Availability::Available)
                .map(|(v, _)| v.as_str()),
        );
        let available = newest.and_then(|v| versions.get_key_value(v));
        let Some((version, vstate)) = available else {
            let why: Vec<Value> = matching
                .iter()
                .map(|(v, s)| json!({ "version": v, "availability": s.availability }))
                .collect();
            return Ok(json!({
                "status": "denied",
                "in_mirror": false,
                "reason": format!("no version of {name} matching {req} is in the mirror yet"),
                "versions": why,
            }));
        };
        // Which module's Cargo.toml.
        let wt = self.worktree()?;
        let modules = checks::discover_modules(&wt.path)?;
        let module = match input["module"].as_str() {
            Some(id) => modules
                .iter()
                .find(|m| m.id == id)
                .ok_or_else(|| anyhow::anyhow!("there is no module `{id}`"))?,
            None if modules.len() == 1 => &modules[0],
            None => anyhow::bail!(
                "say which module: {}",
                modules
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let rel = format!("modules/{}/Cargo.toml", module.dir);
        let mut cargo: toml::Table = toml::from_str(&wt.read(&rel)?)?;
        let deps = cargo
            .entry("dependencies")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("{rel} has no [dependencies] table"))?;
        anyhow::ensure!(
            !deps.contains_key(&name),
            "{} already depends on {name}",
            module.id
        );
        let mut spec = toml::Table::new();
        spec.insert("version".into(), toml::Value::String(req.clone()));
        if !features.is_empty() {
            spec.insert(
                "features".into(),
                toml::Value::Array(features.iter().cloned().map(toml::Value::String).collect()),
            );
        }
        deps.insert(name.clone(), toml::Value::Table(spec));
        wt.write_generated(&rel, &toml::to_string(&cargo)?)?;
        Ok(json!({
            "status": "added",
            "in_mirror": true,
            "module": module.id,
            "requirement": req,
            "resolves_to": version,
            "notices": vstate.notices,
            "needs_approval": format!("new crate: {name} {req} (shown on the review for the owner to approve)"),
        }))
    }

    /// `perf_run`: the gate's perf and a11y steps on demand.
    async fn perf_run(&mut self) -> Exec {
        let (Some(budget), Some(th)) = (&self.b.checks.perf, &self.b.checks.test_host) else {
            return err(
                "UNAVAILABLE",
                "this builder has no perf budget configured (it needs the sandbox's test database)",
            );
        };
        let built = self.build_run(&json!({})).await;
        if let Exec::Done { is_error: true, .. } | Exec::Stop { .. } = built {
            return built;
        }
        let wt = match self.worktree() {
            Ok(w) => w,
            Err(e) => return err("FAILED", e),
        };
        let steps = checks::perf_step(
            self.b.backend.as_ref(),
            &self.cr,
            &wt.path,
            th,
            budget,
            self.b.checks.step_timeout,
        )
        .await;
        let failed = steps.iter().any(|s| s.status == StepStatus::Failed);
        Exec::Done {
            content: json!({ "ok": !failed, "steps": steps.iter().map(step_for_model).collect::<Vec<_>>() })
                .to_string(),
            is_error: failed,
        }
    }

    async fn build_run(&mut self, input: &Value) -> Exec {
        if let Some(stop) = self.iteration() {
            return stop;
        }
        let wt = match self.worktree() {
            Ok(w) => w,
            Err(e) => return err("FAILED", e),
        };
        self.refresh_generated();
        let wanted: Option<Vec<String>> = input["modules"].as_array().map(|a| {
            a.iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect()
        });
        let modules = match checks::discover_modules(&wt.path) {
            Ok(m) => m,
            Err(e) => return err("FAILED", format!("{e:#}")),
        };
        let paths = self.b.backend.job_paths(&self.cr);
        let mut results = Vec::new();
        let mut all_ok = true;
        for m in modules
            .iter()
            .filter(|m| wanted.as_ref().is_none_or(|w| w.contains(&m.id)))
        {
            let job = SandboxJob {
                change_request: self.cr.clone(),
                program: Program::Cargo,
                args: [
                    "build",
                    "--offline",
                    "--release",
                    "--target",
                    "wasm32-wasip2",
                    "-p",
                    &m.package,
                    "--message-format=json",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
                env: Vec::new(),
                timeout: self.b.checks.step_timeout,
                needs_database: false,
            };
            match self.b.backend.run(&job, &wt.path).await {
                Ok(out) => {
                    all_ok &= out.success;
                    let diags: Vec<_> = checks::cargo_diagnostics(&out.stdout, &paths.work)
                        .into_iter()
                        .filter(|d| d.level == "error" || d.level == "warning")
                        .take(20)
                        .collect();
                    results.push(json!({ "module": m.id, "ok": out.success, "diagnostics": diags, "elapsed_ms": out.elapsed_ms }));
                }
                Err(e) => {
                    all_ok = false;
                    results.push(json!({ "module": m.id, "ok": false, "error": e.to_string() }));
                }
            }
        }
        if results.is_empty() {
            return err("FAILED", "no matching modules to build");
        }
        Exec::Done {
            content: json!({ "ok": all_ok, "modules": results }).to_string(),
            is_error: !all_ok,
        }
    }

    async fn preview_build(&self) -> anyhow::Result<Value> {
        self.b.preview(&self.cr).await?;
        Ok(json!({ "url": format!("/preview/{}/", self.cr), "data": "synthetic" }))
    }

    async fn preview_request(&self, input: &Value) -> Exec {
        let Some(probe) = &self.agent.preview else {
            return err(
                "PREVIEW_UNAVAILABLE",
                "preview requests aren't available on this builder; rely on the test-host scenarios",
            );
        };
        match probe
            .request(
                &self.cr,
                input["method"].as_str().unwrap_or("GET"),
                input["path"].as_str().unwrap_or("/"),
                input.get("body").cloned(),
            )
            .await
        {
            Ok(v) => ok(json!({ "untrusted": true, "response": v })),
            Err(e) => err("FAILED", e),
        }
    }

    fn user_ask(&mut self, input: &Value) -> Exec {
        let questions = input["questions"].as_array().cloned().unwrap_or_default();
        let max = self.agent.config.max_questions;
        if self.questions + questions.len() as u32 > max {
            return err(
                "QUESTION_LIMIT",
                format!(
                    "you may ask {max} questions in total and have asked {}; decide yourself and note the assumption in the plan",
                    self.questions
                ),
            );
        }
        self.questions += questions.len() as u32;
        Exec::Pause(Box::new(Pending {
            kind: "questions".into(),
            tool_use_id: None,
            prompt: json!({ "questions": questions }),
            answer: None,
        }))
    }

    /// Regenerates `site-types/` from the worktree's schemas, so what the
    /// sandbox builds and what is committed match the schemas. A schema that
    /// doesn't load leaves it as it was; the migration dry-run reports it.
    fn refresh_generated(&self) -> Vec<String> {
        let result = self.worktree().and_then(|wt| {
            crate::scaffold::regenerate_site_types(
                &wt,
                &self.b.core_schemas,
                &self.agent.config.sdk_path,
                false,
            )
        });
        match result {
            Ok(changed) => changed,
            Err(e) => {
                tracing::warn!(change_request = %self.cr, "site-types not regenerated: {e:#}");
                Vec::new()
            }
        }
    }

    /// New modules and changes to existing ones: checked against `main`, and
    /// the capability diff becomes exactly what the builder will write.
    fn plan_modules(&self, plan: &mut Value) -> Result<(), String> {
        let modules = crate::scaffold::from_plan(plan)?;
        let changes = crate::scaffold::changes_from_plan(plan)?;
        if modules.is_empty() && changes.is_empty() {
            // Nothing gains a capability. The approval screen shows this list
            // as the capability diff: never show the agent's own text.
            let declared = plan["capability_diff"]
                .as_array()
                .is_some_and(|a| !a.is_empty());
            if declared {
                return Err(
                    "`capability_diff` must be empty: capabilities come only from new_modules and module_changes"
                        .into(),
                );
            }
            plan["capability_diff"] = json!([]);
            plan.as_object_mut().map(|o| o.remove("scaffold"));
            return Ok(());
        }
        crate::scaffold::validate(
            &modules,
            &changes,
            &self.b.site,
            &self.b.core_schemas,
            &self.cr,
        )?;
        let derived = crate::scaffold::capability_diff(&modules, &changes);
        let declared: Vec<String> = plan["capability_diff"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let new_caps: Vec<String> = modules
            .iter()
            .flat_map(|m| m.capabilities.iter().cloned())
            .chain(
                changes
                    .iter()
                    .flat_map(|c| c.add_capabilities.iter().cloned()),
            )
            .collect();
        if let Some(extra) = declared
            .iter()
            .find(|d| !derived.contains(d) && !new_caps.contains(d))
        {
            return Err(format!(
                "`capability_diff` lists “{extra}”, which neither new_modules nor module_changes adds"
            ));
        }
        plan["capability_diff"] = json!(derived);
        plan["scaffold"] = crate::scaffold::preview(
            &modules,
            &changes,
            &self.b.site,
            &self.cr,
            self.conversion.as_deref(),
        )?;
        Ok(())
    }

    async fn plan_submit(&mut self, input: &Value) -> Exec {
        let mut plan = input.clone();
        if let Err(e) = self.plan_modules(&mut plan) {
            return err("INVALID_PLAN", e);
        }
        let estimate = self
            .agent
            .estimate(input["compile_needed"].as_bool() == Some(true));
        plan["builder_estimate"] = estimate;
        let result: anyhow::Result<()> = async {
            let mut tx = self.b.pool.begin().await?;
            cr_state::transition(&mut tx, &self.cr, cr_state::PLANNED, None, json!({}))
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?;
            sqlx::query("UPDATE change_requests SET plan = $2 WHERE id = $1")
                .bind(&self.cr)
                .bind(&plan)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            return err("FAILED", format!("{e:#}"));
        }
        self.status = cr_state::PLANNED.into();
        Exec::Pause(Box::new(Pending {
            kind: "plan".into(),
            tool_use_id: None,
            prompt: plan,
            answer: None,
        }))
    }

    async fn transition(&mut self, to: &str, data: Value) -> anyhow::Result<()> {
        cr_state::transition_pool(&self.b.pool, &self.cr, to, None, data)
            .await
            .map_err(|e| anyhow::anyhow!(e.message))?;
        self.status = to.to_string();
        Ok(())
    }

    async fn cr_submit(&mut self, input: &Value) -> Exec {
        let summary = input["summary"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        if summary.is_empty() {
            return err("INVALID_INPUT", "`summary` is empty");
        }
        match self.submit(&summary, input).await {
            Ok(exec) => exec,
            Err(e) => {
                // Back to implementing so the agent can react.
                if self.status == cr_state::CHECKS {
                    let _ = self.transition(cr_state::IMPLEMENTING, json!({})).await;
                }
                err("FAILED", format!("{e:#}"))
            }
        }
    }

    async fn submit(&mut self, summary: &str, input: &Value) -> anyhow::Result<Exec> {
        let wt = self.worktree()?;
        self.refresh_generated();
        let sha = wt.commit(
            &format!("Change request {}: {summary}", self.cr),
            &agent_author(),
        )?;
        self.transition(cr_state::CHECKS, json!({ "sha": sha }))
            .await?;
        let report = match self.b.green_report(&self.cr, &sha).await? {
            Some(r) => r,
            None => match self.gate().await {
                Ok(r) => r,
                Err(exec) => {
                    self.transition(cr_state::IMPLEMENTING, json!({})).await?;
                    return Ok(exec);
                }
            },
        };
        if !report.ok {
            self.transition(cr_state::IMPLEMENTING, json!({ "checks": "red" }))
                .await?;
            return Ok(Exec::Done {
                content: json!({ "status": "checks_failed", "checks": report_for_model(&report) })
                    .to_string(),
                is_error: true,
            });
        }
        self.b.preview(&self.cr).await?;
        let (_, manifest) = release::build_artifact(&self.b.releases, &wt.path, &sha, &report)?;
        let base: String =
            sqlx::query_scalar("SELECT base_sha FROM builder_worktrees WHERE change_request = $1")
                .bind(&self.cr)
                .fetch_one(&self.b.pool)
                .await?;
        let review = crate::review::build(&wt, &base, &sha, &report, &manifest, Some(input))?;
        sqlx::query(
            "UPDATE change_requests SET commit_sha = $2, artifact_hash = $3, summary = $4,
                    review = $5, updated_at = now()
              WHERE id = $1",
        )
        .bind(&self.cr)
        .bind(&sha)
        .bind(manifest.artifact_hash())
        .bind(summary)
        .bind(&review)
        .execute(&self.b.pool)
        .await?;
        self.transition(cr_state::READY, json!({ "sha": sha }))
            .await?;
        Ok(Exec::Pause(Box::new(Pending {
            kind: "review".into(),
            tool_use_id: None,
            prompt: json!({ "summary": summary, "sha": sha }),
            answer: None,
        })))
    }
}

/// Who the agent's commits are by.
pub fn agent_author() -> Author {
    Author {
        name: "wordrust agent".into(),
        email: "agent@wordrust.invalid".into(),
    }
}

/// A checks report, trimmed for the model: every step, and for failed ones the
/// diagnostics (compiler errors in full, up to 10 per step).
pub fn report_for_model(r: &ChecksReport) -> Value {
    let steps: Vec<Value> = r.steps.iter().map(step_for_model).collect();
    json!({ "ok": r.ok, "sha": r.sha, "steps": steps })
}

/// One step of a checks report as the model sees it.
pub fn step_for_model(s: &StepReport) -> Value {
    // Its full report describes production data (E11-12).
    if s.name == crate::clone::STEP {
        return crate::clone::model_view(s);
    }
    let mut v =
        json!({ "name": s.name, "module": s.module, "status": s.status, "summary": s.summary });
    if s.status == StepStatus::Failed {
        let diags: Vec<Value> = s
            .diagnostics
            .iter()
            .take(10)
            .map(|d| json!({ "level": d.level, "message": d.message, "file": d.file, "line": d.line, "rendered": d.rendered }))
            .collect();
        v["diagnostics"] = Value::Array(diags);
        if s.diagnostics.is_empty() {
            v["log"] = json!(crate::sandbox::trim_output(&s.log, 4000));
        }
    }
    v
}

/// Validates the static parts of the tool set (used by tests and at startup).
pub fn check_definitions() -> Result<(), String> {
    let name_ok = Regex::new("^[a-zA-Z0-9_-]{1,64}$").expect("valid regex");
    let mut seen = std::collections::HashSet::new();
    for d in definitions() {
        if !name_ok.is_match(&d.name) {
            return Err(format!("tool name `{}` isn't [a-zA-Z0-9_-]", d.name));
        }
        if !seen.insert(d.name.clone()) {
            return Err(format!("duplicate tool `{}`", d.name));
        }
        if d.input_schema["type"] != "object"
            || !d.input_schema["properties"].is_object()
            || !d.input_schema["required"].is_array()
        {
            return Err(format!("`{}` needs an object schema", d.name));
        }
        if d.description.trim().is_empty() {
            return Err(format!("`{}` has no description", d.name));
        }
    }
    let all: Vec<&str> = READ_TOOLS
        .iter()
        .chain(IMPLEMENT_TOOLS)
        .chain(&[USER_ASK, PLAN_SUBMIT])
        .copied()
        .collect();
    if all.len() != seen.len() || all.iter().any(|n| !seen.contains(*n)) {
        return Err("the phase lists and the definitions disagree".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_source_informed_conversion_reads_the_plugin() {
        let names = |defs: Vec<ToolDef>| defs.into_iter().map(|d| d.name).collect::<Vec<_>>();
        assert_eq!(
            names(definitions_for(false)),
            names(definitions()),
            "other change requests keep the fixed list"
        );
        assert!(
            !names(definitions_for(false)).contains(&PLUGIN_SOURCE.to_string()),
            "spec-only never gets it"
        );
        assert_eq!(
            names(definitions_for(true)).last().map(String::as_str),
            Some(PLUGIN_SOURCE)
        );
    }

    #[test]
    fn definitions_are_well_formed() {
        check_definitions().unwrap();
        assert_eq!(definitions().len(), 22);
        for forbidden in [
            "shell",
            "bash",
            "exec",
            "approve",
            "deploy",
            "merge",
            "http",
            "secrets_read",
        ] {
            assert!(
                definitions().iter().all(|d| !d.name.contains(forbidden)),
                "no `{forbidden}` tool, by design"
            );
        }
    }

    #[test]
    fn validation() {
        let schema = &definitions()
            .into_iter()
            .find(|d| d.name == REPO_READ)
            .unwrap()
            .input_schema;
        assert!(validate(schema, &json!({"path": "a"})).is_ok());
        assert!(
            validate(schema, &json!({}))
                .unwrap_err()
                .contains("required")
        );
        assert!(
            validate(schema, &json!({"path": 1}))
                .unwrap_err()
                .contains("string")
        );
        assert!(
            validate(schema, &json!({"path": "a", "x": 1}))
                .unwrap_err()
                .contains("unknown")
        );
        assert!(validate(schema, &json!("{\"path\": \"a")).is_err());
        let ask = &definitions()
            .into_iter()
            .find(|d| d.name == USER_ASK)
            .unwrap()
            .input_schema;
        let four = json!({"questions": [{"id":"a","text":"?"},{"id":"b","text":"?"},{"id":"c","text":"?"},{"id":"d","text":"?"}]});
        assert!(validate(ask, &four).unwrap_err().contains("at most 3"));
    }

    #[test]
    fn globs() {
        let g = glob_regex("modules/**/*.rs").unwrap();
        assert!(g.is_match("modules/events/src/lib.rs"));
        assert!(!g.is_match("modules/events/Cargo.toml"));
        assert!(glob_regex("*.toml").unwrap().is_match("site.toml"));
        assert!(!glob_regex("*.toml").unwrap().is_match("schemas/x.toml"));
    }
}
