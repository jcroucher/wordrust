//! The context builder (E12-05, `docs/ai-agent.md` §3).
//!
//! Assembles what the model sees up front, within a token budget: the policy,
//! the pinned `cms-sdk` docs and WIT (always, unless the plan says no compile
//! is needed), the registry, `AGENTS.md`, module READMEs and site ADRs, a map
//! of the repo, the plan's working set, and the summaries of recent change
//! requests. Everything comes from the site repo and the SDK bundle; nothing
//! comes from the content database, so no content field (PII or not) can end
//! up here. The agent fetches more on demand with its read tools.
//!
//! Tokens are estimated as bytes ÷ 4 [I: no tokenizer in the builder]. Fixed
//! sections go first; a section that doesn't fit is truncated at the
//! remaining budget, and later ones are dropped. The total never exceeds the
//! budget.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Rough token count: about four bytes per token for English and code.
pub fn estimate_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    #[serde(skip)]
    pub text: String,
    pub tokens: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Context {
    pub sections: Vec<Section>,
    /// Sections left out because the budget ran out.
    pub omitted: Vec<String>,
    pub budget: usize,
}

impl Context {
    pub fn tokens(&self) -> usize {
        self.sections.iter().map(|s| s.tokens).sum()
    }

    /// The sections as Markdown, in order.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for s in &self.sections {
            if s.name == "policy" {
                out.push_str(&s.text);
            } else {
                out.push_str(&format!("\n\n# {}\n\n{}", s.name, s.text));
            }
        }
        out
    }
}

/// What to assemble.
#[derive(Debug, Clone)]
pub struct ContextInput<'a> {
    /// The checkout the agent works on (main before the plan is approved).
    pub site: &'a Path,
    pub policy: String,
    /// `Some(false)` only when an approved plan says no Rust build is needed.
    pub compile_needed: Option<bool>,
    /// The pinned SDK bundle: `SDK.md` and `*.wit`.
    pub sdk_docs: Option<&'a Path>,
    /// The plan's file list.
    pub files: Vec<String>,
    /// "title: summary" of recent change requests.
    pub recent: Vec<String>,
    pub budget: usize,
}

/// Directories never shown or searched.
pub const SKIP_DIRS: &[&str] = &[".git", "target", ".worktrees", "node_modules"];

fn read(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn sorted_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    out.sort();
    out
}

fn sdk_section(sdk: &Path) -> String {
    let mut text = read(&sdk.join("SDK.md")).unwrap_or_default();
    for wit in sorted_files(sdk, "wit") {
        if let Some(src) = read(&wit) {
            let name = wit.file_name().unwrap_or_default().to_string_lossy();
            text.push_str(&format!("\n\n## WIT: {name}\n\n```wit\n{src}\n```\n"));
        }
    }
    text
}

