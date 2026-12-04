//! Email templates (E09b-02): minijinja, one subject, a plain-text body and an
//! optional HTML body per message.
//!
//! A template named `core.password-reset` is three files:
//! `core.password-reset.subject`, `core.password-reset.txt` and
//! `core.password-reset.html`. Lookup order, per file:
//!
//! 1. the active theme's `email/` directory (a theme override wins);
//! 2. core's built-ins (`crates/cms-core/templates/email/`): `core.*`, and
//!    `events.rsvp-confirmation` for the reference events module.
//!
//! Undefined variables are errors (strict mode), so a typo fails the render
//! instead of sending a blank. [`check_theme`] renders a theme's overrides of
//! the built-ins against sample data, for the release build. HTML is
//! auto-escaped; text and subjects are not.

use std::path::Path;

use minijinja::{Environment, UndefinedBehavior};
use serde_json::{Value, json};

/// The core templates. Each entry is (name, subject, text, html).
const BUILTINS: &[(&str, &str, &str, &str)] = &[
    (
        "core.password-reset",
        include_str!("../../templates/email/core.password-reset.subject"),
        include_str!("../../templates/email/core.password-reset.txt"),
        include_str!("../../templates/email/core.password-reset.html"),
    ),
    (
        "core.verify-email",
        include_str!("../../templates/email/core.verify-email.subject"),
        include_str!("../../templates/email/core.verify-email.txt"),
        include_str!("../../templates/email/core.verify-email.html"),
    ),
    (
        "core.user-invite",
        include_str!("../../templates/email/core.user-invite.subject"),
        include_str!("../../templates/email/core.user-invite.txt"),
        include_str!("../../templates/email/core.user-invite.html"),
    ),
    (
        "core.test",
        include_str!("../../templates/email/core.test.subject"),
        include_str!("../../templates/email/core.test.txt"),
        include_str!("../../templates/email/core.test.html"),
    ),
    // A form's mail (crate::forms): the form renders its own subject and
    // body; this wraps them.
    (
        "core.form-mail",
        include_str!("../../templates/email/core.form-mail.subject"),
        include_str!("../../templates/email/core.form-mail.txt"),
        include_str!("../../templates/email/core.form-mail.html"),
    ),
    // Orders (crate::commerce::orders): to the customer, and to the store.
    (
        "commerce.order-confirmation",
        include_str!("../../templates/email/commerce.order-confirmation.subject"),
        include_str!("../../templates/email/commerce.order-confirmation.txt"),
        include_str!("../../templates/email/commerce.order-confirmation.html"),
    ),
    (
        "commerce.order-notify",
        include_str!("../../templates/email/commerce.order-notify.subject"),
        include_str!("../../templates/email/commerce.order-notify.txt"),
        include_str!("../../templates/email/commerce.order-notify.html"),
    ),
    (
        "commerce.order-shipped",
        include_str!("../../templates/email/commerce.order-shipped.subject"),
        include_str!("../../templates/email/commerce.order-shipped.txt"),
        include_str!("../../templates/email/commerce.order-shipped.html"),
    ),
    (
        "commerce.order-refunded",
        include_str!("../../templates/email/commerce.order-refunded.subject"),
        include_str!("../../templates/email/commerce.order-refunded.txt"),
        include_str!("../../templates/email/commerce.order-refunded.html"),
    ),
    // The default for the reference events module's RSVP confirmation (the
    // M0.5 slice). Kept in core rather than the default theme so the site
    // repo `cms init` creates stays unchanged.
    (
        "events.rsvp-confirmation",
        include_str!("../../templates/email/events.rsvp-confirmation.subject"),
        include_str!("../../templates/email/events.rsvp-confirmation.txt"),
        include_str!("../../templates/email/events.rsvp-confirmation.html"),
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("no email template named “{0}”")]
    NotFound(String),
    #[error("email template “{name}”: {message}")]
    Render { name: String, message: String },
}

/// Whether `name` is a safe template name (it becomes part of a file path).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains("..")
        && !name.starts_with(['/', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

fn builtin(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    BUILTINS
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|(_, s, t, h)| (*s, *t, *h))
}

/// One part of a template: the theme's file if present, else the built-in.
fn source(
    theme_dir: Option<&Path>,
    name: &str,
    ext: &str,
    fallback: Option<&str>,
) -> Option<String> {
    if let Some(dir) = theme_dir {
        let path = dir.join("email").join(format!("{name}.{ext}"));
        if let Ok(src) = std::fs::read_to_string(&path) {
            return Some(src);
        }
    }
    fallback.map(str::to_string)
}

/// Fuel per part: plenty for an email, but a runaway loop in a theme
/// override can't stall the worker.
const FUEL: u64 = 50_000;

fn environment() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_fuel(Some(FUEL));
    // `.html` templates are escaped (minijinja's default callback keys on the
    // file extension); `.txt` and `.subject` are not.
    env
}

