//! The static inventory (E16c-09, `docs/migration/plugins.md` §1 step 1): a
//! scan of the plugin's PHP as text. Comments are dropped by a small lexer
//! (strings kept), then calls of the WordPress functions that declare things
//! are read argument by argument. A name that's a plain string literal is
//! recorded; one that's computed is recorded as computed (for hooks, a gap).
//!
//! Every hook the plugin adds is classed against the hook map ([`crate::hooks`]):
//! mapped, the plugin's own (it fires it too), or a gap.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::archive::Plugin;
use crate::hooks::{self, Class};

#[derive(Debug, Clone, Serialize)]
pub struct Hook {
    /// The hook's name, or its source text when computed.
    pub name: String,
    pub computed: bool,
    /// `action` or `filter`.
    pub kind: &'static str,
    /// The priority as written (`10` when there's none).
    pub priority: String,
    /// `file:line`.
    pub at: String,
    pub class: Class,
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    /// The name (or source text when computed), and where.
    pub name: String,
    pub at: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Inventory {
    pub php_files: usize,
    pub php_lines: usize,
    pub hooks: Vec<Hook>,
    /// Hooks the plugin fires itself (`do_action`, `apply_filters`).
    pub fires: Vec<Found>,
    pub shortcodes: Vec<Found>,
    pub blocks: Vec<Found>,
    pub post_types: Vec<Found>,
    pub taxonomies: Vec<Found>,
    pub meta: Vec<Found>,
    pub options: Vec<Found>,
    pub settings: Vec<Found>,
    pub tables: Vec<Found>,
    pub rest_routes: Vec<Found>,
    pub cron: Vec<Found>,
    pub mail: Vec<Found>,
    /// Hosts the plugin calls (literal URLs in HTTP calls), and calls whose
    /// address is computed.
    pub remote: Vec<Found>,
    pub admin_pages: Vec<Found>,
    pub assets: Vec<Found>,
    /// `activation`, `deactivation`, `uninstall`.
    pub lifecycle: Vec<Found>,
    /// Licence-key and update-server code: never reimplemented (§4).
    pub licence_code: Vec<Found>,
    /// Bundled libraries (`vendor/…`): scanned only for licence and update
    /// code; their own hooks and tables are dependencies, not the plugin's.
    pub libraries: Vec<String>,
    /// Patterns that can't be mapped faithfully (§11) beyond hooks: pluggable
    /// overrides, removing others' callbacks, output buffering, globals.
    pub unmappable: Vec<Found>,
}

impl Inventory {
    /// Hooks that are gaps.
    pub fn gaps(&self) -> impl Iterator<Item = &Hook> {
        self.hooks
            .iter()
            .filter(|h| matches!(h.class, Class::Gap { .. }))
    }
}

/// Markers of licence-key and update-server code.
const LICENCE_CODE: &[&str] = &[
    "pre_set_site_transient_update_plugins",
    "site_transient_update_plugins",
    "plugins_api",
    "upgrader_pre_download",
    "edd_sl_plugin_updater",
    "puc_v4_factory",
    "pucfactory",
    "license_key",
    "licence_key",
    "activate_license",
    "check_license",
    "deactivate_license",
];

/// `src` without comments (`//`, `#`, `/* */`), strings and line breaks kept,
/// so offsets map to the same lines.
pub fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    // Outside `<?php … ?>` is HTML: kept as is.
    let mut php = false;
    while i < b.len() {
        if !php {
            if b[i..].starts_with(b"<?php") || b[i..].starts_with(b"<?=") {
                php = true;
            }
            let c = src[i..].chars().next().expect("in bounds");
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        match b[i] {
            b'?' if b[i..].starts_with(b"?>") => {
                php = false;
                out.push_str("?>");
                i += 2;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' && !b[i..].starts_with(b"?>") {
                    i += 1;
                }
            }
            b'#' if b.get(i + 1) != Some(&b'[') => {
                while i < b.len() && b[i] != b'\n' && !b[i..].starts_with(b"?>") {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                for c in src[i..end].chars() {
                    if c == '\n' {
                        out.push('\n');
                    }
                }
                i = end;
            }
            q @ (b'\'' | b'"') => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                out.push_str(&src[start..i]);
            }
            _ => {
                let c = src[i..].chars().next().expect("in bounds");
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// Each call of `func(` in `code` (not a method, not its definition): its
/// byte offset and top-level arguments, as source text.
pub fn calls(code: &str, func: &str) -> Vec<(usize, Vec<String>)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = code[from..].find(func) {
        let at = from + pos;
        from = at + func.len();
        let before = code[..at].trim_end();
        let word_before = code[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '\\');
        if word_before
            || before.ends_with("->")
            || before.ends_with("::")
            || before.ends_with("function")
        {
            continue;
        }
        let rest = &code[at + func.len()..];
        let Some(open) = rest.find(|c: char| !c.is_whitespace()) else {
            continue;
        };
        if !rest[open..].starts_with('(') {
            continue;
        }
        if let Some(args) = arguments(&rest[open + 1..]) {
            out.push((at, args));
        }
    }
    out
}

/// The top-level, comma-separated arguments up to the matching `)`.
fn arguments(s: &str) -> Option<Vec<String>> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut args = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth > 0 => depth -= 1,
            b')' => {
                let last = s[start..i].trim();
                if !last.is_empty() {
                    args.push(last.to_string());
                }
                return Some(args);
            }
            b',' if depth == 0 => {
                args.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A plain string literal's value (no interpolation, no concatenation).
pub fn literal(arg: &str) -> Option<String> {
    let a = arg.trim();
    let q = a.chars().next()?;
    if !(q == '\'' || q == '"') || !a.ends_with(q) || a.len() < 2 {
        return None;
    }
    let inner = &a[1..a.len() - 1];
    if inner.contains(q) && !inner.contains('\\') {
        return None;
    }
    if q == '"' && inner.contains('$') {
        return None;
    }
    Some(inner.replace("\\'", "'").replace("\\\"", "\""))
}

/// The 1-based line of byte `at`, from the file's newline offsets.
fn line_of(newlines: &[usize], at: usize) -> usize {
    newlines.partition_point(|&n| n < at) + 1
}

/// The bundled library a file belongs to (`vendor/<org>/<name>`, a vendored
/// Action Scheduler): dependencies, not the plugin's own behaviour.
pub fn library_of(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    if let Some(i) = parts
        .iter()
        .position(|p| *p == "vendor" || *p == "node_modules")
    {
        let rest = &parts[i + 1..];
        return Some(match rest {
            [org, name, _, ..] if !org.is_empty() => format!("{org}/{name}"),
            [one, ..] => one.trim_end_matches(".php").to_string(),
            [] => "vendor".to_string(),
        });
    }
    parts
        .contains(&"action-scheduler")
        .then(|| "woocommerce/action-scheduler".to_string())
}

fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

/// Hosts in literal `http(s)://` URLs in `text`.
fn hosts(text: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"https?://([A-Za-z0-9.-]+)"#).expect("static regex");
    re.captures_iter(text)
        .map(|c| c[1].to_ascii_lowercase())
        .collect()
}

pub fn scan(plugin: &Plugin) -> Inventory {
    let mut inv = Inventory::default();
    let mut adds: Vec<(String, bool, &'static str, String, String)> = Vec::new();
    let mut fired: BTreeSet<String> = BTreeSet::new();
    let table_re = regex::Regex::new(r#"\$wpdb->prefix\s*\.\s*['"]([A-Za-z0-9_]+)['"]|\{\$wpdb->prefix\}([A-Za-z0-9_]+)|(?i)CREATE TABLE (?:IF NOT EXISTS )?[`'"]?([A-Za-z_][A-Za-z0-9_]*)"#).expect("static regex");
    let mut tables = BTreeSet::new();
    let mut libraries = BTreeSet::new();
    let pluggable = regex::Regex::new(r"function_exists\s*\(\s*['\x22](wp_[a-z_]+)['\x22]\s*\)")
        .expect("static regex");
    for (path, src) in plugin.php() {
        inv.php_files += 1;
        inv.php_lines += src.lines().count();
        let code = strip_comments(src);
        let newlines: Vec<usize> = code.match_indices('\n').map(|(i, _)| i).collect();
        let at = |pos: usize| format!("{path}:{}", line_of(&newlines, pos));
        let found = |name: &str, pos: usize| Found {
            name: name.to_string(),
            at: at(pos),
        };
        // Licence-key and update-server code (§4: never reimplemented),
        // wherever it is: it's often a vendored updater.
        let lower = code.to_ascii_lowercase();
        for needle in LICENCE_CODE {
            if let Some(pos) = lower.find(needle) {
                inv.licence_code.push(found(needle, pos));
            }
        }
        if let Some(lib) = library_of(path) {
            libraries.insert(lib);
            continue;
        }
        let name_of = |arg: Option<&String>| -> String {
            arg.map_or_else(String::new, |a| {
                literal(a).unwrap_or_else(|| format!("(computed) {}", short(a)))
            })
        };

        for (func, kind) in [("add_action", "action"), ("add_filter", "filter")] {
            for (pos, args) in calls(&code, func) {
                let Some(first) = args.first() else { continue };
                let (name, computed) = match literal(first) {
                    Some(n) => (n, false),
                    None => (short(first), true),
                };
                let priority = args.get(2).map_or_else(|| "10".to_string(), |p| short(p));
                adds.push((name, computed, kind, priority, at(pos)));
            }
        }
        for func in [
            "do_action",
            "apply_filters",
            "do_action_ref_array",
            "apply_filters_ref_array",
        ] {
            for (pos, args) in calls(&code, func) {
                if let Some(first) = args.first() {
                    let name = name_of(Some(first));
                    fired.insert(name.clone());
                    inv.fires.push(found(&name, pos));
                }
            }
        }
        let record = |list: &mut Vec<Found>, func: &str, arg: usize| {
            for (pos, args) in calls(&code, func) {
                list.push(found(&name_of(args.get(arg)), pos));
            }
        };
        record(&mut inv.shortcodes, "add_shortcode", 0);
        record(&mut inv.blocks, "register_block_type", 0);
        record(&mut inv.post_types, "register_post_type", 0);
        record(&mut inv.taxonomies, "register_taxonomy", 0);
        record(&mut inv.meta, "register_meta", 1);
        record(&mut inv.meta, "register_post_meta", 1);
        for func in ["get_option", "update_option", "add_option", "delete_option"] {
            record(&mut inv.options, func, 0);
        }
        record(&mut inv.settings, "register_setting", 1);
        record(&mut inv.cron, "wp_schedule_event", 2);
        record(&mut inv.cron, "wp_schedule_single_event", 1);
        for (pos, args) in calls(&code, "register_rest_route") {
            let route = format!("{}{}", name_of(args.first()), name_of(args.get(1)));
            inv.rest_routes.push(found(&route, pos));
        }
        for (pos, args) in calls(&code, "wp_mail") {
            inv.mail
                .push(found(&format!("to {}", name_of(args.first())), pos));
        }
        for func in [
            "wp_remote_get",
            "wp_remote_post",
            "wp_remote_request",
            "wp_remote_head",
            "wp_safe_remote_get",
            "wp_safe_remote_post",
            "wp_safe_remote_request",
            "curl_init",
            "file_get_contents",
            "fsockopen",
        ] {
            for (pos, args) in calls(&code, func) {
                let Some(first) = args.first() else { continue };
                let hs = hosts(first);
                if hs.is_empty() {
                    // file_get_contents of a local path isn't remote.
                    if func != "file_get_contents" || first.contains("http") {
                        inv.remote
                            .push(found(&format!("(computed) {}", short(first)), pos));
                    }
                }
                for h in hs {
                    inv.remote.push(found(&h, pos));
                }
            }
        }
        for func in [
            "add_menu_page",
            "add_submenu_page",
            "add_options_page",
            "add_management_page",
            "add_theme_page",
            "add_users_page",
            "add_dashboard_page",
        ] {
            // The page title comes first (after the parent for submenus).
            let arg = usize::from(func == "add_submenu_page");
            record(&mut inv.admin_pages, func, arg);
        }
        for func in [
            "wp_enqueue_script",
            "wp_enqueue_style",
            "wp_register_script",
            "wp_register_style",
        ] {
            record(&mut inv.assets, func, 0);
        }
        for (func, what) in [
            ("register_activation_hook", "activation"),
            ("register_deactivation_hook", "deactivation"),
            ("register_uninstall_hook", "uninstall"),
        ] {
            for (pos, _) in calls(&code, func) {
                inv.lifecycle.push(found(what, pos));
            }
        }
        for c in table_re.captures_iter(&code) {
            if let Some(t) = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)) {
                tables.insert((
                    t.as_str().to_string(),
                    at(c.get(0).map_or(0, |m| m.start())),
                ));
            }
        }

        // Patterns that don't map (§11).
        for (needle, what) in [
            ("ob_start(", "output buffering"),
            ("$globals[", "writes globals"),
            ("global $wp_query", "the global query object"),
            ("global $wp_filter", "the global hook table"),
            ("global $wp_rewrite", "the global rewrite object"),
            ("doing_filter(", "hook introspection"),
            ("current_filter(", "hook introspection"),
            ("did_action(", "hook introspection"),
        ] {
            if let Some(pos) = lower.find(needle) {
                inv.unmappable.push(found(what, pos));
            }
        }
        for func in [
            "remove_action",
            "remove_filter",
            "remove_all_actions",
            "remove_all_filters",
        ] {
            for (pos, args) in calls(&code, func) {
                inv.unmappable.push(found(
                    &format!(
                        "{func} {}: modules can't unregister each other",
                        name_of(args.first())
                    ),
                    pos,
                ));
            }
        }
        // A pluggable override: `function wp_mail(` behind function_exists.
        for c in pluggable.captures_iter(&code) {
            let f = &c[1];
            if code.contains(&format!("function {f}(")) || code.contains(&format!("function {f} ("))
            {
                inv.unmappable.push(found(
                    &format!("pluggable override of {f}"),
                    c.get(0).map_or(0, |m| m.start()),
                ));
            }
        }
    }
    for (path, src) in &plugin.files {
        if path.ends_with("block.json")
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(src)
            && let Some(name) = v["name"].as_str()
        {
            inv.blocks.push(Found {
                name: name.to_string(),
                at: path.clone(),
            });
        }
        if path == "uninstall.php" {
            inv.lifecycle.push(Found {
                name: "uninstall".into(),
                at: path.clone(),
            });
        }
    }
    inv.tables = tables
        .into_iter()
        .map(|(name, at)| Found { name, at })
        .collect();
    let mut names = BTreeSet::new();
    inv.tables.retain(|f| names.insert(f.name.clone()));
    inv.libraries = libraries.into_iter().collect();
    let mut seen = BTreeMap::new();
    for (name, computed, kind, priority, at) in adds {
        let class = if computed {
            Class::Gap {
                reason: "a hook name computed at runtime can't be typed".into(),
            }
        } else {
            hooks::classify(&name, fired.contains(&name))
        };
        seen.entry((name.clone(), at.clone())).or_insert(Hook {
            name,
            computed,
            kind,
            priority,
            at,
            class,
        });
    }
    inv.hooks = seen.into_values().collect();
    // Options and remote hosts once each.
    for list in [
        &mut inv.options,
        &mut inv.remote,
        &mut inv.licence_code,
        &mut inv.assets,
    ] {
        let mut names = BTreeSet::new();
        list.retain(|f| names.insert(f.name.clone()));
    }
    inv
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(files: &[(&str, &str)]) -> Plugin {
        Plugin {
            folder: Some("p".into()),
            files: files
                .iter()
                .map(|(p, s)| ((*p).to_string(), (*s).to_string()))
                .collect(),
            other: vec![],
        }
    }

    /// The scan reads untrusted text: whatever it is, it never panics.
    #[test]
    fn any_input_scans_without_panicking() {
        let pieces = [
            "<?php",
            "?>",
            "<?=",
            "//",
            "#",
            "#[",
            "/*",
            "*/",
            "'",
            "\"",
            "\\",
            "\n",
            " ",
            "(",
            ")",
            ",",
            "—",
            "é",
            "日本",
            "😀",
            "add_action(",
            "add_filter( '",
            "do_action(",
            "CREATE TABLE ",
            "$wpdb->prefix . '",
            "{$wpdb->prefix}",
            "wp_remote_get( 'https://",
            "function_exists( 'wp_",
            "register_rest_route(",
            "x",
            "_",
            "->",
            "::",
            "function ",
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..3000 {
            let mut src = String::new();
            for _ in 0..(seed % 60) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                src.push_str(pieces[(seed % pieces.len() as u64) as usize]);
            }
            let _ = strip_comments(&src);
            let _ = scan(&plugin(&[("p.php", &src)]));
            for f in ["add_action", "register_rest_route", "wp_remote_get"] {
                let _ = calls(&src, f);
            }
        }
    }

    #[test]
    fn libraries_are_dependencies() {
        assert_eq!(
            library_of("vendor/woocommerce/action-scheduler/x.php").as_deref(),
            Some("woocommerce/action-scheduler")
        );
        assert_eq!(
            library_of("vendor/autoload.php").as_deref(),
            Some("autoload")
        );
        assert_eq!(
            library_of("lib/action-scheduler/a.php").as_deref(),
            Some("woocommerce/action-scheduler")
        );
        assert_eq!(library_of("inc/a.php"), None);
        let inv = scan(&plugin(&[
            ("p.php", "<?php add_action('init', 'f');"),
            (
                "vendor/acme/lib/l.php",
                "<?php add_filter('posts_where', 'w'); $wpdb->query(\"CREATE TABLE {$wpdb->prefix}lib_t (id int)\"); add_filter('plugins_api', 'u');",
            ),
        ]));
        assert_eq!(inv.libraries, ["acme/lib"]);
        assert_eq!(inv.hooks.len(), 1);
        assert!(inv.tables.is_empty());
        assert_eq!(
            inv.licence_code[0].name, "plugins_api",
            "licence code counts wherever it is"
        );
    }

    #[test]
    fn comments_go_strings_stay() {
        let s = strip_comments(
            "<?php\n// add_action('x', 'y');\n$a = 'a // b'; /* add_filter('z') */ # c\nadd_action('init', 'f');",
        );
        assert!(!s.contains("'x'") && !s.contains("'z'"));
        assert!(s.contains("'a // b'") && s.contains("add_action('init'"));
        assert_eq!(s.lines().count(), 4, "lines are kept");
        // Multibyte text in comments and strings never splits a character.
        let s = strip_comments("<?php\n// a — b ?> é\n# c — d\n/* — */ $x = '—';\n");
        assert!(s.contains("'—'") && s.contains("?> é"));
    }

    #[test]
    fn calls_and_literals() {
        let c = calls(
            "add_action( 'save_post', array( $this, 'save' ), 20, 2 ); $x->add_action('no'); function add_action() {}",
            "add_action",
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].1, ["'save_post'", "array( $this, 'save' )", "20", "2"]);
        assert_eq!(literal("'it\\'s'").as_deref(), Some("it's"));
        assert_eq!(literal("\"save_post_{$type}\""), None);
        assert_eq!(literal("'a' . $b"), None);
    }

    #[test]
    fn a_plugin_is_inventoried() {
        let src = r#"<?php
/* Plugin Name: Test */
add_action( 'init', 'reg' );
add_filter( 'the_content', 'toc', 99 );
add_filter( 'posts_where', 'w' );
add_action( "save_post_{$t}", 'x' );
add_action( 'my_plugin_ready', 'go' );
do_action( 'my_plugin_ready' );
add_shortcode( 'toc', 'sc' );
register_post_type( 'book', array() );
register_rest_route( 'tp/v1', '/items', array() );
wp_schedule_event( time(), 'daily', 'tp_daily' );
wp_mail( $to, 'Hi', 'Body' );
wp_remote_get( 'https://api.example.com/v1/x' );
add_options_page( 'TOC', 'TOC', 'manage_options', 'toc', 'page' );
wp_enqueue_script( 'toc-js', 'x.js' );
global $wpdb; $wpdb->query( "CREATE TABLE {$wpdb->prefix}tp_items (id int)" );
update_option( 'tp_settings', 1 ); get_option( 'tp_settings' );
register_activation_hook( __FILE__, 'act' );
remove_action( 'wp_head', 'wp_generator' );
if ( ! function_exists( 'wp_mail' ) ) { function wp_mail( $a ) {} }
$k = get_option( 'tp_license_key' );
"#;
        let inv = scan(&plugin(&[("test.php", src)]));
        let class = |n: &str| {
            inv.hooks
                .iter()
                .find(|h| h.name.contains(n))
                .map(|h| h.class.clone())
                .unwrap()
        };
        assert!(matches!(
            class("init"),
            Class::Mapped {
                fidelity: "good",
                ..
            }
        ));
        assert!(matches!(class("the_content"), Class::Mapped { .. }));
        assert!(matches!(class("posts_where"), Class::Gap { .. }));
        assert!(matches!(class("save_post_"), Class::Gap { .. }), "computed");
        assert_eq!(class("my_plugin_ready"), Class::Own);
        assert_eq!(
            inv.hooks
                .iter()
                .find(|h| h.name == "the_content")
                .unwrap()
                .priority,
            "99"
        );
        assert_eq!(inv.gaps().count(), 2);
        assert_eq!(inv.shortcodes[0].name, "toc");
        assert_eq!(inv.post_types[0].name, "book");
        assert_eq!(inv.rest_routes[0].name, "tp/v1/items");
        assert_eq!(inv.cron[0].name, "tp_daily");
        assert_eq!(inv.mail.len(), 1);
        assert_eq!(inv.remote[0].name, "api.example.com");
        assert_eq!(inv.admin_pages[0].name, "TOC");
        assert_eq!(inv.assets[0].name, "toc-js");
        assert_eq!(inv.tables[0].name, "tp_items");
        assert_eq!(inv.options.len(), 2, "{:?}", inv.options);
        assert_eq!(inv.lifecycle[0].name, "activation");
        assert!(
            inv.unmappable
                .iter()
                .any(|f| f.name.starts_with("remove_action wp_head"))
        );
        assert!(
            inv.unmappable
                .iter()
                .any(|f| f.name == "pluggable override of wp_mail")
        );
        assert!(inv.licence_code.iter().any(|f| f.name == "license_key"));
        assert_eq!(
            inv.hooks
                .iter()
                .find(|h| h.name == "the_content")
                .unwrap()
                .at,
            "test.php:4"
        );
    }
}
