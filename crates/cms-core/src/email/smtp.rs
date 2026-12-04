//! The SMTP transport (E09b-01): lettre over rustls, STARTTLS or implicit
//! TLS, optional AUTH. Errors are classified as permanent (5xx, bad
//! credentials, malformed message) or transient (4xx, timeouts, connection
//! failures) and never carry the password.

use std::time::Duration;

use lettre::message::{Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use super::config::{EmailConfig, Secret};
use super::templates::Rendered;
use super::{Email, SendError, redact_addresses};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    StartTls,
    Implicit,
    None,
}

/// What [`SmtpMailer::send`] connects to. `Debug` redacts the password.
#[derive(Debug, Clone)]
pub struct SmtpMailer {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: Option<String>,
    pub password: Option<Secret>,
    pub from: Mailbox,
    pub timeout: Duration,
    /// The Message-ID domain.
    pub domain: String,
}

impl SmtpMailer {
    pub fn from_config(cfg: &EmailConfig, base_url: &str) -> Result<Self, String> {
        let host = cfg
            .smtp_host
            .clone()
            .filter(|h| !h.is_empty())
            .ok_or("SMTP is selected but no SMTP host is configured (CMS_SMTP_HOST)")?;
        let tls = match cfg.smtp_tls.as_str() {
            "starttls" | "" => TlsMode::StartTls,
            "tls" => TlsMode::Implicit,
            "none" => TlsMode::None,
            other => {
                return Err(format!(
                    "unknown SMTP TLS mode “{other}” (starttls, tls or none)"
                ));
            }
        };
        let port = cfg.smtp_port.unwrap_or(match tls {
            TlsMode::StartTls => 587,
            TlsMode::Implicit => 465,
            TlsMode::None => 25,
        });
        let domain = url::Url::parse(base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| "localhost".into());
        let from = if cfg.from.trim().is_empty() {
            format!("noreply@{domain}")
        } else {
            cfg.from.trim().to_string()
        };
        let from: Mailbox = from
            .parse()
            .map_err(|e| format!("the From address “{from}” is invalid: {e}"))?;
        Ok(Self {
            host,
            port,
            tls,
            username: cfg.smtp_username.clone().filter(|u| !u.is_empty()),
            password: cfg.smtp_password.clone(),
            from,
            timeout: Duration::from_secs(cfg.smtp_timeout_secs.max(1)),
            domain,
        })
    }

    fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>, SendError> {
        let permanent = |e: lettre::transport::smtp::Error| SendError {
            permanent: true,
            message: format!("SMTP setup failed: {e}"),
        };
        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&self.host)
            .port(self.port)
            .timeout(Some(self.timeout));
        builder = match self.tls {
            TlsMode::None => builder.tls(Tls::None),
            mode => {
                let params = TlsParameters::new(self.host.clone()).map_err(permanent)?;
                builder.tls(if mode == TlsMode::Implicit {
                    Tls::Wrapper(params)
                } else {
                    Tls::Required(params)
                })
            }
        };
        if let Some(user) = &self.username {
            let password = self.password.as_ref().map(Secret::expose).unwrap_or("");
            builder = builder.credentials(Credentials::new(user.clone(), password.to_string()));
        }
        Ok(builder.build())
    }

    fn message(&self, email: &Email, rendered: &Rendered) -> Result<Message, SendError> {
        let bad = |what: &str, e: &dyn std::fmt::Display| SendError {
            permanent: true,
            message: redact_addresses(&format!("{what}: {e}")),
        };
        let to: Mailbox = email
            .to_addr
            .parse()
            .map_err(|e| bad("invalid recipient", &e))?;
        let builder = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(rendered.subject.clone())
            // A retried send keeps its Message-ID, so receivers can drop duplicates.
            .message_id(Some(format!("<{}@{}>", email.id, self.domain)));
        let plain = SinglePart::builder()
            .header(ContentType::TEXT_PLAIN)
            .body(rendered.text.clone());
        let msg = match &rendered.html {
            Some(html) => builder.multipart(
                MultiPart::alternative().singlepart(plain).singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_HTML)
                        .body(html.clone()),
                ),
            ),
            None => builder.singlepart(plain),
        };
        msg.map_err(|e| bad("building the message", &e))
    }

    pub async fn send(&self, email: &Email, rendered: &Rendered) -> Result<(), SendError> {
        let msg = self.message(email, rendered)?;
        let transport = self.transport()?;
        match transport.send(msg).await {
            Ok(_) => Ok(()),
            Err(e) => Err(classify(&e)),
        }
    }
}

/// Permanent: a 5xx reply (including bad credentials) or a client-side error
/// that retrying can't fix. Everything else (4xx, timeouts, refused or
/// dropped connections, TLS handshakes) is transient.
fn classify(e: &lettre::transport::smtp::Error) -> SendError {
    let permanent = e.is_permanent() || e.is_client();
    let code = e.status().map(|c| format!(" ({c})")).unwrap_or_default();
    let message = if e.is_permanent() && e.to_string().contains("535") {
        format!("The SMTP server rejected the username or password{code}.")
    } else {
        format!("SMTP error{code}: {e}")
    };
    SendError {
        permanent,
        message: redact_addresses(&message),
    }
}
