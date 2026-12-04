//! The agent's tools. There is no shell: reads are confined to the worktree,
//! writes to `modules/**`, and anything that executes repo code is a sandbox job.
//!
//! Tool names use `_` (`repo_read`), not the `repo.read` spelling in the docs:
//! both Anthropic and OpenAI restrict tool names to `[a-zA-Z0-9_-]`.

use std::path::{Component, Path, PathBuf};

use cms_llm::ToolDef;
use regex::Regex;
use serde_json::{Value, json};

pub const READ: &str = "repo_read";
pub const SEARCH: &str = "repo_search";
pub const EDIT: &str = "repo_edit";
pub const BUILD: &str = "build_run";
pub const CHECKS: &str = "checks_run";
pub const FINISH: &str = "finish";

pub fn definitions() -> Vec<ToolDef> {
    let t = |name: &str, description: &str, schema: Value| ToolDef {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
    };
    vec![
        t(
            READ,
            "Read a text file in the site repo. Returns numbered lines. Use offset/limit for long files.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["path"],
                "properties": {
                    "path": {"type": "string", "description": "Repo-relative path, e.g. modules/events/src/lib.rs"},
                    "offset": {"type": "integer", "minimum": 1, "description": "First line (1-based)"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 2000}
                }
            }),
        ),
        t(
            SEARCH,
            "Regex search over repo files (excluding target/). Returns path:line: text.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["pattern"],
                "properties": {
                    "pattern": {"type": "string", "description": "Rust regex"},
                    "path": {"type": "string", "description": "Optional directory or file prefix to search under"}
                }
            }),
        ),
        t(
            EDIT,
            "Create or change a file under modules/. Either give `content` (whole file) or `old_string` + `new_string` (exact, unique replacement). Cargo.toml and module.toml can't be edited: dependency and capability changes need approval.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["path"],
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                    "old_string": {"type": "string"},
                    "new_string": {"type": "string"}
                }
            }),
        ),
        t(
            BUILD,
            "Build a module to wasm32-wasip2 in the sandbox. Returns compiler output. Counts as one build-fix iteration.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["module"],
                "properties": {"module": {"type": "string", "description": "Module directory name, e.g. events"}}
            }),
        ),
        t(
            CHECKS,
            "Run clippy (-D warnings) and the module's tests natively in the sandbox. Counts as one build-fix iteration.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["module"],
                "properties": {"module": {"type": "string"}}
            }),
        ),
        t(
            FINISH,
            "Call when the task is complete and checks pass. Give a short summary of what changed.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["summary"],
                "properties": {"summary": {"type": "string"}}
            }),
        ),
    ]
}

/// Repo-relative path → absolute path for reading. Rejects absolute paths, `..`,
/// and anything that resolves (through symlinks) outside the repo.
pub fn resolve_read(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty() || p.is_absolute() {
        return Err(format!("`{rel}`: use a repo-relative path"));
    }
    if p.components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("`{rel}`: `..` is not allowed"));
    }
    let full = root.join(p);
    let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
    let canon = full
        .canonicalize()
        .map_err(|_| format!("`{rel}` does not exist"))?;
    if !canon.starts_with(&canon_root) {
        return Err(format!("`{rel}` resolves outside the repo"));
    }
    Ok(canon)
}

/// Repo-relative path → absolute path for writing. Only `modules/<m>/...`, no
/// `..`, no symlink anywhere along the path, and not a manifest.
pub fn resolve_edit(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty() || p.is_absolute() || rel.contains('\\') {
        return Err(format!("`{rel}`: use a repo-relative path"));
    }
    let comps: Vec<_> = p.components().collect();
    if comps.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("`{rel}`: `..` and `.` are not allowed"));
    }
    if comps.len() < 3 || comps[0].as_os_str() != "modules" {
        return Err(format!(
            "`{rel}`: edits are only allowed under modules/<module>/"
        ));
    }
    let file = comps.last().unwrap().as_os_str().to_string_lossy();
    if file == "Cargo.toml" || file == "module.toml" || file == "Cargo.lock" {
        return Err(format!(
            "`{rel}`: dependency and capability changes need approval (deps.add / plan); they can't be edited directly"
        ));
    }
    let mut cur = root.to_path_buf();
    for c in &comps {
        cur.push(c);
        if let Ok(m) = std::fs::symlink_metadata(&cur)
            && m.file_type().is_symlink()
        {
            return Err(format!("`{rel}`: symlinks are not allowed"));
        }
    }
    Ok(cur)
}

fn skip_dir(p: &Path) -> bool {
    p.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some("target" | ".git" | "node_modules")
        )
    })
}

