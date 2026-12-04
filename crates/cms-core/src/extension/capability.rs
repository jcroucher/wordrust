//! Capability strings (extension-api §4.1), parsed and labelled.
//!
//! Every capability carries a plain-language label and description for the
//! approval UI (adopted from EmDash in S0). Unrestricted network access is never
//! offered: every `http:` capability names one exact host.

use serde::Serialize;

/// Object access levels. `publish` lets a module move items to and from the
/// published status; `rw` alone can't (S0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    ReadWrite,
    Publish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Capability {
    /// `objects:<ns>.<name|*>:<r|rw|publish>`
    Objects {
        namespace: String,
        name: Option<String>,
        access: Access,
    },
    /// `schema:r`
    SchemaRead,
    /// `media:r`, `media:rw`, `media:bytes:r`
    Media { write: bool, bytes: bool },
    /// `routes:r`, `routes:rw`
    Routes { write: bool },
    /// `render:inject`
    RenderInject,
    /// `email:send`
    EmailSend,
    /// `jobs`
    Jobs,
    /// `http:<host>[:<port>]`
    Http { host: String, port: Option<u16> },
    /// `settings:<module>:r`
    SettingsRead { module: String },
    /// `secret:<name>`
    Secret { name: String },
    /// `filter:<contract>` or `filter:<contract>:fail-closed` (E08-08): run a
    /// filter over a value core uses on every page; `fail-closed` lets its
    /// failure fail the request instead of being skipped.
    Filter { contract: String, fail_closed: bool },
}

/// A capability with its approval-UI text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Described {
    pub raw: String,
    pub capability: Capability,
    pub label: String,
    pub description: String,
}

impl Capability {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let parts: Vec<&str> = raw.split(':').collect();
        let bad = || format!("“{raw}” isn't a valid capability");
        match parts.as_slice() {
            ["objects", pattern, access] => {
                let access = match *access {
                    "r" => Access::Read,
                    "rw" => Access::ReadWrite,
                    "publish" => Access::Publish,
                    _ => return Err(format!("{}: access must be r, rw or publish", bad())),
                };
                let (namespace, name) = pattern.split_once('.').ok_or_else(|| {
                    format!("{}: the type must be namespace.name or namespace.*", bad())
                })?;
                if !is_ident(namespace) {
                    return Err(bad());
                }
                let name = match name {
                    "*" => None,
                    n if n.split('.').all(is_ident) => Some(n.to_string()),
                    _ => return Err(bad()),
                };
                Ok(Capability::Objects {
                    namespace: namespace.to_string(),
                    name,
                    access,
                })
            }
            ["schema", "r"] => Ok(Capability::SchemaRead),
            ["media", "r"] => Ok(Capability::Media {
                write: false,
                bytes: false,
            }),
            ["media", "rw"] => Ok(Capability::Media {
                write: true,
                bytes: false,
            }),
            ["media", "bytes", "r"] => Ok(Capability::Media {
                write: false,
                bytes: true,
            }),
            ["routes", "r"] => Ok(Capability::Routes { write: false }),
            ["routes", "rw"] => Ok(Capability::Routes { write: true }),
            ["render", "inject"] => Ok(Capability::RenderInject),
            ["email", "send"] => Ok(Capability::EmailSend),
            ["jobs"] => Ok(Capability::Jobs),
            ["http", host] | ["http", host, _] => {
                let port = match parts.get(2) {
                    Some(p) => Some(p.parse::<u16>().map_err(|_| bad())?),
                    None => None,
                };
                if host.contains('*') {
                    return Err(format!("{}: wildcard hosts are never allowed", bad()));
                }
                if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
                    return Err(format!("{}: name a host, not an IP address", bad()));
                }
                if !is_hostname(host) {
                    return Err(bad());
                }
                Ok(Capability::Http {
                    host: host.to_ascii_lowercase(),
                    port,
                })
            }
            ["settings", module, "r"] if is_ident(module) => Ok(Capability::SettingsRead {
                module: module.to_string(),
            }),
            ["secret", name] if name.split('.').all(is_ident) => Ok(Capability::Secret {
                name: name.to_string(),
            }),
            ["filter", contract] if is_contract(contract) => Ok(Capability::Filter {
                contract: contract.to_string(),
                fail_closed: false,
            }),
            ["filter", contract, "fail-closed"] if is_contract(contract) => {
                Ok(Capability::Filter {
                    contract: contract.to_string(),
                    fail_closed: true,
                })
            }
            _ => Err(bad()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Capability::Objects {
                namespace,
                name,
                access,
            } => {
                let what = match name {
                    Some(n) => format!("{namespace}.{n}"),
                    None => format!("all {namespace} types"),
                };
                match access {
                    Access::Read => format!("Read {what}"),
                    Access::ReadWrite => format!("Create and edit {what}"),
                    Access::Publish => format!("Publish {what}"),
                }
            }
            Capability::SchemaRead => "Read content type definitions".into(),
            Capability::Media { bytes: true, .. } => "Read original media files".into(),
            Capability::Media { write: true, .. } => "Manage media details".into(),
            Capability::Media { .. } => "Read media details".into(),
            Capability::Routes { write: true } => "Manage URLs and redirects".into(),
            Capability::Routes { write: false } => "Read URLs and redirects".into(),
            Capability::RenderInject => "Add scripts or styles to every page".into(),
            Capability::EmailSend => "Send email".into(),
            Capability::Jobs => "Run background jobs".into(),
            Capability::Http { host, port } => match port {
                Some(p) => format!("Connect to {host}:{p}"),
                None => format!("Connect to {host}"),
            },
            Capability::SettingsRead { module } => format!("Read the {module} module's settings"),
            Capability::Secret { name } => format!("Use the secret “{name}” in requests"),
            Capability::Filter { contract, .. } => {
                format!("Change {} on every page", filtered(contract))
            }
        }
    }

    pub fn description(&self) -> String {
        match self {
            Capability::Objects { access: Access::Read, .. } => {
                "Look up these items, including drafts. Visitors' permissions still apply to what it shows them.".into()
            }
            Capability::Objects { access: Access::ReadWrite, .. } => {
                "Create, change and delete these items as drafts. It can't publish them.".into()
            }
            Capability::Objects { access: Access::Publish, .. } => {
                "Make these items public or take them down. Publishing updates the site, feeds and caches.".into()
            }
            Capability::SchemaRead => "See which content types and fields exist.".into(),
            Capability::Media { bytes: true, .. } => {
                "Read uploaded files themselves, including private media and photo metadata.".into()
            }
            Capability::Media { write: true, .. } => {
                "Change alt text, captions and titles of uploaded media.".into()
            }
            Capability::Media { .. } => "See uploaded media and their details.".into(),
            Capability::Routes { write: true } => {
                "Create URLs and redirects. A wrong redirect can hide pages or hurt search ranking.".into()
            }
            Capability::Routes { write: false } => "See the site's URLs and redirects.".into(),
            Capability::RenderInject => {
                "Insert code into every public page. Review carefully: this affects security (CSP) and payment-page integrity.".into()
            }
            Capability::EmailSend => "Send email from the site, after the change is saved.".into(),
            Capability::Jobs => "Schedule work to run in the background.".into(),
            Capability::Http { .. } => {
                "Make web requests to this one host, through the site's egress allow-list.".into()
            }
            Capability::SettingsRead { .. } => "Read another module's configuration.".into(),
            Capability::Secret { .. } => {
                "Have the site add this stored secret (such as an API key) to its requests. The module never sees the value.".into()
            }
            Capability::Filter { fail_closed: false, .. } => {
                "Reshape this before visitors see it. The module can only read; if it fails, the page shows the unchanged value.".into()
            }
            Capability::Filter { fail_closed: true, .. } => {
                "Reshape this before visitors see it, and fail the page when the module fails: a bug in this module can take every public page down.".into()
            }
        }
    }

    pub fn describe(raw: &str) -> Result<Described, String> {
        let capability = Self::parse(raw)?;
        Ok(Described {
            raw: raw.to_string(),
            label: capability.label(),
            description: capability.description(),
            capability,
        })
    }
}

