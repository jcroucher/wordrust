//! The WordPress hook map (`docs/extension-api.md` §10, the PLAN §8.4 rows
//! and the rest), and the hooks that can't be mapped faithfully (§11). A
//! hook is mapped to its native counterpart with a fidelity, or it is a gap
//! with the reason.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "class", rename_all = "snake_case")]
pub enum Class {
    /// Has a native counterpart.
    Mapped {
        native: &'static str,
        /// `good`, `partial` or `poor` (§10's scale).
        fidelity: &'static str,
    },
    /// The plugin fires it itself: it becomes the module's own contract.
    Own,
    Gap {
        reason: String,
    },
}

/// `(hooks, native, fidelity)`. `{x}` matches one name segment of letters,
/// digits, `_` and `-`.
const MAP: &[(&[&str], &str, &str)] = &[
    // §10.1 Core lifecycle and request.
    (
        &["init", "plugins_loaded"],
        "module start lifecycle",
        "good",
    ),
    (&["after_setup_theme"], "theme.toml declarations", "good"),
    (&["wp_loaded"], "module start lifecycle", "poor"),
    (
        &["parse_request", "query_vars", "request"],
        "route table and typed route params",
        "partial",
    ),
    (
        &["template_redirect"],
        "render.page.before (PageDirectives.redirect)",
        "good",
    ),
    (
        &["template_include"],
        "template selection by route kind and type",
        "partial",
    ),
    (
        &["send_headers", "wp_headers"],
        "render.page.before (PageDirectives.headers)",
        "good",
    ),
    (
        &[
            "gettext",
            "gettext_with_context",
            "ngettext",
            "ngettext_with_context",
        ],
        "i18n catalogue overrides",
        "partial",
    ),
    // §10.2 Content.
    (
        &["save_post", "save_post_{x}"],
        "content.<type>.saved@1 or content.before-save@1",
        "good",
    ),
    (
        &["wp_insert_post_data", "wp_insert_post_empty_content"],
        "content.before-save@1",
        "good",
    ),
    (
        &["transition_post_status", "publish_post"],
        "content.<type>.published@1",
        "good",
    ),
    (
        &["before_delete_post", "delete_post", "deleted_post"],
        "content.before-delete@1 / content.<type>.deleted@1",
        "good",
    ),
    (
        &["wp_trash_post", "trashed_post", "untrashed_post"],
        "content.<type>.trashed@1 / restored@1",
        "good",
    ),
    (&["the_content"], "render.content.transform@1", "partial"),
    (&["the_title"], "render.field.transform@1", "partial"),
    (
        &[
            "the_excerpt",
            "get_the_excerpt",
            "excerpt_length",
            "excerpt_more",
        ],
        "the excerpt field and section settings",
        "partial",
    ),
    (
        &["body_class", "post_class"],
        "render.page.before (PageDirectives.body_classes)",
        "good",
    ),
    (&["pre_get_posts"], "content.query.scope@1", "partial"),
    (&["wp_insert_post"], "content.<type>.created@1", "good"),
    (
        &["add_meta_boxes", "add_meta_boxes_{x}"],
        "schema field groups",
        "good",
    ),
    // §10.3 Theme, assets, menus, widgets.
    (&["wp_enqueue_scripts"], "declarative assets", "good"),
    (
        &["wp_head", "wp_footer", "wp_body_open"],
        "theme slot contributions",
        "good",
    ),
    (
        &["wp_nav_menu_items"],
        "navigation.items.transform@1",
        "partial",
    ),
    (
        &[
            "wp_nav_menu_objects",
            "wp_get_nav_menu_items",
            "nav_menu_css_class",
            "nav_menu_link_attributes",
        ],
        "navigation.items.transform@1",
        "good",
    ),
    (&["widgets_init"], "sections in templates", "partial"),
    (&["customize_register"], "theme settings", "poor"),
    (
        &[
            "intermediate_image_sizes",
            "intermediate_image_sizes_advanced",
        ],
        "image variant declarations",
        "good",
    ),
    (
        &[
            "wp_get_attachment_image_attributes",
            "wp_calculate_image_srcset",
        ],
        "media renderer settings",
        "partial",
    ),
    // §10.4 Admin.
    (
        &["admin_menu", "network_admin_menu"],
        "manifest admin.nav",
        "good",
    ),
    (&["admin_init"], "start lifecycle or a command", "poor"),
    (
        &[
            "admin_enqueue_scripts",
            "admin_head",
            "admin_footer",
            "admin_print_styles",
            "admin_print_scripts",
        ],
        "custom admin components",
        "poor",
    ),
    (
        &["admin_notices", "all_admin_notices"],
        "admin.notices@1",
        "partial",
    ),
    (
        &[
            "manage_posts_columns",
            "manage_pages_columns",
            "manage_{x}_posts_columns",
            "manage_{x}_posts_custom_column",
            "manage_edit-{x}_columns",
        ],
        "schema [admin].list_columns",
        "good",
    ),
    (
        &["bulk_actions-{x}", "handle_bulk_actions-{x}"],
        "commands on a list of ids",
        "good",
    ),
    (
        &[
            "plugin_action_links",
            "plugin_action_links_{x}",
            "plugin_row_meta",
        ],
        "the generated settings page",
        "good",
    ),
    // §10.5 REST and auth.
    (&["rest_api_init"], "commands and queries", "good"),
    (
        &["rest_prepare_{x}"],
        "output schema and computed query fields",
        "partial",
    ),
    (
        &["rest_pre_dispatch", "rest_authentication_errors"],
        "auth-provider contract or route middleware",
        "partial",
    ),
    (&["authenticate"], "auth-provider contract", "partial"),
    (&["wp_authenticate_user"], "auth.before-login@1", "good"),
    (&["wp_login"], "user.logged-in@1", "good"),
    (&["wp_logout"], "user.logged-out@1", "good"),
    (&["wp_login_failed"], "user.login-failed@1", "good"),
    (
        &["login_form", "login_enqueue_scripts", "login_head"],
        "login page sections",
        "partial",
    ),
    (
        &["login_redirect", "logout_redirect"],
        "auth.login.redirect@1",
        "good",
    ),
    (&["user_register"], "user.registered@1", "good"),
    (&["profile_update"], "user.updated@1", "good"),
    (&["delete_user", "deleted_user"], "user.deleted@1", "good"),
    (
        &["retrieve_password", "lostpassword_post", "password_reset"],
        "the core reset flow and user.password-reset@1",
        "partial",
    ),
    (
        &[
            "wp_mail",
            "wp_mail_from",
            "wp_mail_from_name",
            "wp_mail_content_type",
            "phpmailer_init",
        ],
        "email settings and templates",
        "partial",
    ),
    // §10.6 Media.
    (
        &["wp_handle_upload_prefilter"],
        "media.before-upload@1",
        "good",
    ),
    (&["add_attachment"], "media.uploaded@1", "good"),
    (
        &["wp_generate_attachment_metadata"],
        "media.processed@1",
        "partial",
    ),
    (&["upload_mimes"], "media settings (allowed types)", "good"),
    // §10.7 Cron.
    (&["cron_schedules"], "jobs with cron syntax", "good"),
    // §10.8 Comments.
    (&["preprocess_comment"], "comments.before-create@1", "good"),
    (&["pre_comment_approved"], "comments.moderate@1", "good"),
    (
        &["comment_post", "wp_insert_comment"],
        "comments.comment.created@1",
        "good",
    ),
    (
        &["transition_comment_status", "wp_set_comment_status"],
        "comments.comment.status-changed@1",
        "good",
    ),
    (&["comment_text"], "render.content.transform@1", "partial"),
    // §10.9 Options and settings.
    (
        &["update_option_{x}", "updated_option", "add_option_{x}"],
        "settings.changed@1",
        "good",
    ),
    // §10.10 WooCommerce.
    (
        &[
            "woocommerce_before_calculate_totals",
            "woocommerce_cart_calculate_fees",
        ],
        "commerce.pricing.pipeline@1",
        "partial",
    ),
    (
        &["woocommerce_payment_gateways"],
        "commerce.payment-provider@1",
        "partial",
    ),
    (
        &["woocommerce_add_to_cart_validation"],
        "commerce.cart.validate@1",
        "good",
    ),
    (
        &[
            "woocommerce_checkout_process",
            "woocommerce_after_checkout_validation",
        ],
        "commerce.order.validate@1",
        "good",
    ),
    (
        &["woocommerce_checkout_fields"],
        "the checkout field schema",
        "partial",
    ),
    (
        &[
            "woocommerce_checkout_order_processed",
            "woocommerce_new_order",
        ],
        "commerce.order.created@1",
        "good",
    ),
    (
        &[
            "woocommerce_order_status_changed",
            "woocommerce_order_status_{x}",
        ],
        "commerce.order.status-changed@1",
        "good",
    ),
    (
        &["woocommerce_payment_complete"],
        "commerce.order.paid@1",
        "good",
    ),
    (
        &["woocommerce_order_refunded", "woocommerce_create_refund"],
        "commerce.order.refund@1 / refunded@1",
        "good",
    ),
    (
        &[
            "woocommerce_product_get_price",
            "woocommerce_get_price_html",
        ],
        "a pricing step and the theme template",
        "partial",
    ),
    (
        &["woocommerce_package_rates", "woocommerce_shipping_methods"],
        "commerce.shipping-provider@1",
        "partial",
    ),
    (
        &["woocommerce_email_classes", "woocommerce_email_{x}"],
        "commerce email templates",
        "partial",
    ),
    (
        &["woocommerce_product_query"],
        "content.query.scope@1",
        "partial",
    ),
];