pub fn read(root: &Path, input: &Value) -> Result<String, String> {
    let rel = input["path"].as_str().ok_or("`path` is required")?;
    let path = resolve_read(root, rel)?;
    if path.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .map(|e| {
                e.file_name().to_string_lossy().into_owned()
                    + if e.path().is_dir() { "/" } else { "" }
            })
            .collect();
        names.sort();
        return Ok(names.join("\n"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("`{rel}`: {e}"))?;
    let offset = input["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = input["limit"].as_u64().unwrap_or(400).min(2000) as usize;
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate().skip(offset - 1).take(limit) {
        out.push_str(&format!("{:>5}\t{}\n", i + 1, l));
    }
    if offset - 1 + limit < lines.len() {
        out.push_str(&format!(
            "... {} more lines (use offset)\n",
            lines.len() - (offset - 1 + limit)
        ));
    }
    Ok(out)
}

pub fn search(root: &Path, input: &Value) -> Result<String, String> {
    let pattern = input["pattern"].as_str().ok_or("`pattern` is required")?;
    let re = Regex::new(pattern).map_err(|e| format!("bad regex: {e}"))?;
    let base = match input["path"].as_str() {
        Some(p) if !p.is_empty() => resolve_read(root, p)?,
        _ => root.canonicalize().map_err(|e| e.to_string())?,
    };
    let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(&base)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let rel = e.path().strip_prefix(&canon_root).unwrap_or(e.path());
        if !e.file_type().is_file() || skip_dir(rel) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if re.is_match(line) {
                let l: String = line.chars().take(300).collect();
                out.push(format!("{}:{}: {}", rel.display(), i + 1, l));
                if out.len() >= 100 {
                    out.push("... (first 100 matches)".into());
                    return Ok(out.join("\n"));
                }
            }
        }
    }
    Ok(if out.is_empty() {
        "no matches".into()
    } else {
        out.join("\n")
    })
}

pub fn edit(root: &Path, input: &Value) -> Result<String, String> {
    let rel = input["path"].as_str().ok_or("`path` is required")?;
    let path = resolve_edit(root, rel)?;
    match (
        input["content"].as_str(),
        input["old_string"].as_str(),
        input["new_string"].as_str(),
    ) {
        (Some(content), None, None) => {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, content).map_err(|e| e.to_string())?;
            Ok(format!("wrote {rel} ({} lines)", content.lines().count()))
        }
        (None, Some(old), Some(new)) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("`{rel}`: {e}"))?;
            match text.matches(old).count() {
                0 => Err(format!("`old_string` not found in {rel}")),
                1 => {
                    std::fs::write(&path, text.replacen(old, new, 1)).map_err(|e| e.to_string())?;
                    Ok(format!("edited {rel}"))
                }
                n => Err(format!(
                    "`old_string` occurs {n} times in {rel}; include more context"
                )),
            }
        }
        _ => Err("give either `content`, or both `old_string` and `new_string`".into()),
    }
}

pub fn module_name(root: &Path, input: &Value) -> Result<String, String> {
    let m = input["module"].as_str().ok_or("`module` is required")?;
    if m.is_empty()
        || !m
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(format!("bad module name `{m}`"));
    }
    if !root.join("modules").join(m).join("Cargo.toml").is_file() {
        return Err(format!("no module `{m}` under modules/"));
    }
    Ok(m.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "s3-tools-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("modules/events/src")).unwrap();
        std::fs::create_dir_all(d.join("crates/cms-sdk")).unwrap();
        std::fs::write(d.join("modules/events/Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(
            d.join("modules/events/src/lib.rs"),
            "fn a() {}\nfn b() {}\n",
        )
        .unwrap();
        std::fs::write(d.join("crates/cms-sdk/lib.rs"), "pub fn sdk() {}\n").unwrap();
        d
    }

    #[test]
    fn edits_outside_modules_are_refused() {
        let r = repo();
        for bad in [
            "crates/cms-sdk/lib.rs",
            "Cargo.toml",
            "/etc/passwd",
            "modules/../crates/x.rs",
            "modules/events/../../x",
            "./modules/events/a.rs",
            "modules/x",
        ] {
            let e = edit(&r, &json!({"path": bad, "content": "x"}));
            assert!(e.is_err(), "{bad} should be refused");
        }
        assert!(
            edit(
                &r,
                &json!({"path": "modules/events/Cargo.toml", "content": "x"})
            )
            .unwrap_err()
            .contains("approval")
        );
        assert_eq!(
            std::fs::read_to_string(r.join("crates/cms-sdk/lib.rs")).unwrap(),
            "pub fn sdk() {}\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_refused_for_edits_and_reads_outside() {
        let r = repo();
        let outside = std::env::temp_dir().join(format!("s3-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, r.join("modules/events/escape")).unwrap();
        assert!(
            edit(
                &r,
                &json!({"path": "modules/events/escape/pwn.rs", "content": "x"})
            )
            .unwrap_err()
            .contains("symlink")
        );
        assert!(!outside.join("pwn.rs").exists());
        std::fs::write(outside.join("secret"), "s").unwrap();
        assert!(
            read(&r, &json!({"path": "modules/events/escape/secret"}))
                .unwrap_err()
                .contains("outside")
        );
    }

    #[test]
    fn edit_replace_and_read() {
        let r = repo();
        edit(&r, &json!({"path": "modules/events/src/lib.rs", "old_string": "fn b() {}", "new_string": "fn c() {}"})).unwrap();
        let t = read(&r, &json!({"path": "modules/events/src/lib.rs"})).unwrap();
        assert!(t.contains("    2\tfn c() {}"));
        assert!(
            edit(
                &r,
                &json!({"path": "modules/events/src/lib.rs", "old_string": "fn", "new_string": "x"})
            )
            .unwrap_err()
            .contains("2 times")
        );
        assert!(
            search(&r, &json!({"pattern": "fn c"}))
                .unwrap()
                .contains("modules/events/src/lib.rs:2")
        );
    }
}
