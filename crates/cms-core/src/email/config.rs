//! Email configuration (`[email]` in `cms.toml`, `CMS_EMAIL_*` / `CMS_SMTP_*`
//! env vars). The SMTP password comes only from the environment
//! (`CMS_SMTP_PASSWORD`, or a file named by `CMS_SMTP_PASSWORD_FILE`): it is
//! never read from `cms.toml`, never serialised, and redacted in `Debug`.

use std::fmt;

use serde::Deserialize;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmailConfig {
    /// `capture` (record, don't send; the default) or `smtp`. The admin's
    /// `email.transport` setting overrides it.
    pub transport: String,
    /// The `From` mailbox, e.g. `My Site <hello@example.com>`. Empty means
    /// `noreply@<host of base_url>`.
    pub from: String,
    /// Never deliver externally, whatever the transport (sandbox and CI hosts).
    pub capture_only: bool,
    pub smtp_host: Option<String>,
    /// Default: 587 for `starttls`, 465 for `tls`, 25 for `none`.
    pub smtp_port: Option<u16>,
    /// `starttls` (default), `tls` (implicit TLS) or `none` (a local relay only).
    pub smtp_tls: String,
    pub smtp_username: Option<String>,
    #[serde(skip)]
    pub smtp_password: Option<Secret>,
    /// Connect and command timeout.
    pub smtp_timeout_secs: u64,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            transport: "capture".into(),
            from: String::new(),
            capture_only: false,
            smtp_host: None,
            smtp_port: None,
            smtp_tls: "starttls".into(),
            smtp_username: None,
            smtp_password: None,
            smtp_timeout_secs: 15,
        }
    }
}

impl fmt::Debug for EmailConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailConfig")
            .field("transport", &self.transport)
            .field("from", &self.from)
            .field("capture_only", &self.capture_only)
            .field("smtp_host", &self.smtp_host)
            .field("smtp_port", &self.smtp_port)
            .field("smtp_tls", &self.smtp_tls)
            .field("smtp_username", &self.smtp_username)
            .field("smtp_password", &self.smtp_password)
            .field("smtp_timeout_secs", &self.smtp_timeout_secs)
            .finish()
    }
}

impl EmailConfig {
    /// Applies `CMS_EMAIL_*` and `CMS_SMTP_*` overrides.
    pub fn apply_env(&mut self, get: &impl Fn(&str) -> Option<String>) {
        let non_empty = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        if let Some(v) = non_empty("CMS_EMAIL_TRANSPORT") {
            self.transport = v.trim().to_string();
        }
        if let Some(v) = get("CMS_EMAIL_FROM") {
            self.from = v;
        }
        if let Some(v) = get("CMS_EMAIL_CAPTURE_ONLY") {
            self.capture_only = matches!(v.trim(), "1" | "true" | "yes");
        }
        if let Some(v) = get("CMS_SMTP_HOST") {
            self.smtp_host = (!v.trim().is_empty()).then(|| v.trim().to_string());
        }
        if let Some(v) = non_empty("CMS_SMTP_PORT") {
            self.smtp_port = v.trim().parse().ok();
        }
        if let Some(v) = non_empty("CMS_SMTP_TLS") {
            self.smtp_tls = v.trim().to_string();
        }
        if let Some(v) = get("CMS_SMTP_USERNAME") {
            self.smtp_username = (!v.is_empty()).then_some(v);
        }
        if let Some(v) = non_empty("CMS_SMTP_PASSWORD") {
            self.smtp_password = Some(Secret(v));
        } else if let Some(path) = non_empty("CMS_SMTP_PASSWORD_FILE") {
            match std::fs::read_to_string(path.trim()) {
                Ok(v) => self.smtp_password = Some(Secret(v.trim_end().to_string())),
                // The path is configuration, not a secret; the contents never appear.
                Err(e) => {
                    tracing::error!(path = %path.trim(), error = %e, "can't read CMS_SMTP_PASSWORD_FILE")
                }
            }
        }
    }
}

/// A credential. `Debug` and `Display` print `[redacted]`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_sets_smtp_and_the_password_never_prints() {
        let mut c = EmailConfig::default();
        c.apply_env(&|k| match k {
            "CMS_EMAIL_TRANSPORT" => Some("smtp".into()),
            "CMS_SMTP_HOST" => Some("mail.example.com".into()),
            "CMS_SMTP_PORT" => Some("2525".into()),
            "CMS_SMTP_USERNAME" => Some("site".into()),
            "CMS_SMTP_PASSWORD" => Some("hunter2-very-secret".into()),
            _ => None,
        });
        assert_eq!(c.transport, "smtp");
        assert_eq!(c.smtp_port, Some(2525));
        assert_eq!(
            c.smtp_password.as_ref().map(Secret::expose),
            Some("hunter2-very-secret")
        );
        let shown = format!("{c:?} {}", c.smtp_password.as_ref().unwrap());
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("[redacted]"));
    }

    #[test]
    fn the_password_is_not_read_from_toml() {
        assert!(toml::from_str::<EmailConfig>("smtp_password = \"x\"").is_err());
        let c: EmailConfig = toml::from_str("transport = \"smtp\"\nsmtp_host = \"h\"").unwrap();
        assert_eq!(c.smtp_host.as_deref(), Some("h"));
        assert!(c.smtp_password.is_none());
    }
}