/// `.cms/registry.json` when the site has one; otherwise what the module
/// manifests provide.
fn registry_section(site: &Path) -> String {
    if let Some(r) = read(&site.join(".cms/registry.json")) {
        return r;
    }
    let mut lines = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(site.join("modules"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("module.toml").is_file())
        .collect();
    dirs.sort();
    for d in dirs {
        let Some(text) = read(&d.join("module.toml")) else {
            continue;
        };
        match cms_core::extension::Manifest::parse(&text) {
            Ok(m) => lines.push(format!(
                "- module `{}` {} — capabilities {:?}; types {:?}; commands {:?}; queries {:?}; events {:?}; subscribes {:?}",
                m.id,
                m.version,
                m.capabilities,
                m.provides.object_types,
                m.provides.commands,
                m.provides.queries,
                m.provides.events,
                m.subscribes.events
            )),
            Err(e) => lines.push(format!("- {}: invalid module.toml: {e}", d.display())),
        }
    }
    if lines.is_empty() {
        "No site modules yet.".into()
    } else {
        lines.join("\n")
    }
}

fn docs_section(site: &Path) -> String {
    let mut parts = Vec::new();
    if let Some(a) = read(&site.join("AGENTS.md")) {
        parts.push(format!("## AGENTS.md\n\n{a}"));
    }
    let mut readmes: Vec<PathBuf> = std::fs::read_dir(site.join("modules"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("README.md"))
        .filter(|p| p.is_file())
        .collect();
    readmes.sort();
    for r in readmes {
        if let Some(t) = read(&r) {
            let rel = r.strip_prefix(site).unwrap_or(&r).display().to_string();
            parts.push(format!("## {rel}\n\n{t}"));
        }
    }
    for adr in sorted_files(&site.join("docs/adr"), "md") {
        if let Some(t) = read(&adr) {
            let rel = adr.strip_prefix(site).unwrap_or(&adr).display().to_string();
            parts.push(format!("## {rel}\n\n{t}"));
        }
    }
    parts.join("\n\n")
}

/// Every file, sorted. (No sizes: they would make the prompt depend on
/// machine-specific paths in generated manifests.)
pub fn repo_map(site: &Path) -> String {
    let mut lines = Vec::new();
    for e in walkdir::WalkDir::new(site)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            !e.file_name()
                .to_str()
                .is_some_and(|n| SKIP_DIRS.contains(&n))
        })
        .flatten()
    {
        if e.file_type().is_file() {
            let rel = e.path().strip_prefix(site).unwrap_or(e.path());
            lines.push(rel.display().to_string());
        }
    }
    lines.join("\n")
}

fn working_set(site: &Path, files: &[String]) -> String {
    let mut out = Vec::new();
    for f in files {
        let Ok(path) = crate::policy::resolve(site, f, crate::policy::Access::Read) else {
            continue;
        };
        let Some(text) = read(&path) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        let shown = lines.len().min(400);
        let mut body = lines[..shown].join("\n");
        if lines.len() > shown {
            body.push_str(&format!(
                "\n… {} more lines (repo_read with start_line)",
                lines.len() - shown
            ));
        }
        out.push(format!("## {f}\n\n```\n{body}\n```"));
    }
    out.join("\n\n")
}

