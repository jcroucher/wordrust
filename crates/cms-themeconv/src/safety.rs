//! Design-from-URL safeguards (E16b-10, `docs/migration/themes.md` §5.1,
//! DoD 7.3): a theme made to look like someone else's site must not copy it.
//!
//! The source's fingerprints come from its capture (hashes only:
//! `e2e/capture/capture.mjs --public-site`). They're kept with the theme as
//! `design-source.json`, so the checks gate (`design-safety`) re-runs these
//! checks on every later change to the theme:
//!
//! - **no remote assets**: no `url(http…)`, `@import`, or `src` pointing
//!   off the site, in any file;
//! - **no fetched files**: no theme file whose sha256 is a fetched asset's;
//! - **no copied text**: no 8-word run of the source's text (shingles hashed
//!   the same way on both sides);
//! - **no copied CSS**: no CSS rule block of 40+ characters from the
//!   source's stylesheets (normalised the same way on both sides);
//! - **no brand**: the source's name (from its titles, `og:site_name` and
//!   host) appears nowhere in the theme;
//! - **no impersonation**: a site whose own name resembles the source's is
//!   refused before anything is generated.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};

/// Hash prefix kept per fingerprint (64 bits: collisions are negligible at
/// these sizes, and the file stays small).
const PREFIX: usize = 16;
/// Most text fingerprints kept.
const MAX_TEXT: usize = 20_000;

/// The source's fingerprints, as stored in `design-source.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub format: u32,
    pub text: BTreeSet<String>,
    pub css_blocks: BTreeSet<String>,
    pub assets: BTreeSet<String>,
    /// The source's names, lower-cased.
    pub brands: BTreeSet<String>,
}

/// One check's outcome.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub findings: Vec<String>,
}

fn short(h: &str) -> String {
    h.chars().take(PREFIX).collect()
}

fn sha(s: &[u8]) -> String {
    hex::encode(Sha256::digest(s))
}

/// Words as the capture tool splits them: letters and digits, lower-cased.
pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// 8-word shingles, hashed.
pub fn shingles(text: &str) -> BTreeSet<String> {
    let w = words(text);
    w.windows(8)
        .map(|s| short(&sha(s.join(" ").as_bytes())))
        .collect()
}

/// CSS rule blocks, normalised as the capture tool does, hashed.
pub fn css_blocks(css: &str) -> BTreeSet<String> {
    let no_comments = Regex::new(r"(?s)/\*.*?\*/")
        .expect("static regex")
        .replace_all(css, "");
    no_comments
        .to_lowercase()
        .split('}')
        .map(|b| b.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|b| b.len() >= 40)
        .map(|b| short(&sha(format!("{b}}}").as_bytes())))
        .collect()
}

