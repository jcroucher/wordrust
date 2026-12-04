//! Typed theme slot contributions from modules (E06-07): the replacement for
//! WordPress's `wp_head` / `wp_footer`.
//!
//! A module declares entries in its manifest; it never echoes HTML:
//!
//! ```toml
//! capabilities = ["render:inject"]
//!
//! [[theme.slots]]
//! slot = "head"            # head | body_end
//! kind = "meta"            # meta | link | json_ld | island
//! name = "generator"
//! content = "events 1.2"
//!
//! [[theme.slots]]
//! slot = "body_end"
//! kind = "island"          # the only way to put a <script> on a page
//! src = "/_modules/events/rsvp.js"
//! integrity = "sha384-…"
//! ```
//!
//! Entries are checked when the registry is built (a bad entry fails the
//! release), rendered by core with every value escaped, and de-duplicated, so
//! an entry appears once per page however many modules or layouts ask for it.
//! An island is a reviewed script (it shipped in an approved release): it must
//! be same-origin and carry a Subresource Integrity hash, and the page's CSP
//! (`script-src 'self'`, no `unsafe-inline`) still applies to it.

use std::collections::HashSet;
use std::fmt::Write;

use serde::Deserialize;

use crate::extension::Manifest;

/// Where a contribution goes in the layout.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    /// Inside `<head>`, after the theme's own tags.
    Head,
    /// Just before `</body>`.
    BodyEnd,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Meta,
    Link,
    JsonLd,
    Island,
}

/// One entry of `[[theme.slots]]`.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SlotEntry {
    pub slot: Slot,
    pub kind: Kind,
    pub name: Option<String>,
    pub property: Option<String>,
    pub content: Option<String>,
    pub rel: Option<String>,
    pub href: Option<String>,
    #[serde(rename = "type")]
    pub mime: Option<String>,
    pub src: Option<String>,
    pub integrity: Option<String>,
    pub data: Option<toml::Value>,
}

/// The `[theme]` table of a manifest.
#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
struct ThemeDecl {
    /// Sections the module contributes (extension-api §5.2; not rendered yet).
    #[serde(default)]
    #[allow(dead_code)]
    sections: Vec<String>,
    #[serde(default)]
    slots: Vec<SlotEntry>,
}

/// `rel` values a link entry may use. `stylesheet` is allowed only for
/// same-origin hrefs (checked below); scripts never come through links.
const LINK_RELS: &[&str] = &[
    "alternate",
    "author",
    "dns-prefetch",
    "help",
    "icon",
    "license",
    "manifest",
    "me",
    "preconnect",
    "search",
    "stylesheet",
];

/// The capability a module needs to contribute slot entries.
pub const CAPABILITY: &str = "render:inject";

/// Parses and checks a manifest's `[theme]` table. Returns its slot entries.
pub fn parse(manifest: &Manifest) -> Result<Vec<SlotEntry>, String> {
    let Some(theme) = &manifest.theme else {
        return Ok(Vec::new());
    };
    let decl: ThemeDecl = theme
        .clone()
        .try_into()
        .map_err(|e| format!("[theme]: {e}"))?;
    if !decl.slots.is_empty() && !manifest.capabilities.iter().any(|c| c == CAPABILITY) {
        return Err(format!("[theme.slots] needs the `{CAPABILITY}` capability"));
    }
    for (i, e) in decl.slots.iter().enumerate() {
        render_entry(e).map_err(|why| format!("[[theme.slots]] entry {}: {why}", i + 1))?;
    }
    Ok(decl.slots)
}

/// The HTML of each slot for a set of manifests, entries in module order,
/// duplicates dropped. Invalid entries (the registry refuses them, so only a
/// hand-built runtime can get here) are skipped with a warning.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RenderedSlots {
    pub head: String,
    pub body_end: String,
}

pub fn render_all(manifests: &[Manifest]) -> RenderedSlots {
    let mut out = RenderedSlots::default();
    let mut seen: HashSet<(Slot, String)> = HashSet::new();
    let mut sorted: Vec<&Manifest> = manifests.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for m in sorted {
        let entries = match parse(m) {
            Ok(e) => e,
            Err(why) => {
                tracing::warn!(module = %m.id, %why, "theme slot entries ignored");
                continue;
            }
        };
        for e in entries {
            let Ok(html) = render_entry(&e) else { continue };
            if seen.insert((e.slot, html.clone())) {
                let target = match e.slot {
                    Slot::Head => &mut out.head,
                    Slot::BodyEnd => &mut out.body_end,
                };
                target.push_str(&html);
                target.push('\n');
            }
        }
    }
    out
}