/// What a filter contract changes, for the approval UI.
fn filtered(contract: &str) -> String {
    match contract {
        super::registry::NAVIGATION_ITEMS => "the site navigation".into(),
        super::registry::SEO_META => "page titles and search and share details".into(),
        super::registry::RENDER_CONTENT => "the text of pages and posts as visitors see it".into(),
        other => format!("“{other}”"),
    }
}

/// `name.parts@major`, e.g. `navigation.items.transform@1`.
fn is_contract(s: &str) -> bool {
    s.split_once('@').is_some_and(|(name, major)| {
        name.split('.').all(is_ident)
            && !major.is_empty()
            && major.chars().all(|c| c.is_ascii_digit())
    })
}

/// `[a-z][a-z0-9_-]*` (manifest ids and namespaces are lowercase).
pub fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn is_hostname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.contains('.')
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_examples() {
        for raw in [
            "objects:events.*:rw",
            "objects:core.user:r",
            "objects:events.event:publish",
            "email:send",
            "jobs",
            "http:api.mapbox.com",
            "http:api.example.com:8443",
            "schema:r",
            "media:r",
            "media:rw",
            "media:bytes:r",
            "routes:rw",
            "render:inject",
            "settings:seo:r",
            "secret:stripe.api_key",
            "filter:navigation.items.transform@1",
            "filter:seo.meta.transform@1:fail-closed",
        ] {
            let d = Capability::describe(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert!(!d.label.is_empty() && !d.description.is_empty(), "{raw}");
        }
    }

    #[test]
    fn rejects_bad_capabilities() {
        for raw in [
            "objects:events:rw",
            "objects:events.*:delete",
            "network:request:unrestricted",
            "http:*.example.com",
            "http:10.0.0.1",
            "http:localhost",
            "sql",
            "email",
            "",
        ] {
            assert!(Capability::parse(raw).is_err(), "{raw} should be rejected");
        }
    }
}
