//! Comparing a converted module's behaviour with the plugin's goldens
//! (E16c-11, `docs/migration/plugins.md` §3.4). Both sides are normalised
//! ([`crate::goldens`]) before they get here.
//!
//! Modes, per golden (its `mode`, or by what it recorded):
//!
//! - **structural** (HTML): the status, the number of elements the golden
//!   selected, and each one's text and links (`href`) at the same place.
//!   Layout markup may differ: classes, wrappers, even the tag (an anchor on
//!   a `<span>` in WordPress can be the heading itself here).
//! - **exact**: the status and body are equal (JSON APIs).
//! - **effect** (admin flows, cron): the mail sent (to, subject, text) and
//!   the outgoing hosts are equal; the HTML isn't compared.
//!
//! **Score** = passing goldens / goldens. A golden may be waived, with a
//! reason; a waived golden doesn't count as a pass.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outcome {
    pub id: String,
    pub mode: String,
    pub passed: bool,
    pub waived: Option<String>,
    /// What differs, when it fails.
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Score {
    pub total: usize,
    pub passed: usize,
    pub waived: usize,
    pub failed: usize,
    /// `passed / total`, 0–100.
    pub percent: f64,
    pub outcomes: Vec<Outcome>,
}

static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*<([a-zA-Z][a-zA-Z0-9-]*)").expect("static regex"));
static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("static regex"));
static HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bhref="([^"]*)""#).expect("static regex"));
static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("static regex"));

/// An element's tag, text and links.
fn shape(html: &str) -> (String, String, Vec<String>) {
    let tag = TAG
        .captures(html)
        .map(|c| c[1].to_ascii_lowercase())
        .unwrap_or_default();
    let text = TAGS.replace_all(html, " ");
    let text = SPACE
        .replace_all(text.trim(), " ")
        .replace("&amp;", "&")
        .replace("&#8211;", "–")
        .replace("&ndash;", "–");
    let links = HREF.captures_iter(html).map(|c| c[1].to_string()).collect();
    (tag, text, links)
}