/// Brand candidates from a page title: its segments around the usual
/// separators.
fn title_parts(title: &str) -> Vec<String> {
    title
        .split([' ', '\u{a0}'])
        .collect::<Vec<_>>()
        .join(" ")
        .split(['|', '–', '—', '·', ':'])
        .flat_map(|p| p.split(" - "))
        .map(|p| p.trim().to_lowercase())
        .filter(|p| p.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
        .collect()
}

/// The source's fingerprints from a `--public-site` capture.
pub fn source_from_capture(capture: &Json) -> Source {
    let mut s = Source {
        format: 1,
        ..Source::default()
    };
    let pages = capture["pages"].as_array().cloned().unwrap_or_default();
    let mut title_counts: std::collections::BTreeMap<String, usize> = Default::default();
    for p in &pages {
        for h in p["safety"]["text"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            if s.text.len() < MAX_TEXT {
                s.text.insert(short(h));
            }
        }
        for h in p["safety"]["css_blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
        {
            s.css_blocks.insert(short(h));
        }
        for a in p["assets"].as_array().into_iter().flatten() {
            if let Some(h) = a["sha256"].as_str() {
                s.assets.insert(h.to_string());
            }
        }
        if let Some(name) = p["safety"]["site_name"]
            .as_str()
            .filter(|n| n.trim().len() >= 3)
        {
            s.brands.insert(name.trim().to_lowercase());
        }
        for part in title_parts(p["safety"]["title"].as_str().unwrap_or_default()) {
            *title_counts.entry(part).or_default() += 1;
        }
        if let Some(host) = p["safety"]["host"].as_str() {
            let label = host
                .trim_start_matches("www.")
                .split('.')
                .next()
                .unwrap_or_default();
            if label.len() >= 4
                && label.parse::<std::net::Ipv4Addr>().is_err()
                && label != "localhost"
            {
                s.brands.insert(label.to_lowercase());
            }
        }
    }
    // A title segment on most pages is the site's name.
    let n = pages.len().max(1);
    for (part, count) in title_counts {
        if count * 2 > n || n == 1 {
            s.brands.insert(part);
        }
    }
    s
}

/// Letters and digits only, lower-cased.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Why a site called `site_name` would impersonate the source, if it would.
pub fn impersonation(site_name: &str, source: &Source) -> Option<String> {
    let mine = squash(site_name);
    if mine.len() < 3 {
        return None;
    }
    for brand in &source.brands {
        let theirs = squash(brand);
        if theirs.len() < 3 {
            continue;
        }
        let close = levenshtein(&mine, &theirs) <= (theirs.len() / 6).max(1);
        let contains = theirs.len() >= 4
            && (mine.contains(&theirs) || theirs.contains(&mine) && mine.len() >= 4);
        if close || contains {
            return Some(format!(
                "your site's name, “{site_name}”, is too close to the source's (“{brand}”): a design can be inspired by a site, but must not pass for it"
            ));
        }
    }
    None
}

/// The text of a theme file as a visitor might see it: tags and template
/// syntax removed.
fn visible_text(s: &str) -> String {
    let tpl = Regex::new(r"(?s)\{[{%#].*?[}%#]\}").expect("static regex");
    let tags = Regex::new(r"(?s)<[^>]*>").expect("static regex");
    tags.replace_all(&tpl.replace_all(s, " "), " ").into_owned()
}

/// Runs every check on the theme at `dir`.
pub fn check_theme(dir: &Path, source: &Source) -> Vec<Check> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for e in walkdir(dir) {
        let rel = e.strip_prefix(dir).unwrap_or(&e).display().to_string();
        if rel == "design-source.json" || rel == "conversion-report.json" {
            continue;
        }
        if let Ok(bytes) = fs::read(&e) {
            files.push((rel, bytes));
        }
    }
    let remote = Regex::new(r#"(?i)(url\(\s*['"]?\s*(https?:)?//|@import|src\s*=\s*['"](https?:)?//|"src"\s*:\s*"(https?:)?//)"#).expect("static regex");
    let mut checks = Vec::new();

    let mut found = Vec::new();
    for (rel, bytes) in &files {
        if let Ok(text) = std::str::from_utf8(bytes)
            && let Some(m) = remote.find(text)
        {
            found.push(format!("{rel}: {}", m.as_str()));
        }
    }
    checks.push(Check {
        name: "no remote assets".into(),
        passed: found.is_empty(),
        findings: found,
    });

    let found: Vec<String> = files
        .iter()
        .filter(|(_, b)| source.assets.contains(&sha(b)))
        .map(|(rel, _)| format!("{rel} is a file the source site served"))
        .collect();
    checks.push(Check {
        name: "no fetched files".into(),
        passed: found.is_empty(),
        findings: found,
    });

    let mut found = Vec::new();
    for (rel, bytes) in &files {
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let overlap = shingles(&visible_text(text))
            .intersection(&source.text)
            .count();
        if overlap > 0 {
            found.push(format!(
                "{rel}: {overlap} run(s) of 8 words from the source's text"
            ));
        }
    }
    checks.push(Check {
        name: "no copied text".into(),
        passed: found.is_empty(),
        findings: found,
    });

    let mut found = Vec::new();
    for (rel, bytes) in files.iter().filter(|(r, _)| r.ends_with(".css")) {
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let overlap = css_blocks(text).intersection(&source.css_blocks).count();
        if overlap > 0 {
            found.push(format!(
                "{rel}: {overlap} CSS rule(s) copied from the source"
            ));
        }
    }
    checks.push(Check {
        name: "no copied CSS".into(),
        passed: found.is_empty(),
        findings: found,
    });

    let mut found = Vec::new();
    for (rel, bytes) in &files {
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let lower = visible_text(text).to_lowercase();
        let squashed = squash(&lower);
        for brand in &source.brands {
            let b = squash(brand);
            if b.len() >= 4 && squashed.contains(&b) || lower.contains(brand.as_str()) {
                found.push(format!("{rel} names the source (“{brand}”)"));
            }
        }
    }
    checks.push(Check {
        name: "no brand".into(),
        passed: found.is_empty(),
        findings: found,
    });
    checks
}

fn walkdir(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(ty) = e.file_type() else { continue };
            if ty.is_dir() {
                stack.push(e.path());
            } else if ty.is_file() {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        let text =
            "Acme Widgets makes the finest hand built widgets in the whole wide world since 1952";
        Source {
            format: 1,
            text: shingles(text),
            css_blocks: css_blocks(
                ".hero-banner { background: linear-gradient(red, blue); padding: 4rem 2rem; }",
            ),
            assets: [sha(b"PNGDATA")].into(),
            brands: ["acme widgets".to_string(), "acmewidgets".to_string()].into(),
        }
    }

    fn theme(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            let p = d.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        d
    }

    fn failed(checks: &[Check]) -> Vec<String> {
        checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.name.clone())
            .collect()
    }

    #[test]
    fn an_original_theme_passes() {
        let d = theme(&[
            ("assets/theme.css", b".hero { padding: 2rem; }"),
            ("templates/home.json", br#"{"sections": []}"#),
        ]);
        assert_eq!(
            failed(&check_theme(d.path(), &source())),
            Vec::<String>::new()
        );
    }

    #[test]
    fn copying_is_caught() {
        for (files, which) in [
            (vec![("assets/theme.css", &b"body { background: url(https://acme.example/bg.png); }"[..])], "no remote assets"),
            (vec![("assets/theme.css", &b"@import 'https://cdn.example/x.css';"[..])], "no remote assets"),
            (vec![("assets/logo.png", &b"PNGDATA"[..])], "no fetched files"),
            (vec![("templates/home.json", &br#"{"html": "We make the finest hand built widgets in the whole wide world"}"#[..])], "no copied text"),
            (vec![("assets/theme.css", &b"/* lifted */ .hero-banner {\n  background: linear-gradient(red, blue);\n  padding: 4rem 2rem;\n}"[..])], "no copied CSS"),
            (vec![("theme.toml", &b"name = \"Acme Widgets\""[..])], "no brand"),
        ] {
            let d = theme(&files);
            assert!(failed(&check_theme(d.path(), &source())).contains(&which.to_string()), "{which}");
        }
    }

    #[test]
    fn a_lookalike_name_is_refused() {
        let s = source();
        assert!(impersonation("Acme Widgets", &s).is_some());
        assert!(impersonation("Acme Widgetz", &s).is_some());
        assert!(impersonation("The Acme Widgets Shop", &s).is_some());
        assert!(impersonation("Harbour Bakery", &s).is_none());
    }

    #[test]
    fn brands_come_from_titles_names_and_the_host() {
        let capture = serde_json::json!({"pages": [
            {"safety": {"title": "Home | Acme Widgets", "site_name": "", "host": "www.acmewidgets.example", "text": [], "css_blocks": []}, "assets": []},
            {"safety": {"title": "About us | Acme Widgets", "site_name": "Acme Widgets", "host": "www.acmewidgets.example", "text": [], "css_blocks": []}, "assets": []}
        ]});
        let s = source_from_capture(&capture);
        assert!(s.brands.contains("acme widgets"), "{:?}", s.brands);
        assert!(s.brands.contains("acmewidgets"), "{:?}", s.brands);
        assert!(
            !s.brands.contains("home"),
            "a segment on only one page isn't the name"
        );
    }
}
