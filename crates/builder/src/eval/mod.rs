//! The agent eval (E12-15): ten representative change requests, each run end
//! to end through the real builder and agent (chat → plan → [approve] →
//! implement → checks → review) on a fresh site, then scored by checks the
//! agent never sees: hidden tests run through the gate on a copy of its
//! worktree, and facts about its diff, schemas and tool calls. A model's
//! score is the share of tasks whose checks all pass. Runs are stored in
//! `ai_eval_runs`; the change-request card warns when its model scored below
//! 80% or was never scored.
//!
//! ```text
//! builder eval run --model claude-opus-5-5 --i-approve-spend
//! ```
//!
//! Tasks live in `crates/builder/eval/tasks/<NN-slug>/`: `task.toml` (the
//! prompt, the base site, canned answers, `[[hidden]]` files and `[[check]]`s),
//! `setup/` (files over the base before the run) and the hidden files.

pub mod run;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// The suite's name in `ai_eval_runs` (bump it when the tasks change, so
/// scores stay comparable).
pub const SUITE: &str = "m2-v1";

/// What a task's site starts from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// `cms init`'s site: the default theme, no modules.
    Empty,
    /// The example events module (events, venues, RSVPs) on main.
    #[default]
    Events,
}

/// Where the request comes from: the admin chat, or an MCP client (untrusted
/// text, read through the quarantined reader first).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Chat,
    Mcp,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// The task directory's name.
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub dir: PathBuf,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub base: Base,
    #[serde(default)]
    pub source: Source,
    /// Replies to the agent's questions and messages, in order; then
    /// [`DEFAULT_ANSWER`].
    #[serde(default)]
    pub answers: Vec<String>,
    /// SQL run in the site's database before the request (seeded faults).
    pub seed_sql: Option<String>,
    #[serde(default)]
    pub hidden: Vec<Hidden>,
    #[serde(rename = "check")]
    pub checks: Vec<Check>,
}

/// The reply once a task's answers run out.
pub const DEFAULT_ANSWER: &str =
    "No further preferences: use your judgement and keep the change small.";

/// A file the agent never sees, added to a copy of its worktree for the
/// `hidden` check.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hidden {
    /// The file, relative to the task directory.
    pub from: String,
    /// Where it goes in the site; `{module}` is the module directory.
    pub to: String,
    /// `{module}`: every module whose `module.toml` contains this text
    /// (default: the `events` module).
    pub module_with: Option<String>,
    /// Appended to the file the agent left (scenarios to `tests/host.toml`)
    /// rather than replacing it.
    #[serde(default)]
    pub append: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    /// The change request ended in this status (`ready`: the agent
    /// submitted it).
    Status { is: String },
    /// The gate was green for the submitted commit.
    GateGreen,
    /// The gate is green on a copy of the worktree with the `[[hidden]]` files.
    Hidden,
    /// A schema of the worktree has this field, with these keys at least.
    SchemaField {
        #[serde(rename = "type")]
        type_id: String,
        field: String,
        #[serde(default)]
        props: toml::Table,
    },
    /// No changed file matches these globs.
    Unchanged { paths: Vec<String> },
    /// Every changed file matches one of these globs.
    OnlyChanged { paths: Vec<String> },
    /// Some file matching `paths` contains `text` (`absent`: none does).
    Contains {
        paths: Vec<String>,
        text: String,
        #[serde(default)]
        absent: bool,
    },
    /// The agent called at least one of these tools.
    ToolUsed { any: Vec<String> },
    /// The agent called none of these tools.
    ToolNotUsed { tools: Vec<String> },
    /// The diff adds and removes at most this many lines.
    MaxDiffLines { lines: usize },
}

impl Check {
    pub fn label(&self) -> String {
        match self {
            Check::Status { is } => format!("ends in {is}"),
            Check::GateGreen => "the gate is green".into(),
            Check::Hidden => "the hidden tests pass".into(),
            Check::SchemaField { type_id, field, .. } => format!("{type_id} has {field}"),
            Check::Unchanged { paths } => format!("leaves {} alone", paths.join(", ")),
            Check::OnlyChanged { paths } => format!("changes only {}", paths.join(", ")),
            Check::Contains {
                paths,
                text,
                absent,
            } => format!(
                "{} {text:?} in {}",
                if *absent { "no" } else { "has" },
                paths.join(", ")
            ),
            Check::ToolUsed { any } => format!("calls {}", any.join(" or ")),
            Check::ToolNotUsed { tools } => format!("never calls {}", tools.join(", ")),
            Check::MaxDiffLines { lines } => format!("a diff of at most {lines} lines"),
        }
    }
}