/// §11: hooks that can't be mapped faithfully, with why.
const GAPS: &[(&[&str], &str)] = &[
    (
        &["all"],
        "fires for every hook with untyped arguments; there is no global hook bus (replaced by tracing)",
    ),
    (
        &[
            "query",
            "posts_where",
            "posts_join",
            "posts_clauses",
            "posts_orderby",
            "posts_request",
            "posts_fields",
            "posts_groupby",
            "posts_distinct",
            "post_limits",
            "posts_where_paged",
            "posts_join_paged",
        ],
        "mutates raw SQL; queries here are a typed AST with permission predicates (use content.query.scope@1)",
    ),
    (
        &["option_{x}", "pre_option_{x}", "default_option_{x}"],
        "rewrites a setting at read time; settings are typed and cached per release",
    ),
    (
        &["shutdown"],
        "a side effect after the response; it becomes an event or a job",
    ),
    (
        &["map_meta_cap", "user_has_cap"],
        "rewrites permission checks, which are declared and can't be changed by code",
    ),
];

/// `{status}_{type}` (WordPress's status transition actions).
const STATUSES: &[&str] = &[
    "publish",
    "draft",
    "pending",
    "private",
    "future",
    "trash",
    "new",
    "inherit",
    "auto-draft",
];

fn matches(pattern: &str, hook: &str) -> bool {
    let Some((pre, post)) = pattern.split_once("{x}") else {
        return pattern == hook;
    };
    hook.len() > pre.len() + post.len()
        && hook.starts_with(pre)
        && hook.ends_with(post)
        && hook[pre.len()..hook.len() - post.len()]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Where `hook` goes. `own` says whether the plugin fires it itself.
pub fn classify(hook: &str, own: bool) -> Class {
    if let Some((_, why)) = GAPS
        .iter()
        .find(|(names, _)| names.iter().any(|p| matches(p, hook)))
    {
        return Class::Gap {
            reason: (*why).to_string(),
        };
    }
    if let Some((_, native, fidelity)) = MAP
        .iter()
        .find(|(names, ..)| names.iter().any(|p| matches(p, hook)))
    {
        return Class::Mapped { native, fidelity };
    }
    if let Some((status, _)) = hook.split_once('_')
        && STATUSES.contains(&status)
    {
        return Class::Mapped {
            native: "content.<type>.published@1 (and unpublished, trashed)",
            fidelity: "good",
        };
    }
    if own {
        return Class::Own;
    }
    Class::Gap {
        reason: "no counterpart in the hook map: the conversion has to find one, or report it"
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_are_mapped_or_gaps() {
        assert_eq!(
            classify("save_post_event", false),
            Class::Mapped {
                native: "content.<type>.saved@1 or content.before-save@1",
                fidelity: "good"
            }
        );
        assert!(matches!(
            classify("the_content", false),
            Class::Mapped {
                fidelity: "partial",
                ..
            }
        ));
        assert!(matches!(
            classify("publish_event", false),
            Class::Mapped { .. }
        ));
        assert!(matches!(classify("posts_where", false), Class::Gap { .. }));
        assert!(matches!(
            classify("pre_option_blogname", false),
            Class::Gap { .. }
        ));
        assert!(
            matches!(classify("option_x", true), Class::Gap { .. }),
            "a gap even when it's the plugin's own name"
        );
        assert_eq!(classify("toc_plus_render", true), Class::Own);
        assert!(matches!(
            classify("some_unknown_hook", false),
            Class::Gap { .. }
        ));
        assert!(
            !matches("save_post_{x}", "save_post_"),
            "a placeholder matches something"
        );
    }
}