fn need<'a>(v: &'a Option<String>, field: &str) -> Result<&'a str, String> {
    v.as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("`{field}` is required"))
}

fn forbid(e: &SlotEntry, fields: &[(&str, bool)]) -> Result<(), String> {
    match fields.iter().find(|(_, present)| *present) {
        Some((name, _)) => Err(format!("`{name}` isn't allowed for kind {:?}", e.kind)),
        None => Ok(()),
    }
}

/// A same-origin path: `/x`, not `//host` or `/\host`.
fn same_origin(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && !path.starts_with("/\\")
}

fn safe_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (same_origin(url) || lower.starts_with("https://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn token_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || ":._-".contains(c))
}

/// SRI: `sha256-`, `sha384-` or `sha512-` and standard base64.
pub fn integrity_ok(s: &str) -> bool {
    let Some((alg, b64)) = s.split_once('-') else {
        return false;
    };
    let len = match alg {
        "sha256" => 44,
        "sha384" => 64,
        "sha512" => 88,
        _ => return false,
    };
    b64.len() == len
        && b64
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
}

/// Renders one entry, or says why it isn't acceptable.
pub fn render_entry(e: &SlotEntry) -> Result<String, String> {
    let mut html = String::new();
    match e.kind {
        Kind::Meta => {
            forbid(
                e,
                &[
                    ("rel", e.rel.is_some()),
                    ("href", e.href.is_some()),
                    ("src", e.src.is_some()),
                    ("integrity", e.integrity.is_some()),
                    ("data", e.data.is_some()),
                    ("type", e.mime.is_some()),
                ],
            )?;
            if e.slot != Slot::Head {
                return Err("meta entries belong in the head slot".into());
            }
            let content = need(&e.content, "content")?;
            let (attr, key) = match (&e.name, &e.property) {
                (Some(n), None) => ("name", n),
                (None, Some(p)) => ("property", p),
                _ => return Err("give exactly one of `name` and `property`".into()),
            };
            if !token_ok(key) {
                return Err(format!("{attr} {key:?}: use letters, digits and : . _ -"));
            }
            if key.eq_ignore_ascii_case("refresh")
                || key.eq_ignore_ascii_case("content-security-policy")
            {
                return Err(format!("{attr} {key:?} isn't allowed"));
            }
            let _ = write!(
                html,
                "<meta {attr}=\"{}\" content=\"{}\">",
                esc(key),
                esc(content)
            );
        }
        Kind::Link => {
            forbid(
                e,
                &[
                    ("name", e.name.is_some()),
                    ("property", e.property.is_some()),
                    ("content", e.content.is_some()),
                    ("src", e.src.is_some()),
                    ("data", e.data.is_some()),
                ],
            )?;
            if e.slot != Slot::Head {
                return Err("link entries belong in the head slot".into());
            }
            let rel = need(&e.rel, "rel")?;
            let href = need(&e.href, "href")?;
            if !LINK_RELS.contains(&rel) {
                return Err(format!("rel {rel:?} isn't allowed"));
            }
            if !safe_url(href) || (rel == "stylesheet" && !same_origin(href)) {
                return Err(format!(
                    "href {href:?}: use a same-origin path or an https URL (stylesheets: same-origin only)"
                ));
            }
            let _ = write!(html, "<link rel=\"{}\" href=\"{}\"", esc(rel), esc(href));
            if let Some(t) = &e.mime {
                if !token_ok(&t.replace('/', "")) {
                    return Err(format!("type {t:?} isn't a media type"));
                }
                let _ = write!(html, " type=\"{}\"", esc(t));
            }
            if let Some(i) = &e.integrity {
                if !integrity_ok(i) {
                    return Err("integrity must be sha256-, sha384- or sha512- and base64".into());
                }
                let _ = write!(html, " integrity=\"{i}\" crossorigin=\"anonymous\"");
            }
            html.push('>');
        }
        Kind::JsonLd => {
            forbid(
                e,
                &[
                    ("name", e.name.is_some()),
                    ("property", e.property.is_some()),
                    ("content", e.content.is_some()),
                    ("rel", e.rel.is_some()),
                    ("href", e.href.is_some()),
                    ("src", e.src.is_some()),
                    ("integrity", e.integrity.is_some()),
                    ("type", e.mime.is_some()),
                ],
            )?;
            let data = e.data.as_ref().ok_or("`data` is required")?;
            let json = serde_json::to_string(data).map_err(|e| e.to_string())?;
            // A data block, never executed; `<` escaped so it can't close the element.
            let json = json
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('&', "\\u0026");
            let _ = write!(html, "<script type=\"application/ld+json\">{json}</script>");
        }
        Kind::Island => {
            forbid(
                e,
                &[
                    ("name", e.name.is_some()),
                    ("property", e.property.is_some()),
                    ("content", e.content.is_some()),
                    ("rel", e.rel.is_some()),
                    ("href", e.href.is_some()),
                    ("data", e.data.is_some()),
                    ("type", e.mime.is_some()),
                ],
            )?;
            let src = need(&e.src, "src")?;
            let integrity = e
                .integrity
                .as_deref()
                .ok_or("an island needs an `integrity` hash")?;
            if !same_origin(src) || !safe_url(src) {
                return Err(format!(
                    "src {src:?}: islands are served by this site (a path starting with /)"
                ));
            }
            if !integrity_ok(integrity) {
                return Err("integrity must be sha256-, sha384- or sha512- and base64".into());
            }
            let _ = write!(
                html,
                "<script type=\"module\" src=\"{}\" integrity=\"{integrity}\"></script>",
                esc(src)
            );
        }
    }
    Ok(html)
}

fn esc(s: &str) -> String {
    crate::public::escape(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(theme: &str, caps: &[&str]) -> Manifest {
        let caps: Vec<String> = caps.iter().map(|c| format!("{c:?}")).collect();
        toml::from_str(&format!(
            "id = \"m\"\nversion = \"1.0.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\ncapabilities = [{}]\n{theme}",
            caps.join(", ")
        ))
        .unwrap()
    }

    const META: &str = "[[theme.slots]]\nslot = \"head\"\nkind = \"meta\"\nname = \"generator\"\ncontent = \"m <1>\"\n";

    #[test]
    fn needs_the_capability() {
        assert!(parse(&manifest(META, &[])).is_err());
        assert_eq!(parse(&manifest(META, &["render:inject"])).unwrap().len(), 1);
        assert!(parse(&manifest("", &[])).unwrap().is_empty());
    }

    #[test]
    fn renders_escaped_and_once() {
        let a = manifest(META, &["render:inject"]);
        let mut b = a.clone();
        b.id = "n".into();
        let out = render_all(&[a, b]);
        assert_eq!(
            out.head, "<meta name=\"generator\" content=\"m &lt;1&gt;\">\n",
            "duplicates are dropped"
        );
        assert_eq!(out.body_end, "");
    }

    #[test]
    fn scripts_only_as_islands_with_integrity() {
        let bad = [
            // No raw HTML kind.
            "[[theme.slots]]\nslot = \"head\"\nkind = \"html\"\ncontent = \"<script>x</script>\"\n",
            // An island without a hash.
            "[[theme.slots]]\nslot = \"body_end\"\nkind = \"island\"\nsrc = \"/a.js\"\n",
            // A cross-origin island.
            "[[theme.slots]]\nslot = \"body_end\"\nkind = \"island\"\nsrc = \"https://cdn.example/a.js\"\nintegrity = \"sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=\"\n",
            "[[theme.slots]]\nslot = \"body_end\"\nkind = \"island\"\nsrc = \"//cdn.example/a.js\"\nintegrity = \"sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=\"\n",
            // A javascript: link, a cross-origin stylesheet, a refresh meta.
            "[[theme.slots]]\nslot = \"head\"\nkind = \"link\"\nrel = \"preconnect\"\nhref = \"javascript:alert(1)\"\n",
            "[[theme.slots]]\nslot = \"head\"\nkind = \"link\"\nrel = \"stylesheet\"\nhref = \"https://evil.example/x.css\"\n",
            "[[theme.slots]]\nslot = \"head\"\nkind = \"meta\"\nproperty = \"refresh\"\ncontent = \"0\"\n",
            "[[theme.slots]]\nslot = \"head\"\nkind = \"link\"\nrel = \"modulepreload\"\nhref = \"/a.js\"\n",
        ];
        for src in bad {
            let r = std::panic::catch_unwind(|| parse(&manifest(src, &["render:inject"])));
            assert!(!matches!(r, Ok(Ok(_))), "accepted: {src}");
        }
        let ok = manifest(
            "[[theme.slots]]\nslot = \"body_end\"\nkind = \"island\"\nsrc = \"/_theme/a.js\"\nintegrity = \"sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=\"\n\n[[theme.slots]]\nslot = \"head\"\nkind = \"json_ld\"\ndata = { name = \"</script><script>alert(1)</script>\" }\n",
            &["render:inject"],
        );
        let out = render_all(&[ok]);
        assert!(
            out.body_end
                .contains("<script type=\"module\" src=\"/_theme/a.js\" integrity=\"sha256-")
        );
        assert!(
            out.head
                .starts_with("<script type=\"application/ld+json\">")
        );
        assert!(!out.head.contains("</script><script>"), "{}", out.head);
    }
}