/// Builds the context.
pub fn build(input: &ContextInput<'_>) -> Context {
    let mut wanted: Vec<(&str, String)> = vec![("policy", input.policy.clone())];
    if input.compile_needed != Some(false)
        && let Some(sdk) = input.sdk_docs
    {
        wanted.push(("cms-sdk reference (pinned)", sdk_section(sdk)));
    }
    wanted.push(("registry", registry_section(input.site)));
    wanted.push(("site docs", docs_section(input.site)));
    wanted.push(("repository files", repo_map(input.site)));
    if !input.files.is_empty() {
        wanted.push(("working set", working_set(input.site, &input.files)));
    }
    if !input.recent.is_empty() {
        wanted.push(("recent change requests", input.recent.join("\n")));
    }

    let mut ctx = Context {
        budget: input.budget,
        ..Context::default()
    };
    let mut left = input.budget;
    for (name, text) in wanted {
        if text.trim().is_empty() {
            continue;
        }
        if left == 0 {
            ctx.omitted.push(name.to_string());
            continue;
        }
        let tokens = estimate_tokens(&text);
        let (text, truncated) = if tokens <= left {
            (text, false)
        } else {
            const MARK: &str = "\n… [truncated to fit the context budget]";
            let max_bytes = (left * 4).saturating_sub(MARK.len());
            let cut = (0..=max_bytes.min(text.len()))
                .rev()
                .find(|&i| text.is_char_boundary(i))
                .unwrap_or(0);
            (format!("{}{MARK}", &text[..cut]), true)
        };
        let tokens = estimate_tokens(&text).min(left);
        left -= tokens;
        ctx.sections.push(Section {
            name: name.to_string(),
            text,
            tokens,
            truncated,
        });
    }
    ctx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::create_dir_all(p.join("modules/events/src")).unwrap();
        std::fs::create_dir_all(p.join("docs/adr")).unwrap();
        std::fs::create_dir_all(p.join("target/debug")).unwrap();
        std::fs::write(p.join("AGENTS.md"), "# Agent rules\nEdit only modules.\n").unwrap();
        std::fs::write(p.join("docs/adr/0001-events.md"), "# Events\nUse RSVPs.\n").unwrap();
        std::fs::write(p.join("target/debug/junk"), "x".repeat(10_000)).unwrap();
        std::fs::write(
            p.join("modules/events/module.toml"),
            "id = \"events\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\ncapabilities = [\"jobs\"]\nprovides = { commands = [\"events.rsvp@1\"] }\n",
        )
        .unwrap();
        std::fs::write(p.join("modules/events/src/lib.rs"), "pub fn rsvp() {}\n").unwrap();
        d
    }

    fn sdk() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("SDK.md"), "# cms-sdk\nUse ctx.tx.\n").unwrap();
        std::fs::write(d.path().join("guest.wit"), "package cms:host@1.0.0;\n").unwrap();
        d
    }

    #[test]
    fn assembles_the_sections_in_order() {
        let s = site();
        let k = sdk();
        let ctx = build(&ContextInput {
            site: s.path(),
            policy: "You are the site engineer.".into(),
            compile_needed: None,
            sdk_docs: Some(k.path()),
            files: vec!["modules/events/src/lib.rs".into()],
            recent: vec!["Add events: added the events module".into()],
            budget: 50_000,
        });
        let names: Vec<&str> = ctx.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "policy",
                "cms-sdk reference (pinned)",
                "registry",
                "site docs",
                "repository files",
                "working set",
                "recent change requests"
            ]
        );
        let text = ctx.render();
        assert!(text.starts_with("You are the site engineer."));
        assert!(text.contains("## WIT: guest.wit"));
        assert!(text.contains("module `events` 1.0.0"));
        assert!(text.contains("events.rsvp@1"));
        assert!(text.contains("docs/adr/0001-events.md"));
        assert!(text.contains("\nmodules/events/src/lib.rs\n"));
        assert!(!text.contains("target/debug"), "build output isn't context");
        assert!(text.contains("pub fn rsvp() {}"));
        assert!(ctx.omitted.is_empty());
    }

    #[test]
    fn never_exceeds_the_budget_and_keeps_the_sdk_for_compiles() {
        let s = site();
        let k = sdk();
        std::fs::write(s.path().join("AGENTS.md"), "rule\n".repeat(5000)).unwrap();
        for budget in [10, 40, 100, 500, 2000, 100_000] {
            let ctx = build(&ContextInput {
                site: s.path(),
                policy: "policy ".repeat(5),
                compile_needed: Some(true),
                sdk_docs: Some(k.path()),
                files: vec![],
                recent: vec![],
                budget,
            });
            assert!(ctx.tokens() <= budget, "{} > {budget}", ctx.tokens());
            assert!(estimate_tokens(&ctx.render()) <= budget + 20 * ctx.sections.len());
            if budget >= 100 {
                assert!(
                    ctx.sections.iter().any(|s| s.name.starts_with("cms-sdk")),
                    "budget {budget}: the SDK docs are fixed for compile-needed tasks"
                );
            }
        }
        let small = build(&ContextInput {
            site: s.path(),
            policy: "p".into(),
            compile_needed: Some(true),
            sdk_docs: Some(k.path()),
            files: vec![],
            recent: vec![],
            budget: 100,
        });
        assert!(small.sections.iter().any(|s| s.truncated));
        assert!(!small.omitted.is_empty());
    }

    #[test]
    fn schema_only_plans_skip_the_sdk() {
        let s = site();
        let k = sdk();
        let ctx = build(&ContextInput {
            site: s.path(),
            policy: "p".into(),
            compile_needed: Some(false),
            sdk_docs: Some(k.path()),
            files: vec![],
            recent: vec![],
            budget: 10_000,
        });
        assert!(!ctx.sections.iter().any(|s| s.name.starts_with("cms-sdk")));
    }
}
