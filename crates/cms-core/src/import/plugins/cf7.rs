//! Contact Form 7 and Flamingo (E16c-07, `docs/migration/plugins.md` §6.5):
//! CF7 forms → forms here ([`crate::forms`]), their mails with mail-tags
//! translated, and Flamingo's stored messages → submissions of those forms.
//!
//! Form tags map per §6.5: text-like fields, select/checkbox/radio, the
//! acceptance box, files. `quiz` and captcha tags are reported (the forms
//! here use a honeypot and a time trap instead); unknown tags are reported.
//! JavaScript settings (`on_sent_ok`, …) and Flamingo's contact list are
//! reported.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use cms_wp::dump::Dump;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Item, php_json, template_literal};

/// A converted form (the `core.form` fields).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Form {
    /// The CF7 form's post id and slug (Flamingo channels and shortcodes
    /// refer to them).
    pub wp_id: u64,
    pub wp_slug: String,
    pub title: String,
    /// `[{name, type, label, required, options, multiple, min, max, default,
    /// placeholder, max_bytes, file_types}]`.
    pub fields: Vec<Value>,
    pub submit_label: String,
    /// `[{to, from, subject, body, html, reply_to, attach}]`.
    pub mail: Vec<Value>,
}

impl Form {
    /// The form to create here ([`crate::forms::save`]). Messages keep the
    /// defaults (CF7's custom messages are reported).
    pub fn input(&self) -> Result<crate::forms::FormInput, String> {
        serde_json::from_value(json!({
            "slug": crate::slug::slugify(&self.wp_slug).unwrap_or_else(|| format!("form-{}", self.wp_id)),
            "title": self.title,
            "fields": self.fields,
            "submit_label": self.submit_label,
            "mail": self.mail,
            "origin": format!("cf7:{}", self.wp_id),
        }))
        .map_err(|e| format!("form {}: {e}", self.title))
    }
}

/// A converted stored message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Submission {
    pub wp_id: u64,
    /// The CF7 form's slug (`contact-form-1`), when the channel names one.
    pub form_slug: Option<String>,
    pub data: BTreeMap<String, String>,
    pub from_email: String,
    pub submitted_at: String,
    pub remote_ip: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cf7 {
    pub forms: Vec<Form>,
    pub submissions: Vec<Submission>,
    #[serde(skip)]
    pub items: Vec<Item>,
}

