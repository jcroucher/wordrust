//! The gate's `rules` step (E11-11): pattern rules over the change request's
//! module code and templates, standing in for the Semgrep rules the card
//! names [I] (Semgrep isn't in the sandbox image). Files are read as text,
//! never run. Only lines `main` doesn't have are reported, so a rule never
//! blocks on what's already there.
//!
//! Errors fail the step; warnings are shown and don't.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::checks::Diagnostic;

struct Rule {
    id: &'static str,
    level: &'static str,
    /// `rs` (module code outside tests) or `template` (theme files).
    kind: &'static str,
    pattern: &'static str,
    message: &'static str,
}

const RULES: &[Rule] = &[
    Rule {
        id: "rust-unsafe",
        level: "error",
        kind: "rs",
        pattern: r"\bunsafe\s*(\{|fn\b|impl\b|extern\b)",
        message: "Unsafe code in a module: nothing in the SDK needs it, and it voids the checks that keep a module to its grants.",
    },
    Rule {
        id: "rust-host-io",
        level: "error",
        kind: "rs",
        pattern: r"\bstd::(fs|net|process|thread|env)\b",
        message: "Modules get no filesystem, network, processes, threads or environment; the host refuses to load one that imports them. Use ctx (objects, ctx.http(), ctx.setting()).",
    },
    Rule {
        id: "rust-panic",
        level: "warning",
        kind: "rs",
        pattern: r"\.(unwrap|expect)\(|\b(panic|todo|unimplemented)!\(",
        message: "A panic traps the module and the caller sees only an internal error; return a typed error instead.",
    },
    Rule {
        id: "template-safe",
        level: "error",
        kind: "template",
        pattern: r"\|\s*safe\b",
        message: "`|safe` turns off escaping, so any markup in the value reaches visitors (XSS). Rich text renders through its own filter; leave other values escaped.",
    },
    Rule {
        id: "template-inline-script",
        level: "warning",
        kind: "template",
        // Not `src=` or JSON-LD scripts: see `excluded`.
        pattern: r"<script\b",
        message: "The page's Content-Security-Policy blocks inline scripts; put the script in the theme's assets.",
    },
];

static COMPILED: LazyLock<Vec<(Regex, &'static Rule)>> = LazyLock::new(|| {
    RULES
        .iter()
        .map(|r| (Regex::new(r.pattern).expect("rule patterns compile"), r))
        .collect()
});

fn excluded(rule: &Rule, line: &str) -> bool {
    rule.id == "template-inline-script"
        && (line.contains("src=") || line.contains("application/ld+json"))
}

fn kind_of(rel: &Path) -> Option<&'static str> {
    let s = rel.to_string_lossy();
    let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or_default();
    if s.starts_with("modules/") && ext == "rs" && !s.contains("/tests/") {
        Some("rs")
    } else if s.starts_with("themes/") && matches!(ext, "jinja" | "html" | "j2") {
        Some("template")
    } else {
        None
    }
}

/// The findings for the checkout at `site` that `base` (main's checkout)
/// doesn't have, line by line.
pub fn check(site: &Path, base: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(site)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some(".git" | "target" | ".worktrees")
            )
        })
        .flatten()
    {
        if !entry.file_type().is_file() || entry.metadata().is_ok_and(|m| m.len() > 512 * 1024) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(site) else {
            continue;
        };
        let Some(kind) = kind_of(rel) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        // main's version, unless a symlink is on the way (then nothing
        // counts as already there).
        let before: BTreeSet<String> = crate::preview::refuse_symlinks(base, &base.join(rel))
            .ok()
            .and_then(|()| std::fs::read_to_string(base.join(rel)).ok())
            .map(|t| t.lines().map(|l| l.trim().to_string()).collect())
            .unwrap_or_default();
        let mut in_tests = false;
        for (i, line) in text.lines().enumerate() {
            if kind == "rs" && line.trim_start().starts_with("#[cfg(test)]") {
                // The rest of the file is test code.
                in_tests = true;
            }
            let trimmed = line.trim();
            if in_tests || trimmed.starts_with("//") || before.contains(trimmed) {
                continue;
            }
            for (re, rule) in COMPILED.iter() {
                if rule.kind == kind && re.is_match(line) && !excluded(rule, line) {
                    out.push(Diagnostic {
                        level: rule.level.into(),
                        message: rule.message.into(),
                        code: Some(rule.id.into()),
                        file: Some(rel.to_string_lossy().into_owned()),
                        line: Some(i as u32 + 1),
                        column: None,
                        rendered: Some(trimmed.chars().take(200).collect()),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn only_new_lines_are_reported() {
        let (site, base) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let old = "pub fn a() { let x = y.unwrap(); }\n";
        write(base.path(), "modules/m/src/lib.rs", old);
        write(
            site.path(),
            "modules/m/src/lib.rs",
            &format!(
                "{old}pub fn b() {{ unsafe {{ }} }}\nuse std::fs::read;\n// std::net in a comment\nfn c() {{ todo!() }}\n#[cfg(test)]\nmod t {{ fn d() {{ x.unwrap(); }} }}\n"
            ),
        );
        write(
            site.path(),
            "modules/m/tests/native.rs",
            "fn t() { a.unwrap(); }\n",
        );
        write(
            site.path(),
            "themes/t/sections/x.jinja",
            "<p>{{ body | safe }}</p>\n<script>alert(1)</script>\n<script src=\"/a.js\"></script>\n<script type=\"application/ld+json\">{}</script>\n",
        );
        let found: Vec<(String, u32, String)> = check(site.path(), base.path())
            .into_iter()
            .map(|d| (d.code.unwrap(), d.line.unwrap(), d.level))
            .collect();
        assert_eq!(
            found,
            [
                ("rust-unsafe".to_string(), 2, "error".to_string()),
                ("rust-host-io".into(), 3, "error".into()),
                ("rust-panic".into(), 5, "warning".into()),
                ("template-safe".into(), 1, "error".into()),
                ("template-inline-script".into(), 2, "warning".into()),
            ]
        );
    }
}