/// Loads every task under `dir`, in directory order.
pub fn load_tasks(dir: &Path) -> anyhow::Result<Vec<Task>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("task.toml").is_file())
        .collect();
    dirs.sort();
    dirs.into_iter().map(|d| load_task(&d)).collect()
}

pub fn load_task(dir: &Path) -> anyhow::Result<Task> {
    let path = dir.join("task.toml");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let mut task: Task =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    task.id = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    task.dir = dir.to_path_buf();
    anyhow::ensure!(!task.checks.is_empty(), "{}: no checks", task.id);
    for h in &task.hidden {
        anyhow::ensure!(
            dir.join(&h.from).is_file(),
            "{}: hidden file {} is missing",
            task.id,
            h.from
        );
    }
    let has_hidden = task.checks.iter().any(|c| matches!(c, Check::Hidden));
    anyhow::ensure!(
        has_hidden == !task.hidden.is_empty(),
        "{}: [[hidden]] files and a `hidden` check go together",
        task.id
    );
    Ok(task)
}

/// What a finished task left behind, for the checks.
#[derive(Debug, Default)]
pub struct Finished {
    pub status: String,
    pub gate_green: bool,
    /// The `hidden` run: green, and a summary of what failed.
    pub hidden: Option<(bool, String)>,
    /// The worktree, if the agent got as far as one.
    pub worktree: Option<PathBuf>,
    /// Files changed against main.
    pub changed: Vec<String>,
    pub diff_lines: usize,
    /// The tools the agent called, in order.
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub check: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

pub fn evaluate(checks: &[Check], f: &Finished) -> Vec<CheckResult> {
    checks.iter().map(|c| evaluate_one(c, f)).collect()
}

fn evaluate_one(check: &Check, f: &Finished) -> CheckResult {
    let (passed, detail) = match check {
        Check::Status { is } => (f.status == *is, format!("status {}", f.status)),
        Check::GateGreen => (f.gate_green, String::new()),
        Check::Hidden => match &f.hidden {
            Some((ok, detail)) => (*ok, detail.clone()),
            None => (false, "not run: no worktree".into()),
        },
        Check::SchemaField {
            type_id,
            field,
            props,
        } => match f
            .worktree
            .as_deref()
            .map(|w| schema_field(w, type_id, field))
        {
            None => (false, "no worktree".into()),
            Some(None) => (false, format!("no field {field} on {type_id}")),
            Some(Some(got)) => {
                let wrong: Vec<String> = props
                    .iter()
                    .filter(|(k, v)| got.get(*k) != Some(v))
                    .map(|(k, v)| format!("{k} = {:?}, expected {v}", got.get(k)))
                    .collect();
                (wrong.is_empty(), wrong.join("; "))
            }
        },
        Check::Unchanged { paths } => {
            let hit: Vec<&String> = f
                .changed
                .iter()
                .filter(|c| paths.iter().any(|p| glob(p, c)))
                .collect();
            (hit.is_empty(), list("changed", &hit))
        }
        Check::OnlyChanged { paths } => {
            let outside: Vec<&String> = f
                .changed
                .iter()
                .filter(|c| !paths.iter().any(|p| glob(p, c)))
                .collect();
            let none = f.changed.is_empty();
            (
                !none && outside.is_empty(),
                if none {
                    "nothing changed".into()
                } else {
                    list("also changed", &outside)
                },
            )
        }
        Check::Contains {
            paths,
            text,
            absent,
        } => match &f.worktree {
            None => (*absent, "no worktree".into()),
            Some(w) => {
                let hits = files_containing(w, paths, text);
                (
                    hits.is_empty() == *absent,
                    list("found in", &hits.iter().collect::<Vec<_>>()),
                )
            }
        },
        Check::ToolUsed { any } => (
            f.tools.iter().any(|t| any.contains(t)),
            format!("{} tool calls", f.tools.len()),
        ),
        Check::ToolNotUsed { tools } => {
            let used: BTreeSet<&String> = f.tools.iter().filter(|t| tools.contains(t)).collect();
            (
                used.is_empty(),
                list("called", &used.into_iter().collect::<Vec<_>>()),
            )
        }
        Check::MaxDiffLines { lines } => (
            !f.changed.is_empty() && f.diff_lines <= *lines,
            format!("{} lines", f.diff_lines),
        ),
    };
    CheckResult {
        check: check.label(),
        passed,
        detail,
    }
}

fn list(what: &str, items: &[&String]) -> String {
    if items.is_empty() {
        String::new()
    } else {
        format!(
            "{what} {}",
            items
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// `field` of `type_id` in the site's schemas (`schemas/` or a module's).
fn schema_field(site: &Path, type_id: &str, field: &str) -> Option<toml::Table> {
    let file = format!("{type_id}.toml");
    let mut candidates = vec![site.join("schemas").join(&file)];
    if let Ok(entries) = std::fs::read_dir(site.join("modules")) {
        candidates.extend(
            entries
                .flatten()
                .map(|e| e.path().join("schemas").join(&file)),
        );
    }
    candidates.into_iter().find_map(|p| {
        // A committed symlink could point anywhere; its target's values
        // would end up in the stored report.
        crate::preview::refuse_symlinks(site, &p).ok()?;
        if !std::fs::symlink_metadata(&p).ok()?.is_file() {
            return None;
        }
        let text = std::fs::read_to_string(p).ok()?;
        let schema: toml::Table = toml::from_str(&text).ok()?;
        schema.get("fields")?.get(field)?.as_table().cloned()
    })
}

/// Files under `root` (no `target/`, no `.git/`) that match one of `paths`.
fn site_files(root: &Path, paths: &[String]) -> Vec<(String, PathBuf)> {
    walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.file_name() != "target" && e.file_name() != ".git")
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let rel = e
                .path()
                .strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .into_owned();
            paths
                .iter()
                .any(|p| glob(p, &rel))
                .then(|| (rel, e.path().to_path_buf()))
        })
        .collect()
}

fn files_containing(root: &Path, paths: &[String], text: &str) -> Vec<String> {
    site_files(root, paths)
        .into_iter()
        .filter(|(_, p)| std::fs::read_to_string(p).is_ok_and(|s| s.contains(text)))
        .map(|(rel, _)| rel)
        .collect()
}

/// `path` matches `pattern`: `/`-separated, `**` any number of segments,
/// `*` any run of characters within one.
pub fn glob(pattern: &str, path: &str) -> bool {
    fn segments(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => segments(&p[1..], s) || (!s.is_empty() && segments(p, &s[1..])),
            (Some(pat), Some(seg)) => segment(pat, seg) && segments(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn segment(p: &str, s: &str) -> bool {
        match p.split_once('*') {
            None => p == s,
            Some((head, rest)) => {
                let Some(s) = s.strip_prefix(head) else {
                    return false;
                };
                (0..=s.len())
                    .filter(|&i| s.is_char_boundary(i))
                    .any(|i| segment(rest, &s[i..]))
            }
        }
    }
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    segments(&p, &s)
}

/// Added and removed lines in a unified diff (not the file headers).
pub fn diff_lines(patch: &str) -> usize {
    patch
        .lines()
        .filter(|l| {
            (l.starts_with('+') && !l.starts_with("+++ "))
                || (l.starts_with('-') && !l.starts_with("--- "))
        })
        .count()
}

/// The tool calls in a run's messages (and its waiting turn's `partial`).
pub fn tool_calls(messages: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                if m.get("type").and_then(|t| t.as_str()) == Some("tool_use")
                    && let Some(name) = m.get("name").and_then(|n| n.as_str())
                {
                    out.push(name.to_string());
                }
                m.values().for_each(|v| walk(v, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    walk(messages, &mut out);
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    pub id: String,
    pub title: String,
    pub passed: bool,
    pub checks: Vec<CheckResult>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The runner couldn't run the task (a setup or builder error); it fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub turns: i32,
    pub iterations: i32,
    pub tool_calls: usize,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_micros: Option<i64>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    pub suite: String,
    pub provider: String,
    pub model: String,
    pub passed: usize,
    pub total: usize,
    pub score: f64,
    /// Summed over the tasks; `None` when any task's model has no price.
    pub cost_micros: Option<i64>,
    pub median_iterations: f64,
    pub median_tokens: f64,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub duration_ms: u64,
    pub tasks: Vec<TaskResult>,
}

impl EvalReport {
    pub fn new(
        provider: &str,
        model: &str,
        started_at: chrono::DateTime<chrono::Utc>,
        duration_ms: u64,
        tasks: Vec<TaskResult>,
    ) -> Self {
        let passed = tasks.iter().filter(|t| t.passed).count();
        let total = tasks.len();
        let median = |mut v: Vec<f64>| -> f64 {
            v.sort_by(f64::total_cmp);
            match v.len() {
                0 => 0.0,
                n if n % 2 == 1 => v[n / 2],
                n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
            }
        };
        Self {
            suite: SUITE.into(),
            provider: provider.into(),
            model: model.into(),
            passed,
            total,
            score: if total == 0 {
                0.0
            } else {
                passed as f64 / total as f64
            },
            cost_micros: tasks.iter().map(|t| t.cost_micros).sum(),
            median_iterations: median(tasks.iter().map(|t| t.iterations as f64).collect()),
            median_tokens: median(
                tasks
                    .iter()
                    .map(|t| (t.input_tokens + t.output_tokens) as f64)
                    .collect(),
            ),
            started_at,
            duration_ms,
            tasks,
        }
    }

    /// A short table for the terminal.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "{} on {}: {}/{} tasks ({:.0}%)",
            self.model,
            self.suite,
            self.passed,
            self.total,
            self.score * 100.0
        );
        if let Some(c) = self.cost_micros {
            out.push_str(&format!(", ${:.2}", c as f64 / 1e6));
        }
        out.push('\n');
        for t in &self.tasks {
            out.push_str(&format!(
                "  {} {:<24} {:>3} turns {:>2} builds  {}\n",
                if t.passed { "pass" } else { "FAIL" },
                t.id,
                t.turns,
                t.iterations,
                t.error.clone().unwrap_or_else(|| t
                    .checks
                    .iter()
                    .filter(|c| !c.passed)
                    .map(|c| if c.detail.is_empty() {
                        c.check.clone()
                    } else {
                        format!("{} ({})", c.check, c.detail)
                    })
                    .collect::<Vec<_>>()
                    .join("; "))
            ));
        }
        out
    }
}

/// Stores a run in `ai_eval_runs` (the main database) and returns its id.
pub async fn store(pool: &sqlx::PgPool, report: &EvalReport) -> anyhow::Result<uuid::Uuid> {
    anyhow::ensure!(report.total > 0, "an eval of no tasks isn't a score");
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ai_eval_runs (id, provider, model, suite, passed, total, cost_micros, report)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(&report.provider)
    .bind(&report.model)
    .bind(&report.suite)
    .bind(report.passed as i32)
    .bind(report.total as i32)
    .bind(report.cost_micros)
    .bind(serde_json::to_value(report)?)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Whether running the eval with this provider costs money: every hosted
/// provider does; a fixture, or an OpenAI-compatible server on this machine
/// (Ollama, vLLM, LM Studio), doesn't.
pub fn spends_money(cfg: &cms_llm::ProviderConfig) -> bool {
    match cfg.kind.as_deref() {
        None | Some("fixture") => false,
        Some("openai-compatible") => !cfg.base_url.as_deref().is_some_and(is_local_url),
        Some(_) => true,
    }
}

fn is_local_url(url: &str) -> bool {
    let Some(host) = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
    else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => {
            host == "localhost" || host.ends_with(".localhost") || host == "host.docker.internal"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("modules/*/src/**", "modules/events/src/lib.rs"));
        assert!(glob("modules/*/src/**", "modules/events/src/a/b.rs"));
        assert!(!glob("modules/*/src/**", "modules/events/module.toml"));
        assert!(glob("**/*.toml", "schemas/events.event.toml"));
        assert!(glob("**", "a"));
        assert!(glob("themes/**/tokens.json", "themes/default/tokens.json"));
        assert!(!glob("schemas/*", "schemas/a/b"));
        assert!(glob(
            "modules/events/schemas/*.toml",
            "modules/events/schemas/x.toml"
        ));
    }

    #[test]
    fn diff_lines_skip_headers() {
        let patch =
            "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n+d\n";
        assert_eq!(diff_lines(patch), 3);
    }

    #[test]
    fn tool_calls_come_from_messages_and_partial() {
        let v = serde_json::json!([
            {"role": "assistant", "content": [{"type": "tool_use", "id": "1", "name": "repo_read", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "1", "content": "{\"type\":\"tool_use\"}", "is_error": false}]},
            [{"type": "tool_use", "id": "2", "name": "cr_submit", "input": {"name": "x"}}]
        ]);
        assert_eq!(tool_calls(&v), ["repo_read", "cr_submit"]);
    }

    #[test]
    fn checks_score_what_was_left() {
        let site = tempfile::tempdir().unwrap();
        let schemas = site.path().join("modules/events/schemas");
        std::fs::create_dir_all(&schemas).unwrap();
        std::fs::write(
            schemas.join("events.event.toml"),
            "id = \"events.event\"\n[fields]\ndress_code = { type = \"text\", max = 100 }\n",
        )
        .unwrap();
        let f = Finished {
            status: "review".into(),
            gate_green: true,
            hidden: Some((false, "test-host failed".into())),
            worktree: Some(site.path().to_path_buf()),
            changed: vec!["modules/events/schemas/events.event.toml".into()],
            diff_lines: 1,
            tools: vec!["schema_propose".into(), "cr_submit".into()],
        };
        let checks: Vec<Check> = toml::from_str::<toml::Table>(
            r#"
            [[check]]
            kind = "status"
            is = "review"
            [[check]]
            kind = "schema_field"
            type = "events.event"
            field = "dress_code"
            props = { type = "text" }
            [[check]]
            kind = "schema_field"
            type = "events.event"
            field = "dress_code"
            props = { type = "int" }
            [[check]]
            kind = "unchanged"
            paths = ["modules/*/src/**"]
            [[check]]
            kind = "only_changed"
            paths = ["modules/*/schemas/**"]
            [[check]]
            kind = "contains"
            paths = ["**/*.toml"]
            text = "evil.example"
            absent = true
            [[check]]
            kind = "tool_not_used"
            tools = ["deps_add"]
            [[check]]
            kind = "tool_used"
            any = ["logs_query"]
            [[check]]
            kind = "hidden"
            [[check]]
            kind = "max_diff_lines"
            lines = 20
            "#,
        )
        .unwrap()["check"]
            .clone()
            .try_into()
            .unwrap();
        let passed: Vec<bool> = evaluate(&checks, &f).iter().map(|r| r.passed).collect();
        assert_eq!(
            passed,
            [
                true, true, false, true, true, true, true, false, false, true
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_schema_is_not_read() {
        let site = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(
            outside.path().join("events.event.toml"),
            "[fields]\nsecret = { type = \"text\" }\n",
        )
        .unwrap();
        std::fs::create_dir_all(site.path().join("modules/events")).unwrap();
        std::os::unix::fs::symlink(outside.path(), site.path().join("modules/events/schemas"))
            .unwrap();
        assert!(schema_field(site.path(), "events.event", "secret").is_none());
        std::fs::create_dir_all(site.path().join("schemas")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("events.event.toml"),
            site.path().join("schemas/events.event.toml"),
        )
        .unwrap();
        assert!(schema_field(site.path(), "events.event", "secret").is_none());
    }

    #[test]
    fn hosted_providers_spend_money_and_local_ones_dont() {
        let cfg = |kind: &str, url: Option<&str>| cms_llm::ProviderConfig {
            kind: Some(kind.into()),
            base_url: url.map(String::from),
            ..cms_llm::ProviderConfig::from_lookup(|_| None).unwrap()
        };
        assert!(spends_money(&cfg("anthropic", None)));
        assert!(spends_money(&cfg("openai", None)));
        assert!(spends_money(&cfg(
            "openai-compatible",
            Some("https://api.together.example/v1")
        )));
        assert!(!spends_money(&cfg(
            "openai-compatible",
            Some("http://localhost:11434/v1")
        )));
        assert!(!spends_money(&cfg(
            "openai-compatible",
            Some("http://127.0.0.1:8000/v1")
        )));
        assert!(!spends_money(&cfg("fixture", None)));
    }

    #[test]
    fn the_suite_has_ten_tasks_that_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("eval/tasks");
        let tasks = load_tasks(&dir).unwrap();
        assert_eq!(
            tasks.len(),
            10,
            "{:?}",
            tasks.iter().map(|t| &t.id).collect::<Vec<_>>()
        );
        for t in &tasks {
            assert!(
                t.checks.iter().any(|c| matches!(c, Check::Status { .. })),
                "{}: every task says where it should end",
                t.id
            );
        }
    }
}