/// `your-name` → `your_name`.
pub fn field_name(s: &str) -> String {
    super::cpt_acf::name(s)
}

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\[([a-z_]+)(\*?)((?:\s+(?:"[^"]*"|[^\s\]]+))*)\s*\]"#).expect("static regex")
});
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<label>\s*([^<\[]*?)\s*\[").expect("static regex"));
static MAILTAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([_a-z][a-z0-9_-]*)\]").expect("static regex"));

/// Options of a tag: (`name`, quoted values, `key:value` flags).
fn tag_parts(args: &str) -> (String, Vec<String>, BTreeMap<String, String>, Vec<String>) {
    let mut name = String::new();
    let mut values = Vec::new();
    let mut flags = BTreeMap::new();
    let mut bare = Vec::new();
    let re = Regex::new(r#""([^"]*)"|(\S+)"#).expect("static regex");
    for c in re.captures_iter(args) {
        if let Some(q) = c.get(1) {
            values.push(q.as_str().to_string());
        } else if let Some(w) = c.get(2) {
            let w = w.as_str();
            if let Some((k, v)) = w.split_once(':') {
                flags.insert(k.to_string(), v.to_string());
            } else if name.is_empty() {
                name = w.to_string();
            } else {
                bare.push(w.to_string());
            }
        }
    }
    (name, values, flags, bare)
}

/// Translates mail-tags in `t`. Unknown special tags are listed.
pub fn mail_template(t: &str, fields: &[String], unknown: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut last = 0;
    for c in MAILTAG.captures_iter(t) {
        let m = c.get(0).expect("whole match");
        out.push_str(&template_literal(&t[last..m.start()]));
        last = m.end();
        let tag = &c[1];
        let fname = field_name(tag);
        out.push_str(&match tag {
            "_site_title" => "{{ site.title }}".into(),
            "_site_url" => "{{ site.url }}".into(),
            "_site_admin_email" => "{{ site.admin_email }}".into(),
            "_date" | "_time" => "{{ submitted_at }}".into(),
            "_remote_ip" => "{{ meta.remote_ip }}".into(),
            "_url" | "_post_url" => "{{ meta.url }}".into(),
            "_post_title" => "{{ meta.page_title }}".into(),
            _ if fields.contains(&fname) => format!("{{{{ fields.{fname} }}}}"),
            other => {
                unknown.push(other.to_string());
                m.as_str().to_string()
            }
        });
    }
    out.push_str(&template_literal(&t[last..]));
    out
}

/// Reads CF7 forms and Flamingo messages from the dump.
pub fn read(dump: &Dump) -> Cf7 {
    let mut out = Cf7::default();
    let meta = dump.postmeta();
    let get = |id: u64, key: &str| -> Option<String> {
        meta.get(&id)
            .and_then(|m| m.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()))
    };
    for p in dump
        .rows("posts")
        .iter()
        .filter(|r| r["post_type"].as_deref() == Some("wpcf7_contact_form"))
    {
        let Some(id) = p["ID"].as_deref().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let title = p["post_title"].clone().unwrap_or_default();
        let slug = p["post_name"].clone().unwrap_or_default();
        let src = get(id, "_form").unwrap_or_default();
        let mut fields = Vec::new();
        let mut submit = "Send".to_string();
        let labels: Vec<(usize, String)> = LABEL
            .captures_iter(&src)
            .map(|c| (c.get(0).map_or(0, |m| m.end()), c[1].trim().to_string()))
            .collect();
        for c in TAG.captures_iter(&src) {
            let kind = &c[1];
            let required = &c[2] == "*";
            let (name, values, flags, bare) = tag_parts(&c[3]);
            let at = c.get(0).map_or(0, |m| m.start());
            let label = labels
                .iter()
                .find(|(end, _)| end.saturating_sub(1) == at)
                .map(|(_, l)| l.clone())
                .unwrap_or_default();
            let src_name = format!("form {title}: [{kind} {name}]");
            let base = |ty: &str| json!({ "name": field_name(&name), "type": ty, "label": if label.is_empty() { name.replace('-', " ") } else { label.clone() }, "required": required });
            let mut f = match kind {
                "text" | "email" | "url" | "tel" | "number" | "range" | "date" | "textarea" => {
                    let mut f = base(kind);
                    // Number bounds and lengths are numbers here; a date's
                    // bounds have no counterpart (reported below).
                    for k in ["min", "max"] {
                        match flags.get(k) {
                            Some(v) if matches!(kind, "number" | "range") => {
                                if let Ok(n) = v.parse::<f64>() {
                                    f[k] = json!(n);
                                }
                            }
                            Some(v) => out.items.push(Item::reported(
                                "cf7",
                                format!("form {title}: {k}:{v} on [{kind} {name}]"),
                                "date bounds aren't checked here",
                            )),
                            None => {}
                        }
                    }
                    for k in ["minlength", "maxlength"] {
                        if let Some(n) = flags.get(k).and_then(|v| v.parse::<u32>().ok()) {
                            f[k] = json!(n);
                        }
                    }
                    if let Some(d) = values.first() {
                        f["default"] = json!(d);
                    }
                    f
                }
                "select" | "checkbox" | "radio" => {
                    let mut f = base(kind);
                    f["options"] = json!(values);
                    f["multiple"] =
                        json!(kind == "checkbox" || bare.iter().any(|b| b == "multiple"));
                    f
                }
                "acceptance" => {
                    let text = src[c.get(0).map_or(0, |m| m.end())..]
                        .split("[/acceptance]")
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let mut f = base("consent");
                    f["label"] = json!(text);
                    f["required"] = json!(true);
                    f
                }
                "file" => {
                    let mut f = base("file");
                    f["max_bytes"] = json!(
                        flags
                            .get("limit")
                            .map(|l| parse_size(l))
                            .unwrap_or(1024 * 1024)
                    );
                    f["file_types"] = json!(
                        flags
                            .get("filetypes")
                            .map(|t| t.split('|').map(str::to_string).collect::<Vec<_>>())
                            .unwrap_or_default()
                    );
                    f
                }
                "submit" => {
                    if let Some(v) = values.first() {
                        submit = v.clone();
                    }
                    continue;
                }
                "quiz" => {
                    out.items.push(Item::reported(
                        "cf7",
                        src_name,
                        "quiz questions are replaced by the honeypot and time trap every form has",
                    ));
                    continue;
                }
                "recaptcha" | "turnstile" | "hcaptcha" => {
                    out.items.push(Item::reported("cf7", src_name, "captcha services aren't migrated (the honeypot and time trap stand in); its keys would be secrets to re-enter"));
                    continue;
                }
                other => {
                    out.items.push(Item::reported(
                        "cf7",
                        src_name,
                        format!("the “{other}” tag has no counterpart"),
                    ));
                    continue;
                }
            };
            if f["name"] == "" {
                f["name"] = json!(format!("field_{}", fields.len() + 1));
            }
            out.items.push(Item::mapped(
                "cf7",
                src_name,
                format!(
                    "field {} ({})",
                    f["name"].as_str().unwrap_or_default(),
                    f["type"].as_str().unwrap_or_default()
                ),
            ));
            fields.push(f);
        }
        let names: Vec<String> = fields
            .iter()
            .filter_map(|f| f["name"].as_str().map(str::to_string))
            .collect();
        let mut mail = Vec::new();
        let mut unknown = Vec::new();
        for key in ["_mail", "_mail_2"] {
            let Some(m) = get(id, key).and_then(|v| php_json(&v)) else {
                continue;
            };
            if key == "_mail_2" && !(m["active"] == true || m["active"] == 1 || m["active"] == "1")
            {
                continue;
            }
            let which = if key == "_mail" { "mail" } else { "mail (2)" };
            mail.push(json!({
                "to": mail_template(m["recipient"].as_str().unwrap_or_default(), &names, &mut unknown),
                "subject": mail_template(m["subject"].as_str().unwrap_or_default(), &names, &mut unknown),
                "body": mail_template(m["body"].as_str().unwrap_or_default(), &names, &mut unknown),
                "html": m["use_html"] == true || m["use_html"] == 1 || m["use_html"] == "1",
            }));
            out.items.push(Item::mapped(
                "cf7",
                format!("form {title}: {which}"),
                "an email template on submission",
            ));
            if m["sender"].as_str().is_some_and(|v| !v.trim().is_empty()) {
                out.items.push(Item::reported(
                    "cf7",
                    format!("form {title}: {which} sender"),
                    "mail comes from the site's own address",
                ));
            }
            for (part, what) in [
                (
                    "additional_headers",
                    "extra headers (Reply-To, Cc, …) aren't sent",
                ),
                (
                    "attachments",
                    "files aren't attached: they stay with the submission, in private media",
                ),
            ] {
                if m[part].as_str().is_some_and(|v| !v.trim().is_empty()) {
                    out.items.push(Item::reported(
                        "cf7",
                        format!("form {title}: {which} {part}"),
                        what,
                    ));
                }
            }
        }
        unknown.sort();
        unknown.dedup();
        for u in unknown {
            out.items.push(Item::reported(
                "cf7",
                format!("form {title}: mail-tag [{u}]"),
                "no counterpart: kept as written",
            ));
        }
        if let Some(extra) = get(id, "_additional_settings").filter(|s| !s.trim().is_empty()) {
            for line in extra.lines().filter(|l| !l.trim().is_empty()) {
                let key = line.split(':').next().unwrap_or_default().trim();
                out.items.push(Item::reported(
                    "cf7",
                    format!("form {title}: setting {key}"),
                    if key.starts_with("on_") {
                        "a JavaScript hook: not migrated"
                    } else {
                        "no counterpart"
                    },
                ));
            }
        }
        if get(id, "_messages").is_some() {
            out.items.push(Item::reported(
                "cf7",
                format!("form {title}: custom messages"),
                "the forms here use their own messages",
            ));
        }
        out.items.push(Item::mapped(
            "cf7",
            format!("form {title}"),
            format!("a form with {} field(s)", fields.len()),
        ));
        out.forms.push(Form {
            wp_id: id,
            wp_slug: slug,
            title,
            fields,
            submit_label: submit,
            mail,
        });
    }

    // Flamingo: channel terms name the form.
    let terms: BTreeMap<String, String> = dump
        .rows("terms")
        .iter()
        .filter_map(|r| Some((r.get("term_id")?.clone()?, r.get("slug")?.clone()?)))
        .collect();
    let tt: BTreeMap<String, String> = dump
        .rows("term_taxonomy")
        .iter()
        .filter(|r| {
            r.get("taxonomy").cloned().flatten().as_deref() == Some("flamingo_inbound_channel")
        })
        .filter_map(|r| {
            Some((
                r.get("term_taxonomy_id")?.clone()?,
                terms.get(r.get("term_id")?.as_deref()?)?.clone(),
            ))
        })
        .collect();
    let channel: BTreeMap<String, String> = dump
        .rows("term_relationships")
        .iter()
        .filter_map(|r| {
            Some((
                r.get("object_id")?.clone()?,
                tt.get(r.get("term_taxonomy_id")?.as_deref()?)?.clone(),
            ))
        })
        .collect();
    for p in dump.rows("posts").iter() {
        let ty = p["post_type"].as_deref().unwrap_or_default();
        let Some(id) = p["ID"].as_deref().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        if ty == "flamingo_contact" {
            out.items.push(Item::reported(
                "flamingo",
                format!("contact {id}"),
                "Flamingo's address book isn't imported; submissions keep their sender",
            ));
            continue;
        }
        if ty != "flamingo_inbound" {
            continue;
        }
        let mut data = BTreeMap::new();
        for (k, v) in meta.get(&id).into_iter().flatten() {
            if let Some(name) = k.strip_prefix("_field_") {
                data.insert(field_name(name), v.clone());
            }
        }
        let m = get(id, "_meta")
            .and_then(|v| php_json(&v))
            .unwrap_or(Value::Null);
        let form_slug = channel.get(&id.to_string()).cloned();
        let known = form_slug
            .as_deref()
            .is_some_and(|s| out.forms.iter().any(|f| f.wp_slug == s));
        out.items.push(if known {
            Item::mapped(
                "flamingo",
                format!("message {id}"),
                format!("a submission of {}", form_slug.clone().unwrap_or_default()),
            )
        } else {
            Item::mapped(
                "flamingo",
                format!("message {id}"),
                "a submission with no form here (kept, under “Imported messages”)",
            )
        });
        out.submissions.push(Submission {
            wp_id: id,
            form_slug,
            data,
            from_email: get(id, "_from_email").unwrap_or_default(),
            submitted_at: p["post_date_gmt"].clone().unwrap_or_default(),
            remote_ip: m["remote_ip"].as_str().map(str::to_string),
        });
    }
    out
}

/// `1mb` → bytes.
fn parse_size(s: &str) -> u64 {
    let l = s.to_ascii_lowercase();
    let (n, mul) = if let Some(n) = l.strip_suffix("mb") {
        (n, 1024 * 1024)
    } else if let Some(n) = l.strip_suffix("kb") {
        (n, 1024)
    } else {
        (l.as_str(), 1)
    };
    n.trim().parse::<u64>().unwrap_or(1) * mul
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_tags_translate() {
        let mut unknown = Vec::new();
        let names = vec!["your_name".to_string()];
        assert_eq!(
            mail_template(
                "[_site_title] from [your-name] [_foo]",
                &names,
                &mut unknown
            ),
            "{{ site.title }} from {{ fields.your_name }} [_foo]"
        );
        assert_eq!(unknown, ["_foo"]);
        // Template syntax in the source is text, not code.
        assert_eq!(
            mail_template("{{ 7*7 }} {% x %}", &names, &mut unknown),
            "{{ \"{\" }}{{ \"{\" }} 7*7 }} {{ \"{\" }}% x %}"
        );
        assert_eq!(parse_size("1mb"), 1024 * 1024);
    }
}
