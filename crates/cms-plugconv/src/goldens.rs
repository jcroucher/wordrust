//! Golden normalisation (E16c-10, `docs/migration/plugins.md` §3.4): what
//! the oracle recorded, with everything that varies run to run (or between
//! WordPress and the converted module) replaced, so two recordings of the
//! same behaviour compare equal.
//!
//! - **Time**: date-times → `<T>` (the zero date stays: it means "unset").
//! - **Secrets and randomness**: nonces → `<nonce>`.
//! - **Origin**: the oracle's site address → `<site>`.
//! - **IDs**: row ids in DB diffs → `<id:post:1>`, numbered by first
//!   appearance, the same symbol wherever the id appears (posts, the
//!   `post_id` of meta, `post_parent`, …).
//! - **HTML**: comments, `<script>` and `<style>` dropped; whitespace
//!   collapsed.
//! - **Email**: `Message-ID` and `Date` headers dropped; line endings `\n`.
//! - **JSON**: object keys sorted.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

/// The oracle's site address (`tools/oracle/run.sh`).
pub const ORACLE_SITE: &str = "http://wordpress";

static DATETIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?",
    )
    .expect("static regex")
});
static NONCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(_wpnonce=|_ajax_nonce=|nonce["']?\s*[:=]\s*["']?|name="_wpnonce" value=")[0-9a-f]{10}"#,
    )
    .expect("static regex")
});
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<script\b.*?</script>|<style\b.*?</style>|<!--.*?-->").expect("static regex")
});
static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("static regex"));

/// Which id family a DB column holds, by table and column.
fn id_kind(table: &str, column: &str) -> Option<&'static str> {
    Some(match (table, column) {
        ("posts", "ID")
        | (_, "post_id")
        | ("posts", "post_parent")
        | ("comments", "comment_post_ID") => "post",
        ("postmeta", "meta_id") => "postmeta",
        ("options", "option_id") => "option",
        ("users", "ID") | ("posts", "post_author") | (_, "user_id") => "user",
        ("usermeta", "umeta_id") => "usermeta",
        ("terms", "term_id") | ("term_taxonomy", "term_id") | ("termmeta", "term_id") => "term",
        ("term_taxonomy", "term_taxonomy_id") | ("term_relationships", "term_taxonomy_id") => {
            "term_taxonomy"
        }
        ("term_relationships", "object_id") => "post",
        ("termmeta", "meta_id") => "termmeta",
        ("comments", "comment_ID") | ("commentmeta", "comment_id") => "comment",
        ("commentmeta", "meta_id") => "commentmeta",
        _ => return None,
    })
}

/// The primary key's family, for the `key` of a changed row.
fn key_kind(table: &str) -> Option<&'static str> {
    Some(match table {
        "posts" => "post",
        "postmeta" => "postmeta",
        "options" => "option",
        "users" => "user",
        "usermeta" => "usermeta",
        "terms" => "term",
        "term_taxonomy" => "term_taxonomy",
        "termmeta" => "termmeta",
        "comments" => "comment",
        "commentmeta" => "commentmeta",
        _ => return None,
    })
}

#[derive(Default)]
struct Ids(
    BTreeMap<(&'static str, String), usize>,
    BTreeMap<&'static str, usize>,
);

impl Ids {
    fn symbol(&mut self, kind: &'static str, raw: &str) -> String {
        if raw.is_empty() || raw == "0" {
            return raw.to_string();
        }
        let next = self.1.entry(kind).or_insert(0);
        let n = *self.0.entry((kind, raw.to_string())).or_insert_with(|| {
            *next += 1;
            *next
        });
        format!("<id:{kind}:{n}>")
    }
}

/// A string with time, nonces and the origin replaced; HTML tidied.
pub fn text(s: &str) -> String {
    let s = s.replace(ORACLE_SITE, "<site>");
    let s = DATETIME.replace_all(&s, |c: &regex::Captures| {
        if &c[1] == "0000" {
            c[0].to_string()
        } else {
            "<T>".to_string()
        }
    });
    let s = NONCE.replace_all(&s, "${1}<nonce>");
    if s.contains('<') && s.contains('>') {
        let s = SCRIPT.replace_all(&s, "");
        SPACE.replace_all(s.trim(), " ").replace("> <", "><")
    } else {
        s.replace("\r\n", "\n")
    }
}

fn sorted(v: Value, f: &mut impl FnMut(&str, Value) -> Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<(String, Value)> = m.into_iter().collect();
            keys.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                keys.into_iter()
                    .map(|(k, v)| {
                        let v = f(&k, v);
                        (k, sorted(v, f))
                    })
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(a) => Value::Array(a.into_iter().map(|v| sorted(v, f)).collect()),
        Value::String(s) => Value::String(text(&s)),
        other => other,
    }
}