/// The outer HTML of the elements `selector` names in `html`: `#id`, `tag`,
/// `tag.class` or `.class` (what the oracle's runner selects with). Nested
/// elements of the same tag are balanced.
pub fn select(html: &str, selector: &str) -> Vec<String> {
    let (tag, id, class) = if let Some(id) = selector.strip_prefix('#') {
        (None, Some(id), None)
    } else {
        match selector.split_once('.') {
            Some((t, c)) => ((!t.is_empty()).then_some(t), None, Some(c)),
            None => (Some(selector), None, None),
        }
    };
    let open = Regex::new(r#"<([a-zA-Z][a-zA-Z0-9-]*)\b([^>]*)>"#).expect("static regex");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(m) = open.captures(&html[from..]) {
        let whole = m.get(0).expect("match");
        let start = from + whole.start();
        let name = m[1].to_ascii_lowercase();
        let attrs = &m[2];
        from = start + whole.len();
        let attr = |n: &str| {
            Regex::new(&format!(r#"\b{n}="([^"]*)""#))
                .ok()?
                .captures(attrs)
                .map(|c| c[1].to_string())
        };
        let hit = tag.is_none_or(|t| t.eq_ignore_ascii_case(&name))
            && id.is_none_or(|i| attr("id").as_deref() == Some(i))
            && class.is_none_or(|c| {
                attr("class").is_some_and(|cl| cl.split_whitespace().any(|x| x == c))
            });
        if !hit {
            continue;
        }
        // The matching close tag, counting nested ones of the same name.
        let (o, c) = (format!("<{name}"), format!("</{name}>"));
        let mut depth = 1;
        let mut i = from;
        let lower = html.to_ascii_lowercase();
        let end = loop {
            let next_open = lower[i..].find(&o).map(|p| i + p);
            let next_close = lower[i..].find(&c).map(|p| i + p);
            match (next_open, next_close) {
                (Some(op), Some(cl)) if op < cl => {
                    depth += 1;
                    i = op + o.len();
                }
                (_, Some(cl)) => {
                    depth -= 1;
                    i = cl + c.len();
                    if depth == 0 {
                        break Some(i);
                    }
                }
                _ => break None,
            }
        };
        if let Some(end) = end {
            out.push(html[start..end].to_string());
            from = end;
        }
    }
    out
}

/// The mode a golden is compared in.
pub fn mode_of(golden: &Value) -> String {
    if let Some(m) = golden["mode"].as_str() {
        return m.to_string();
    }
    let http = &golden["http"];
    if http.is_null() {
        return "effect".into();
    }
    let json = http["headers"]["content-type"]
        .as_str()
        .is_some_and(|c| c.contains("json"));
    if json { "exact" } else { "structural" }.into()
}

fn bodies(v: &Value) -> Vec<String> {
    match &v["http"]["body"] {
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b.as_str().map(str::to_string))
            .collect(),
        Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// Compares one golden with what the converted side did.
pub fn compare(golden: &Value, ours: &Value) -> Outcome {
    let id = golden["id"].as_str().unwrap_or_default().to_string();
    let mode = mode_of(golden);
    let mut reasons = Vec::new();
    match mode.as_str() {
        "structural" | "exact" => {
            let (g, o) = (&golden["http"]["status"], &ours["http"]["status"]);
            if g != o {
                reasons.push(format!("status {o}, not {g}"));
            }
            let (gb, ob) = (bodies(golden), bodies(ours));
            if mode == "exact" {
                if gb != ob {
                    reasons.push("the body differs".into());
                }
            } else {
                if gb.len() != ob.len() {
                    reasons.push(format!(
                        "{} element(s) where the golden has {}",
                        ob.len(),
                        gb.len()
                    ));
                }
                for (i, (g, o)) in gb.iter().zip(&ob).enumerate() {
                    let (_, gtext, glinks) = shape(g);
                    let (_, otext, olinks) = shape(o);
                    if gtext != otext {
                        reasons.push(format!("element {}: text “{otext}”, not “{gtext}”", i + 1));
                    }
                    if glinks != olinks {
                        reasons.push(format!(
                            "element {}: links {olinks:?}, not {glinks:?}",
                            i + 1
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    // Effects count in every mode where the golden recorded them.
    let mails = |v: &Value| -> Vec<(Value, Value, Value)> {
        v["mail"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| (m["to"].clone(), m["subject"].clone(), m["message"].clone()))
            .collect()
    };
    if mails(golden) != mails(ours) {
        reasons.push(format!(
            "{} mail(s) where the golden sent {}, or they differ",
            mails(ours).len(),
            mails(golden).len()
        ));
    }
    let hosts = |v: &Value| -> Vec<String> {
        let mut h: Vec<String> = v["egress"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["host"].as_str().map(str::to_string))
            .collect();
        h.sort();
        h.dedup();
        h
    };
    if hosts(golden) != hosts(ours) {
        reasons.push(format!(
            "outgoing hosts {:?}, not {:?}",
            hosts(ours),
            hosts(golden)
        ));
    }
    Outcome {
        id,
        mode,
        passed: reasons.is_empty(),
        waived: None,
        reasons,
    }
}

/// Scores outcomes, applying waivers (golden id → reason).
pub fn score(mut outcomes: Vec<Outcome>, waivers: &BTreeMap<String, String>) -> Score {
    for o in &mut outcomes {
        if let Some(why) = waivers.get(&o.id) {
            o.waived = Some(why.clone());
        }
    }
    let total = outcomes.len();
    let waived = outcomes.iter().filter(|o| o.waived.is_some()).count();
    let passed = outcomes
        .iter()
        .filter(|o| o.passed && o.waived.is_none())
        .count();
    let failed = outcomes
        .iter()
        .filter(|o| !o.passed && o.waived.is_none())
        .count();
    let percent = if total == 0 {
        100.0
    } else {
        (passed as f64 * 1000.0 / total as f64).round() / 10.0
    };
    Score {
        total,
        passed,
        waived,
        failed,
        percent,
        outcomes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn golden(body: &str) -> Value {
        json!({ "id": "t", "http": { "status": 200, "body": [body], "headers": {} }, "mail": [], "egress": [] })
    }

    #[test]
    fn structural_compares_text_and_links_not_classes() {
        let g = golden(
            r##"<div id="toc_container" class="no_bullets"><p class="toc_title">Contents</p><ul><li><a href="#a">A</a></li></ul></div>"##,
        );
        let same = golden(
            r##"<div class="toc"><p>Contents</p><ul class="x"><li><a href="#a">A</a></li></ul></div>"##,
        );
        assert!(
            compare(&g, &same).passed,
            "{:?}",
            compare(&g, &same).reasons
        );
        let other = golden(r##"<div><p>Contents</p><ul><li><a href="#b">A</a></li></ul></div>"##);
        assert!(!compare(&g, &other).passed);
        let title = golden("<title>Opening night (Press) – Harbour</title>");
        let broken = golden("<title>Opening night – Harbour</title>");
        let o = compare(&title, &broken);
        assert!(
            !o.passed && o.reasons[0].contains("Opening night – Harbour"),
            "{:?}",
            o.reasons
        );
        let missing =
            json!({ "id": "t", "http": { "status": 200, "body": [] }, "mail": [], "egress": [] });
        assert!(!compare(&title, &missing).passed);
    }

    #[test]
    fn selection_matches_the_runners() {
        let html = r##"<html><head><title>T – S</title></head><body><div id="toc_container" class="a"><div>x</div><p>y</p></div><h2 class="h">One</h2><h2>Two</h2></body></html>"##;
        assert_eq!(select(html, "title"), ["<title>T – S</title>"]);
        assert_eq!(
            select(html, "#toc_container"),
            [r#"<div id="toc_container" class="a"><div>x</div><p>y</p></div>"#]
        );
        assert_eq!(select(html, "h2").len(), 2);
        assert_eq!(select(html, "h2.h"), [r#"<h2 class="h">One</h2>"#]);
        assert_eq!(select(html, ".h").len(), 1);
        assert!(select(html, "#nope").is_empty());
    }

    #[test]
    fn effects_and_scores() {
        let g = json!({ "id": "digest", "mail": [{ "to": ["a@b.c"], "subject": "Hi", "message": "x" }], "egress": [{ "host": "api.example" }] });
        assert_eq!(mode_of(&g), "effect");
        assert!(compare(&g, &g).passed);
        let none = json!({ "id": "digest", "mail": [], "egress": [] });
        let o = compare(&g, &none);
        assert_eq!(o.reasons.len(), 2);
        let s = score(
            vec![
                compare(&g, &g),
                o.clone(),
                Outcome {
                    id: "w".into(),
                    ..o
                },
            ],
            &BTreeMap::from([("w".into(), "admin HTML".into())]),
        );
        assert_eq!(
            (s.total, s.passed, s.failed, s.waived, s.percent),
            (3, 1, 1, 1, 33.3)
        );
    }
}
