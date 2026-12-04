//! The per-section fragment cache (E15-05).
//!
//! A section is cached by its declared cacheability: `public` (one copy for
//! everyone, so a signed-in visitor's page reuses the anonymous fragments),
//! `per-role`, `per-user` (in a separately bounded tier), and `none`, never.
//! The key is the theme instance, template, section id, scope, the section's
//! declared queries (name, arguments and permission scope), and the request's
//! page when the template reads `page`. The entry carries the tags of those
//! queries (and of the page, when it reads it), so the invalidation that drops
//! a stale query result or page drops the fragment too.
//!
//! What a section may know about the visitor follows its cacheability, so a
//! cached fragment can't leak more than its key allows: `public` sections see
//! `viewer.signed_in == false` always, `per-role` sections the role, and
//! `per-user` and `none` sections the user id and role.

use std::collections::BTreeSet;

use cms_core::cache::{Collected, Viewer};
use minijinja::{Environment, Value};
use serde_json::json;

use crate::section::Cacheability;

/// Whether a section template reads `page`: any `page…` variable, or an
/// include/import/extends whose variables we can't see (assumed to).
pub(crate) fn reads_page(env: &Environment<'static>, name: &str, body: &str) -> bool {
    reads_var(env, name, body, "page")
}

/// Whether a section template reads `csp_nonce` (same rule as
/// [`reads_page`]). Such a section is never fragment-cached: a replayed
/// fragment would carry another request's nonce.
pub(crate) fn reads_nonce(env: &Environment<'static>, name: &str, body: &str) -> bool {
    reads_var(env, name, body, "csp_nonce")
}

fn reads_var(env: &Environment<'static>, name: &str, body: &str, var: &str) -> bool {
    let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let indirect = ["include", "import", "extends", "from "].iter().any(|tag| {
        compact.contains(&format!("{{% {tag}")) || compact.contains(&format!("{{%- {tag}"))
    });
    if indirect {
        return true;
    }
    let dotted = format!("{var}.");
    env.get_template(name).map_or(true, |t| {
        t.undeclared_variables(true)
            .iter()
            .any(|v| v == var || v.starts_with(&dotted))
    })
}

/// The `viewer` value a section with `cache` sees.
pub fn viewer_value(cache: Cacheability, viewer: Viewer) -> Value {
    let v = match (cache, viewer) {
        (Cacheability::Public, _) | (_, Viewer::Anonymous) => json!({ "signed_in": false }),
        (Cacheability::PerRole, Viewer::User { role, .. }) => {
            json!({ "signed_in": true, "role": role.as_str() })
        }
        (Cacheability::PerUser | Cacheability::None, Viewer::User { id, role }) => {
            json!({ "signed_in": true, "role": role.as_str(), "id": id })
        }
    };
    Value::from(minijinja::value::Serde(v))
}

/// The scope part of a fragment key, or `None` when the section is never cached.
pub fn scope_key(cache: Cacheability, viewer: Viewer) -> Option<String> {
    Some(match (cache, viewer) {
        (Cacheability::None, _) => return None,
        (Cacheability::Public, _) | (_, Viewer::Anonymous) => "public".into(),
        (Cacheability::PerRole, Viewer::User { role, .. }) => format!("role:{}", role.as_str()),
        // The role too: a per-user section may show it, and it can change.
        (Cacheability::PerUser, Viewer::User { id, role }) => {
            format!("user:{id}:{}", role.as_str())
        }
    })
}

/// Tags for a fragment: its queries', plus the page's when it reads the page.
pub fn fragment_tags<'a>(
    query_tags: impl IntoIterator<Item = &'a Vec<String>>,
    page_tags: Option<&Collected>,
) -> Collected {
    let mut tags: BTreeSet<String> = query_tags.into_iter().flatten().cloned().collect();
    if let Some(p) = page_tags {
        tags.extend(p.tags.iter().cloned());
    }
    Collected {
        tags,
        no_store: page_tags.is_some_and(|p| p.no_store),
    }
}

/// A key for the request's page, for sections that read it.
pub fn page_key(args: &crate::queries::ContextArgs) -> String {
    json!([args.path, args.page_number, args.term_id, args.search]).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cms_core::auth::Role;
    use uuid::Uuid;

    #[test]
    fn scopes_never_share_personal_fragments() {
        let a = Viewer::User {
            id: Uuid::now_v7(),
            role: Role::Editor,
        };
        let b = Viewer::User {
            id: Uuid::now_v7(),
            role: Role::Editor,
        };
        let admin = Viewer::User {
            id: Uuid::now_v7(),
            role: Role::Admin,
        };
        use Cacheability::*;
        assert_eq!(scope_key(None, a), Option::None);
        assert_eq!(scope_key(Public, a), scope_key(Public, Viewer::Anonymous));
        assert_ne!(scope_key(PerUser, a), scope_key(PerUser, b));
        assert_eq!(scope_key(PerRole, a), scope_key(PerRole, b));
        assert_ne!(scope_key(PerRole, a), scope_key(PerRole, admin));
        // What a public section sees doesn't depend on the viewer.
        assert_eq!(
            viewer_value(Public, a).to_string(),
            viewer_value(Public, Viewer::Anonymous).to_string()
        );
        assert!(!viewer_value(PerRole, a).to_string().contains("id"));
    }

    #[test]
    fn page_reads_are_detected() {
        let mut env = Environment::new();
        for (name, src) in [
            ("a", "{{ site.title }} {{ queries.nav }}"),
            (
                "b",
                "{% if page.object %}{{ page.object.title }}{% endif %}",
            ),
            ("c", "{% include 'x' %}"),
            ("d", "{% set p = page %}{{ p }}"),
        ] {
            env.add_template_owned(name.to_string(), src.to_string())
                .unwrap();
        }
        env.add_template("x", "").unwrap();
        let get = |n: &str, src: &str| reads_page(&env, n, src);
        assert!(!get("a", "{{ site.title }} {{ queries.nav }}"));
        assert!(get("b", ""));
        assert!(get("c", "{% include 'x' %}"));
        assert!(get("d", ""));
    }
}
