//! What the agent may see of text that comes from the running site (logs, job
//! errors, anything the quarantined reader gets): secrets as the log view
//! redacts them ([`cms_core::diagnostics::redact`]), plus personal data
//! patterns (E12-12): email addresses, phone numbers and IP addresses. Names
//! don't follow a pattern, so text from the site also loses every value the
//! site itself holds as personal ([`known_values`]): its `pii` fields and its
//! users' names and addresses.

use std::sync::LazyLock;

use regex::Regex;

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"(?i)\b[a-z0-9._%+-]+@[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,}\b",
            "[email]",
        ),
        (r"\b(\d{1,3}\.){3}\d{1,3}\b", "[ip]"),
        // IPv6, compressed (`2001:db8::1`) or full; a time (`12:30:45`)
        // has too few colons to match.
        (
            r"(?i)\b[0-9a-f]{1,4}(:[0-9a-f]{1,4})*::([0-9a-f]{1,4}(:[0-9a-f]{1,4})*)?\b",
            "[ip]",
        ),
        (r"(?i)\b([0-9a-f]{1,4}:){3,7}[0-9a-f]{1,4}\b", "[ip]"),
        // A phone number: a + or a digit, then 8+ more digits with the usual
        // separators. Ids and timestamps are digits only, so they stay.
        (r"(\+\d[\d\s().-]{7,}\d|\(\d{2,4}\)[\d\s.-]{6,}\d|\b\d{2,4}[\s.-]\d{3,4}[\s.-]\d{3,4}\b)", "[phone]"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).expect("redaction patterns compile"), r))
    .collect()
});

/// `text` with secrets and personal data replaced.
pub fn redact(text: &str) -> String {
    redact_counted(text).0
}

/// [`redact`], and how many replacements it made (for the data-exposure
/// panel).
pub fn redact_counted(text: &str) -> (String, usize) {
    let mut out = cms_core::diagnostics::redact(text);
    let mut n = out.matches("[redacted").count()
        - text
            .matches("[redacted")
            .count()
            .min(out.matches("[redacted").count());
    for (re, with) in PATTERNS.iter() {
        n += re.find_iter(&out).count();
        out = re.replace_all(&out, *with).into_owned();
    }
    (out, n)
}

/// The site's personal values that occur in `text` (case-insensitive): any
/// value of a text-like `pii` field of `types` (production's), and users'
/// emails and display names. Asked of the database, which scans each `pii`
/// column once; the diagnose tools are rare and their text is small.
pub async fn known_values(
    pool: &sqlx::PgPool,
    types: &cms_core::types::TypeRegistry,
    text: &str,
) -> anyhow::Result<Vec<String>> {
    use cms_schema::model::{Storage, storage};
    let mut found: Vec<String> = sqlx::query_scalar(
        "SELECT v FROM (SELECT email AS v FROM users UNION SELECT display_name FROM users) u
          WHERE length(v) >= 3 AND strpos(lower($1), lower(v)) > 0 LIMIT 200",
    )
    .bind(text)
    .fetch_all(pool)
    .await?;
    for ty in types.content_types() {
        let table = ty.table();
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(&table)
            .fetch_one(pool)
            .await?;
        if !exists {
            continue;
        }
        for (name, field) in &ty.fields {
            if !field.pii() {
                continue;
            }
            let Storage::Column {
                column,
                sql_type: "text",
            } = storage(ty, name, field)
            else {
                continue;
            };
            // Table and column names come from validated schema ids.
            let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT DISTINCT \"{column}\" FROM \"{table}\"
                  WHERE length(\"{column}\") >= 3 AND strpos(lower($1), lower(\"{column}\")) > 0
                  LIMIT 200"
            )))
            .bind(text)
            .fetch_all(pool)
            .await?;
            found.extend(rows);
        }
    }
    // Longest first, so a full name goes before a part of it.
    found.sort_by_key(|v| std::cmp::Reverse(v.len()));
    found.dedup();
    Ok(found)
}

/// Replaces each of `values` in `text` (case-insensitive) with `[pii]`.
pub fn without(text: &str, values: &[String]) -> (String, usize) {
    let mut out = text.to_string();
    let mut n = 0;
    for v in values {
        let re = Regex::new(&format!("(?i){}", regex::escape(v))).expect("an escaped literal");
        n += re.find_iter(&out).count();
        out = re.replace_all(&out, "[pii]").into_owned();
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_data_and_secrets_go() {
        let text = "mail to zelda.canary@victim.example failed from 203.0.113.9 and 2001:db8::1:2:3, \
                    call +61 400 123 456 or (02) 9876 5432; token=abc123; job 01a1527f-34ad-753a \
                    at 1800000000000 row 42";
        let (out, n) = redact_counted(text);
        for gone in [
            "zelda",
            "203.0.113.9",
            "2001:db8",
            "400 123",
            "9876",
            "abc123",
        ] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        for kept in ["01a1527f-34ad-753a", "1800000000000", "row 42", "mail to"] {
            assert!(out.contains(kept), "{kept} lost in {out}");
        }
        assert!(n >= 5, "{n}: {out}");
    }
}