/// A golden, normalised.
pub fn normalise(golden: &Value) -> Value {
    let mut g = golden.clone();
    let mut ids = Ids::default();
    // DB rows first, so ids number in a stable order: tables by name, rows
    // as recorded.
    if let Some(db) = g.get_mut("db").and_then(Value::as_object_mut) {
        let mut tables: Vec<String> = db.keys().cloned().collect();
        tables.sort();
        for table in tables {
            let Some(d) = db.get_mut(&table) else {
                continue;
            };
            for part in ["added", "removed", "changed"] {
                for row in d[part].as_array_mut().into_iter().flatten() {
                    if part == "changed" {
                        if let (Some(kind), Some(k)) =
                            (key_kind(&table), row["key"].as_str().map(str::to_string))
                        {
                            row["key"] = Value::String(ids.symbol(kind, &k));
                        }
                        for side in ["before", "after"] {
                            symbolise(&table, &mut row[side], &mut ids);
                        }
                    } else {
                        symbolise(&table, row, &mut ids);
                    }
                }
            }
        }
    }
    // Email headers that differ per message.
    for m in g
        .get_mut("mail")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(h) = m.get_mut("headers").and_then(Value::as_array_mut) {
            h.retain(|l| {
                let l = l.as_str().unwrap_or_default().to_ascii_lowercase();
                !(l.starts_with("message-id:") || l.starts_with("date:"))
            });
        }
    }
    sorted(g, &mut |_, v| v)
}

fn symbolise(table: &str, row: &mut Value, ids: &mut Ids) {
    let Some(obj) = row.as_object_mut() else {
        return;
    };
    let mut cols: Vec<String> = obj.keys().cloned().collect();
    cols.sort();
    for c in cols {
        if let Some(kind) = id_kind(table, &c)
            && let Some(v) = obj.get(&c).and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
        {
            obj.insert(c, Value::String(ids.symbol(kind, &v)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn varying_parts_are_replaced() {
        assert_eq!(
            text("at 2026-10-26 15:58:45 or 2026-10-26T15:58:45+00:00"),
            "at <T> or <T>"
        );
        assert_eq!(
            text("never 0000-00-00 00:00:00"),
            "never 0000-00-00 00:00:00"
        );
        assert_eq!(
            text("<a href=\"http://wordpress/x?_wpnonce=0123abcdef\">x</a>"),
            "<a href=\"<site>/x?_wpnonce=<nonce>\">x</a>"
        );
        assert_eq!(
            text("<p>\n  a  <script>x()</script><!-- c --> b\n</p>"),
            "<p> a b </p>"
        );
    }

    #[test]
    fn ids_are_symbols_wherever_they_appear() {
        let g = json!({
            "id": "s",
            "db": {
                "posts": { "added": [{ "ID": "7", "post_author": "1", "post_date": "2026-10-26 15:58:45", "guid": "http://wordpress/?p=7" }], "changed": [], "removed": [] },
                "postmeta": { "added": [{ "meta_id": "40", "post_id": "7", "meta_key": "k" }], "changed": [{ "key": "41", "before": {}, "after": {} }], "removed": [] },
            },
        });
        let n = normalise(&g);
        let post = &n["db"]["posts"]["added"][0];
        assert_eq!(post["ID"], "<id:post:1>");
        assert_eq!(post["post_author"], "<id:user:1>");
        assert_eq!(post["post_date"], "<T>");
        assert_eq!(post["guid"], "<site>/?p=7");
        assert_eq!(n["db"]["postmeta"]["added"][0]["post_id"], "<id:post:1>");
        assert_eq!(n["db"]["postmeta"]["changed"][0]["key"], "<id:postmeta:2>");
        // Two runs with other raw ids (and times) normalise equal.
        let mut other = g.clone();
        other["db"]["posts"]["added"][0]["ID"] = json!("9");
        other["db"]["posts"]["added"][0]["post_date"] = json!("2026-10-27 01:00:00");
        other["db"]["postmeta"]["added"][0]["post_id"] = json!("9");
        assert_eq!(normalise(&other)["db"]["postmeta"], n["db"]["postmeta"]);
        assert_eq!(
            normalise(&other)["db"]["posts"]["added"][0]["ID"],
            "<id:post:1>"
        );
    }

    #[test]
    fn email_and_keys() {
        let g = json!({ "mail": [{ "headers": ["Date: x", "Reply-To: a@b.c", "Message-ID: <1@x>"], "message": "a\r\nb" }], "b": 1, "a": 2 });
        let n = normalise(&g);
        assert_eq!(n["mail"][0]["headers"], json!(["Reply-To: a@b.c"]));
        assert_eq!(n["mail"][0]["message"], "a\nb");
        assert_eq!(
            serde_json::to_string(&n).unwrap().find("\"a\""),
            Some(1),
            "keys sorted"
        );
    }
}