fn render_one(
    env: &Environment<'_>,
    name: &str,
    ext: &str,
    src: &str,
    ctx: &Value,
) -> Result<String, TemplateError> {
    let file = format!("{name}.{ext}");
    let err = |e: minijinja::Error| TemplateError::Render {
        name: file.clone(),
        message: e.to_string(),
    };
    env.render_named_str(
        &file,
        src,
        minijinja::Value::from(minijinja::value::Serde(ctx)),
    )
    .map_err(err)
}

/// Renders `name` with `ctx` (a JSON object). `theme_dir` is the active theme.
pub fn render(
    theme_dir: Option<&Path>,
    name: &str,
    ctx: &Value,
) -> Result<Rendered, TemplateError> {
    if !valid_name(name) {
        return Err(TemplateError::NotFound(name.to_string()));
    }
    let builtin = builtin(name);
    let subject = source(theme_dir, name, "subject", builtin.map(|b| b.0));
    let text = source(theme_dir, name, "txt", builtin.map(|b| b.1));
    let html = source(theme_dir, name, "html", builtin.map(|b| b.2));
    let (Some(subject), Some(text)) = (subject, text) else {
        return Err(TemplateError::NotFound(name.to_string()));
    };
    let env = environment();
    let subject = render_one(&env, name, "subject", &subject, ctx)?;
    // A subject is one line: header injection is impossible by construction.
    let subject = subject.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = render_one(&env, name, "txt", &text, ctx)?;
    let html = html
        .map(|src| render_one(&env, name, "html", &src, ctx))
        .transpose()?;
    Ok(Rendered {
        subject,
        text,
        html,
    })
}

/// Sample data for each built-in, as the code that sends it provides it.
pub fn sample_context(name: &str) -> Option<Value> {
    let site = json!({ "title": "Example Site", "url": "https://example.com" });
    let data = match name {
        "core.password-reset" => json!({
            "display_name": "Ada", "url": "https://example.com/admin/reset-password?token=t",
            "expires_in_minutes": 60,
        }),
        // No display name: it goes to an address nobody has proved yet.
        "core.verify-email" => json!({
            "url": "https://example.com/admin/verify-email?token=t",
            "expires_in_hours": 24,
        }),
        "core.user-invite" => json!({
            "display_name": "Ada", "invited_by": "Grace", "role": "editor",
            "url": "https://example.com/admin/reset-password?token=t&invite=1",
            "expires_in_days": 7,
        }),
        "core.test" => json!({ "sent_by": "Grace" }),
        "core.form-mail" => json!({
            "form": "Contact", "subject": "New message from Ada", "text": "Hello.", "html": null,
            "submission": "00000000-0000-0000-0000-000000000000",
        }),
        "commerce.order-confirmation"
        | "commerce.order-notify"
        | "commerce.order-shipped"
        | "commerce.order-refunded" => {
            let mut order = json!({
                "number": 1001, "currency": "AUD",
                "lines": [{ "title": "Harbour tee – M", "sku": "TEE-M", "qty": 2, "total": "44.00" }],
                "subtotal": "44.00", "discount": "0.00", "has_discount": false, "shipping": "10.00", "tax": "5.40", "total": "59.40",
                "refunded": "0.00",
                "shipping_address": { "name": "Ada", "line1": "1 Harbour St", "line2": "", "city": "Brisbane",
                                      "state": "QLD", "postcode": "4000", "country": "AU", "phone": "" },
                "url": "https://example.com/order/00000000-0000-0000-0000-000000000000?key=k",
            });
            if name == "commerce.order-shipped" {
                order["tracking"] = json!("AP123456");
            }
            if name == "commerce.order-refunded" {
                order["amount"] = json!("5.00");
                order["refunded"] = json!("5.00");
            }
            order
        }
        "events.rsvp-confirmation" => json!({
            "event_title": "Rust meetup", "starts_at": "2026-11-01T18:00:00Z",
        }),
        _ => return None,
    };
    let mut data = data;
    data["site"] = site;
    Some(data)
}

/// Renders every theme override of a built-in template against its sample
/// data. Returns the problems (missing variables, syntax errors); empty
/// means the theme's email templates are fine. Run at release build.
pub fn check_theme(theme_dir: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let dir = theme_dir.join("email");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return problems;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|f| {
            ["subject", "txt", "html"]
                .iter()
                .find_map(|ext| f.strip_suffix(&format!(".{ext}")).map(str::to_string))
        })
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        if !valid_name(&name) {
            problems.push(format!("email/{name}: invalid template name"));
            continue;
        }
        match sample_context(&name) {
            Some(ctx) => {
                if let Err(e) = render(Some(theme_dir), &name, &ctx) {
                    problems.push(e.to_string());
                }
            }
            // A module's template: its data isn't known here, so check syntax only.
            None => {
                for ext in ["subject", "txt", "html"] {
                    let path = dir.join(format!("{name}.{ext}"));
                    let Ok(src) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    let file = format!("{name}.{ext}");
                    let syntax = Environment::new();
                    if let Err(e) = syntax.template_from_named_str(&file, &src) {
                        problems.push(format!("email template “{file}”: {e}"));
                    }
                }
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_renders_text_and_html() {
        for (name, ..) in BUILTINS {
            let ctx = sample_context(name).expect("each built-in has sample data");
            let r = render(None, name, &ctx).unwrap();
            assert!(!r.subject.is_empty(), "{name}");
            assert!(!r.text.trim().is_empty(), "{name}");
            assert!(r.html.as_deref().is_some_and(|h| h.contains("<")), "{name}");
            insta::assert_snapshot!(
                name.replace('.', "_"),
                format!(
                    "Subject: {}\n\n{}\n---- html ----\n{}",
                    r.subject,
                    r.text,
                    r.html.unwrap()
                )
            );
        }
    }

    #[test]
    fn a_missing_variable_fails() {
        let err = render(None, "core.password-reset", &json!({ "display_name": "A" })).unwrap_err();
        assert!(matches!(err, TemplateError::Render { .. }), "{err:?}");
        assert!(err.to_string().contains("undefined"), "{err}");
    }

    #[test]
    fn html_is_escaped_and_text_is_not() {
        let mut ctx = sample_context("core.test").unwrap();
        ctx["sent_by"] = json!("<b>Grace & co</b>");
        let r = render(None, "core.test", &ctx).unwrap();
        assert!(r.text.contains("<b>Grace & co</b>"));
        let html = r.html.unwrap();
        assert!(
            html.contains("&lt;b&gt;Grace &amp; co&lt;&#x2f;b&gt;")
                || html.contains("&lt;b&gt;Grace &amp; co&lt;/b&gt;"),
            "{html}"
        );
    }

    #[test]
    fn a_theme_override_wins_and_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("email")).unwrap();
        std::fs::write(
            dir.path().join("email/core.test.subject"),
            "Hello from {{ site.title }}\n",
        )
        .unwrap();
        let ctx = sample_context("core.test").unwrap();
        let r = render(Some(dir.path()), "core.test", &ctx).unwrap();
        assert_eq!(r.subject, "Hello from Example Site");
        // The text part still comes from the built-in.
        assert!(r.text.contains("Grace"));
        assert!(check_theme(dir.path()).is_empty());

        std::fs::write(dir.path().join("email/core.test.txt"), "{{ sent_by_typo }}").unwrap();
        let problems = check_theme(dir.path());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("core.test.txt"), "{problems:?}");

        std::fs::write(dir.path().join("email/events.rsvp.txt"), "{% if %}").unwrap();
        assert_eq!(check_theme(dir.path()).len(), 2);
    }

    #[test]
    fn unknown_and_unsafe_names_are_not_found() {
        for name in ["events.nope", "../etc/passwd", "/abs", ""] {
            assert!(
                matches!(
                    render(None, name, &json!({})),
                    Err(TemplateError::NotFound(_))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn subjects_are_one_line() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("email")).unwrap();
        std::fs::write(
            dir.path().join("email/x.subject"),
            "a\r\nBcc: evil@example.com",
        )
        .unwrap();
        std::fs::write(dir.path().join("email/x.txt"), "body").unwrap();
        let r = render(Some(dir.path()), "x", &json!({})).unwrap();
        assert_eq!(r.subject, "a Bcc: evil@example.com");
        assert_eq!(r.html, None);
    }
}
