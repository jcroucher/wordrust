//! What a WordPress export contains: the wizard's Inventory step and the
//! input to the mapping plan (docs/migration/site.md §3). A read-only pass
//! over a parsed WXR; every map is ordered, so the JSON is stable.
//!
//! Facts only a database dump carries (password-hash formats, roles, table
//! charsets, options) and media file checks against an uploads copy are added
//! by later stages.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::blocks::{Block, parse_blocks};
use crate::convert::{Support, block_support, shortcode_support};
use crate::php::{self, UnserializeError};
use crate::shortcodes::find_shortcodes;
use crate::wxr::{Item, Wxr};

/// Distinct values are counted exactly up to this many per meta key.
const DISTINCT_CAP: usize = 1000;
/// Longest sample value shown, in characters.
const SAMPLE_CHARS: usize = 80;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Inventory {
    pub source: Source,
    /// Post type → counts. Includes attachments, menu items, blocks, ….
    pub post_types: BTreeMap<String, PostType>,
    pub taxonomies: BTreeMap<String, Taxonomy>,
    /// Post type → meta key → what its values look like.
    pub fields: BTreeMap<String, BTreeMap<String, Field>>,
    pub authors: u64,
    pub comments: Comments,
    pub media: Media,
    /// Block name → use. Inner blocks count too.
    pub blocks: BTreeMap<String, BlockUse>,
    /// Posts and pages written in the classic editor (no blocks).
    pub classic_items: u64,
    /// Shortcode tag → use.
    pub shortcodes: BTreeMap<String, ShortcodeUse>,
    /// Plugins whose data or markup the export references.
    pub plugins: BTreeMap<String, Plugin>,
    pub features: Features,
    pub data_quality: DataQuality,
    /// Accounts from a database dump or CSV, when one came with the export
    /// (WXR has no users, only authors).
    #[serde(default)]
    pub users: Option<UsersSummary>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsersSummary {
    /// `dump` or `csv`.
    pub source: String,
    pub total: u64,
    /// WordPress role → accounts holding it.
    pub by_role: BTreeMap<String, u64>,
    /// `wordpress-bcrypt`, `phpass`, `bcrypt`, `md5`, `none`, `other` → accounts.
    pub hash_formats: BTreeMap<String, u64>,
    pub without_email: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Source {
    pub kind: String,
    pub title: String,
    pub site_url: String,
    pub wxr_version: String,
    /// From the export's `<generator>`, when WordPress wrote one.
    pub wordpress_version: Option<String>,
    pub language: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PostType {
    pub total: u64,
    pub by_status: BTreeMap<String, u64>,
    /// Some item has a parent (pages, hierarchical custom types).
    pub hierarchical: bool,
    /// Registered by WordPress itself.
    pub builtin: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Taxonomy {
    pub terms: u64,
    pub hierarchical: bool,
    pub builtin: bool,
    /// Term assignments on items.
    pub assignments: u64,
    /// Post type → assignments.
    pub used_by: BTreeMap<String, u64>,
    pub term_meta_keys: BTreeSet<String>,
}

/// What a meta key's values look like. A heuristic: the mapping plan shows it
/// and the user can change the target type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    Empty,
    Bool,
    Int,
    Float,
    Date,
    Datetime,
    /// Integers that are all ids of items in the export (`_thumbnail_id`).
    IdRef,
    Url,
    Email,
    /// PHP-serialized arrays or stdClass.
    Serialized,
    Json,
    Html,
    Text,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub rows: u64,
    /// Items with the key.
    pub items: u64,
    /// Distinct values, exact up to `distinct_capped`.
    pub distinct: u64,
    pub distinct_capped: bool,
    pub kind: FieldKind,
    /// Some item has the key more than once.
    pub multiple: bool,
    /// Who writes it: `WordPress`, `Yoast SEO`, `Advanced Custom Fields`, ….
    pub owner: Option<String>,
    /// WordPress's own bookkeeping (edit locks, trash markers, file paths).
    pub internal: bool,
    /// A first value, shortened; masked for e-mail-like data. `None` for
    /// WordPress bookkeeping, whose values change on every export.
    pub sample: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Comments {
    pub total: u64,
    /// `1` approved, `0` pending, … as WordPress stores them.
    pub by_status: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Media {
    pub attachments: u64,
    /// File extension (lowercase) → attachments.
    pub by_extension: BTreeMap<String, u64>,
    /// Attachments whose file is WordPress's `-scaled` copy of a big original.
    pub scaled: u64,
    /// Attachments on another host than the site (offloaded to a CDN or S3).
    pub offloaded: u64,
    /// Host (lowercase, no `www.`) → attachments served from it.
    #[serde(default)]
    pub hosts: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockUse {
    pub uses: u64,
    pub items: u64,
    pub support: Support,
    /// Uses with no saved HTML: rendered by WordPress (or a plugin) at view time.
    pub empty_saved_html: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcodeUse {
    pub uses: u64,
    pub items: u64,
    pub support: Support,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plugin {
    /// Why we think it was installed: meta keys, block namespaces, shortcodes.
    pub evidence: BTreeSet<String>,
    /// `imported` (its data maps onto native fields) or `reported` (listed, not brought over).
    pub handling: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Features {
    pub menus: u64,
    pub menu_items: u64,
    pub sticky_posts: u64,
    pub password_protected: u64,
    pub reusable_blocks: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DataQuality {
    /// Items whose `post_date_gmt` is the zero date (drafts always are).
    pub zero_gmt_dates: Vec<ItemRef>,
    /// Titles or content that look double-encoded (`CafÃ©`).
    pub mojibake: Vec<ItemRef>,
    /// Serialized meta PHP itself couldn't read (wrong lengths after a naive search-replace).
    pub broken_serialized: Vec<MetaRef>,
    /// Serialized meta holding objects, which are never unserialized.
    pub refused_objects: Vec<MetaRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemRef {
    pub wp_id: u64,
    pub post_type: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MetaRef {
    pub wp_id: u64,
    pub key: String,
    pub detail: String,
}

const BUILTIN_TYPES: &[&str] = &[
    "post",
    "page",
    "attachment",
    "revision",
    "nav_menu_item",
    "custom_css",
    "customize_changeset",
    "oembed_cache",
    "user_request",
    "wp_block",
    "wp_template",
    "wp_template_part",
    "wp_global_styles",
    "wp_navigation",
    "wp_font_family",
    "wp_font_face",
];
const BUILTIN_TAXONOMIES: &[&str] = &[
    "category",
    "post_tag",
    "nav_menu",
    "link_category",
    "post_format",
    "wp_theme",
    "wp_template_part_area",
    "wp_pattern_category",
];
/// Meta WordPress writes for its own bookkeeping.
const WP_INTERNAL: &[&str] = &[
    "_edit_last",
    "_edit_lock",
    "_encloseme",
    "_pingme",
    "_wp_old_slug",
    "_wp_old_date",
    "_wp_trash_meta_status",
    "_wp_trash_meta_time",
    "_wp_trash_meta_comments_status",
    "_wp_desired_post_slug",
    "_wp_attached_file",
    "_wp_attachment_metadata",
    "_wp_attachment_backup_sizes",
    "_wp_attachment_image_alt",
    "_wp_attachment_context",
];
/// Meta WordPress writes that the importer maps onto native fields.
const WP_MAPPED: &[&str] = &["_thumbnail_id", "_wp_page_template"];
/// Meta key prefix → plugin.
const META_OWNERS: &[(&str, &str)] = &[
    ("_yoast_wpseo_", "Yoast SEO"),
    ("rank_math_", "Rank Math"),
    ("_aioseo_", "All in One SEO"),
    ("_elementor_", "Elementor"),
    ("_wpb_", "WPBakery"),
    ("_et_pb_", "Divi"),
    ("_menu_item_", "WordPress"),
    ("_oembed_", "WordPress"),
    ("_wc_", "WooCommerce"),
];
/// Shortcode tag → plugin.
const SHORTCODE_OWNERS: &[(&str, &str)] = &[
    ("caption", "WordPress"),
    ("wp_caption", "WordPress"),
    ("gallery", "WordPress"),
    ("embed", "WordPress"),
    ("audio", "WordPress"),
    ("video", "WordPress"),
    ("playlist", "WordPress"),
    ("contact-form-7", "Contact Form 7"),
    ("contact-form", "Contact Form 7"),
    ("woocommerce_cart", "WooCommerce"),
    ("woocommerce_checkout", "WooCommerce"),
    ("products", "WooCommerce"),
];
/// Plugins whose data the importer maps onto native fields.
const IMPORTED_PLUGINS: &[&str] = &["Yoast SEO", "Rank Math"];

static MOJIBAKE: LazyLock<Regex> = LazyLock::new(|| {
    // UTF-8 read as Windows-1252/Latin-1 and saved again: "Ã©", "â€œ", "Â ".
    Regex::new("Ã[\u{80}-\u{BF}]|â€[œ\u{9D}˜™“”¦]|Â[\u{A0}-\u{BF}]").unwrap()
});

#[derive(Default)]
struct FieldAcc {
    rows: u64,
    items: u64,
    multiple: bool,
    distinct: HashSet<u64>,
    capped: bool,
    sample: Option<String>,
    /// Kinds every non-empty value could still be.
    kinds: Option<BTreeSet<FieldKind>>,
    ints: Vec<u64>,
}

impl Inventory {
    pub fn from_wxr(wxr: &Wxr) -> Inventory {
        let mut inv = Inventory {
            source: source(wxr),
            authors: wxr.authors.len() as u64,
            ..Inventory::default()
        };
        let ids: HashSet<u64> = wxr.items.iter().map(|i| i.post_id).collect();
        let site_host = host(&wxr.channel.base_site_url);
        let mut fields: BTreeMap<String, BTreeMap<String, FieldAcc>> = BTreeMap::new();

        for t in &wxr.terms {
            let tax = inv.taxonomies.entry(t.taxonomy.clone()).or_default();
            tax.terms += 1;
            tax.hierarchical |= !t.parent.is_empty();
            tax.builtin = BUILTIN_TAXONOMIES.contains(&t.taxonomy.as_str());
            tax.term_meta_keys
                .extend(t.meta.iter().map(|(k, _)| k.clone()));
            if t.taxonomy == "nav_menu" {
                inv.features.menus += 1;
            }
        }

        for item in &wxr.items {
            let ty = &item.post_type;
            let pt = inv.post_types.entry(ty.clone()).or_default();
            pt.total += 1;
            *pt.by_status.entry(item.status.clone()).or_default() += 1;
            pt.hierarchical |= item.post_parent != 0 && ty != "attachment";
            pt.builtin = BUILTIN_TYPES.contains(&ty.as_str());

            for tr in &item.terms {
                let tax = inv.taxonomies.entry(tr.domain.clone()).or_default();
                tax.assignments += 1;
                *tax.used_by.entry(ty.clone()).or_default() += 1;
                tax.builtin = BUILTIN_TAXONOMIES.contains(&tr.domain.as_str());
            }
            for c in &item.comments {
                inv.comments.total += 1;
                *inv.comments
                    .by_status
                    .entry(c.approved.clone())
                    .or_default() += 1;
            }
            inv.features.sticky_posts += u64::from(item.is_sticky);
            inv.features.password_protected += u64::from(!item.post_password.is_empty());
            match ty.as_str() {
                "attachment" => inv.media(item, site_host.as_deref()),
                "nav_menu_item" => inv.features.menu_items += 1,
                "wp_block" => inv.features.reusable_blocks += 1,
                _ => {}
            }
            if item.post_date_gmt.is_none() && item.post_date.is_some() && ty != "attachment" {
                inv.data_quality.zero_gmt_dates.push(item_ref(item));
            }
            if MOJIBAKE.is_match(&item.title) || MOJIBAKE.is_match(&item.content) {
                inv.data_quality.mojibake.push(item_ref(item));
            }
            if !matches!(ty.as_str(), "attachment" | "nav_menu_item") {
                inv.content(item);
            }
            inv.meta(item, fields.entry(ty.clone()).or_default());
        }

        let acf = acf_keys(&fields);
        for (ty, keys) in fields {
            let out = inv.fields.entry(ty).or_default();
            for (key, acc) in keys {
                out.insert(key.clone(), finish_field(&key, acc, &ids, &acf));
            }
        }
        inv.plugins = plugins(&inv);
        inv.data_quality.zero_gmt_dates.sort();
        inv.data_quality.mojibake.sort();
        inv.data_quality.broken_serialized.sort();
        inv.data_quality.refused_objects.sort();
        inv
    }

    fn media(&mut self, item: &Item, site_host: Option<&str>) {
        self.media.attachments += 1;
        let url = item.attachment_url.as_deref().unwrap_or_default();
        let file = url.split(['?', '#']).next().unwrap_or_default();
        let name = file.rsplit('/').next().unwrap_or_default();
        if let Some((stem, ext)) = name.rsplit_once('.') {
            *self
                .media
                .by_extension
                .entry(ext.to_ascii_lowercase())
                .or_default() += 1;
            self.media.scaled += u64::from(stem.ends_with("-scaled"));
        }
        if let Some(h) = host(url) {
            let h = h.trim_start_matches("www.").to_string();
            if site_host.is_some_and(|site| site.trim_start_matches("www.") != h) {
                self.media.offloaded += 1;
            }
            *self.media.hosts.entry(h).or_default() += 1;
        }
    }

    /// Blocks and shortcodes in a post, page or other content item.
    fn content(&mut self, item: &Item) {
        if item.content.contains("<!-- wp:") {
            let mut seen = HashSet::new();
            for b in parse_blocks(&item.content) {
                self.block(&b, &mut seen);
            }
        } else if matches!(item.post_type.as_str(), "post" | "page")
            && !item.content.trim().is_empty()
        {
            self.classic_items += 1;
        }
        let mut seen = HashSet::new();
        for sc in find_shortcodes(&item.content)
            .into_iter()
            .filter(|s| !s.escaped)
        {
            let tag = sc.tag.clone();
            let use_ = self
                .shortcodes
                .entry(tag.clone())
                .or_insert_with(|| ShortcodeUse {
                    uses: 0,
                    items: 0,
                    support: shortcode_support(&tag),
                    owner: owner_of(SHORTCODE_OWNERS, &tag, |t, k| t == k),
                });
            use_.uses += 1;
            if seen.insert(tag) {
                use_.items += 1;
            }
        }
    }

    fn block(&mut self, b: &Block, seen: &mut HashSet<String>) {
        if let Some(name) = &b.name {
            let use_ = self.blocks.entry(name.clone()).or_insert_with(|| BlockUse {
                uses: 0,
                items: 0,
                support: block_support(name),
                empty_saved_html: 0,
            });
            use_.uses += 1;
            if b.inner_blocks.is_empty() && b.full_html().trim().is_empty() {
                use_.empty_saved_html += 1;
            }
            if seen.insert(name.clone()) {
                use_.items += 1;
            }
        }
        for inner in &b.inner_blocks {
            self.block(inner, seen);
        }
    }

    fn meta(&mut self, item: &Item, keys: &mut BTreeMap<String, FieldAcc>) {
        let mut on_item: HashMap<&str, u32> = HashMap::new();
        for (key, value) in &item.postmeta {
            let n = on_item.entry(key).or_default();
            *n += 1;
            let acc = keys.entry(key.clone()).or_default();
            acc.rows += 1;
            if *n == 1 {
                acc.items += 1;
            } else {
                acc.multiple = true;
            }
            if acc.distinct.len() < DISTINCT_CAP {
                let mut h = DefaultHasher::new();
                value.hash(&mut h);
                acc.distinct.insert(h.finish());
            } else {
                acc.capped = true;
            }
            if acc.sample.is_none() && !value.trim().is_empty() {
                acc.sample = Some(shorten(value));
            }
            let kinds = kinds_of(value);
            if let Some(serialized_problem) = serialized_problem(value) {
                let r = MetaRef {
                    wp_id: item.post_id,
                    key: key.clone(),
                    detail: serialized_problem.1,
                };
                match serialized_problem.0 {
                    true => self.data_quality.refused_objects.push(r),
                    false => self.data_quality.broken_serialized.push(r),
                }
            }
            if !value.trim().is_empty() {
                if let Ok(i) = value.trim().parse::<u64>() {
                    acc.ints.push(i);
                }
                acc.kinds = Some(match acc.kinds.take() {
                    None => kinds,
                    Some(k) => k.intersection(&kinds).copied().collect(),
                });
            }
        }
    }
}

impl Inventory {
    /// Adds the accounts of a dump or CSV (`source`).
    pub fn add_users(&mut self, users: &[crate::dump::WpUser], source: &str) {
        use crate::passwords::{HashKind, hash_kind};
        let mut s = UsersSummary {
            source: source.into(),
            total: users.len() as u64,
            ..Default::default()
        };
        for u in users {
            for r in &u.roles {
                *s.by_role.entry(r.clone()).or_default() += 1;
            }
            let format = match (u.pass.is_empty(), hash_kind(&u.pass)) {
                (true, _) => "none",
                (_, Some(HashKind::WordPressBcrypt)) => "wordpress-bcrypt",
                (_, Some(HashKind::Phpass)) => "phpass",
                (_, Some(HashKind::Bcrypt)) => "bcrypt",
                (_, Some(HashKind::Md5)) => "md5",
                (_, None) => "other",
            };
            *s.hash_formats.entry(format.into()).or_default() += 1;
            s.without_email += u64::from(!u.email.contains('@'));
        }
        self.users = Some(s);
    }
}

fn source(wxr: &Wxr) -> Source {
    let c = &wxr.channel;
    Source {
        kind: "wxr".into(),
        title: c.title.clone(),
        site_url: c.base_site_url.clone(),
        wxr_version: c.wxr_version.clone(),
        wordpress_version: c
            .generator
            .split("?v=")
            .nth(1)
            .map(|v| v.trim().to_string()),
        language: c.language.clone(),
    }
}

fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let h = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    Some(h.split(':').next()?.to_ascii_lowercase()).filter(|h| !h.is_empty())
}

fn item_ref(item: &Item) -> ItemRef {
    ItemRef {
        wp_id: item.post_id,
        post_type: item.post_type.clone(),
        status: item.status.clone(),
    }
}

fn owner_of(table: &[(&str, &str)], key: &str, hit: impl Fn(&str, &str) -> bool) -> Option<String> {
    table
        .iter()
        .find(|(k, _)| hit(key, k))
        .map(|(_, o)| o.to_string())
}

fn shorten(value: &str) -> String {
    let v = value.trim();
    match v.char_indices().nth(SAMPLE_CHARS) {
        Some((i, _)) => format!("{}…", &v[..i]),
        None => v.to_string(),
    }
}

/// (is an object, description) when serialized meta can't be unserialized.
fn serialized_problem(value: &str) -> Option<(bool, String)> {
    if !php::is_serialized(value) {
        return None;
    }
    match php::unserialize(value.trim().as_bytes()) {
        Ok(_) => None,
        Err(UnserializeError::Object { kind, class, .. }) => {
            Some((true, format!("PHP object `{kind}:{class}`")))
        }
        Err(e) => Some((false, e.to_string())),
    }
}

/// Every kind this one value fits. A key's kind is the most specific one all
/// its values share.
fn kinds_of(value: &str) -> BTreeSet<FieldKind> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
    static DATETIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}(:\d{2})?").unwrap());
    static EMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").unwrap());
    static HTML: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[a-zA-Z][^>]*>").unwrap());
    let v = value.trim();
    let mut k = BTreeSet::from([FieldKind::Text]);
    if matches!(v, "0" | "1")
        || ["true", "false", "yes", "no", "on", "off"]
            .iter()
            .any(|b| v.eq_ignore_ascii_case(b))
    {
        k.insert(FieldKind::Bool);
    }
    if v.parse::<i64>().is_ok() {
        k.insert(FieldKind::Int);
        k.insert(FieldKind::IdRef);
    }
    if v.parse::<f64>().is_ok_and(f64::is_finite) {
        k.insert(FieldKind::Float);
    }
    if DATE.is_match(v) {
        k.insert(FieldKind::Date);
    }
    if DATETIME.is_match(v) {
        k.insert(FieldKind::Datetime);
    }
    if v.starts_with("http://") || v.starts_with("https://") {
        k.insert(FieldKind::Url);
    }
    if EMAIL.is_match(v) {
        k.insert(FieldKind::Email);
    }
    if php::is_serialized(v) && (v.starts_with("a:") || v.starts_with("O:")) {
        k.insert(FieldKind::Serialized);
    }
    if (v.starts_with('{') || v.starts_with('['))
        && serde_json::from_str::<serde_json::Value>(v).is_ok()
    {
        k.insert(FieldKind::Json);
    }
    if HTML.is_match(v) {
        k.insert(FieldKind::Html);
    }
    k
}

/// ACF stores a value under `name` and a pointer `field_…` under `_name`.
fn acf_keys(fields: &BTreeMap<String, BTreeMap<String, FieldAcc>>) -> HashSet<String> {
    let mut out = HashSet::new();
    for keys in fields.values() {
        for (key, acc) in keys {
            if let Some(name) = key.strip_prefix('_')
                && keys.contains_key(name)
                && acc
                    .sample
                    .as_deref()
                    .is_some_and(|s| s.starts_with("field_"))
            {
                out.insert(key.clone());
                out.insert(name.to_string());
            }
        }
    }
    out
}

fn finish_field(key: &str, acc: FieldAcc, ids: &HashSet<u64>, acf: &HashSet<String>) -> Field {
    // Most specific first.
    const ORDER: &[FieldKind] = &[
        FieldKind::Bool,
        FieldKind::IdRef,
        FieldKind::Int,
        FieldKind::Float,
        FieldKind::Datetime,
        FieldKind::Date,
        FieldKind::Email,
        FieldKind::Url,
        FieldKind::Serialized,
        FieldKind::Json,
        FieldKind::Html,
        FieldKind::Text,
    ];
    // Integers are id references only when every one is an item in the export
    // and the key's name says so: a rating of 5 can match an id by chance.
    let lower = key.to_ascii_lowercase();
    let id_name = lower.ends_with("id")
        || lower.ends_with("ids")
        || [
            "_id",
            "id_",
            "image",
            "thumbnail",
            "attachment",
            "photo",
            "logo",
            "parent",
        ]
        .iter()
        .any(|h| lower.contains(h));
    let refs = id_name && !acc.ints.is_empty() && acc.ints.iter().all(|i| ids.contains(i));
    let kind = match &acc.kinds {
        None => FieldKind::Empty,
        Some(k) => *ORDER
            .iter()
            .filter(|c| **c != FieldKind::IdRef || refs)
            .find(|c| k.contains(c))
            .unwrap_or(&FieldKind::Text),
    };
    let internal = WP_INTERNAL.contains(&key);
    let owner = if internal || WP_MAPPED.contains(&key) {
        Some("WordPress".to_string())
    } else if acf.contains(key) {
        Some("Advanced Custom Fields".to_string())
    } else {
        owner_of(META_OWNERS, key, |k, prefix| k.starts_with(prefix))
    };
    let pii = kind == FieldKind::Email
        || ["email", "phone", "address", "_ip"]
            .iter()
            .any(|p| key.to_ascii_lowercase().contains(p));
    let sample = match acc.sample {
        _ if internal || owner.as_deref() == Some("WordPress") => None,
        Some(_) if pii => Some("•••".to_string()),
        s => s,
    };
    Field {
        rows: acc.rows,
        items: acc.items,
        distinct: acc.distinct.len() as u64,
        distinct_capped: acc.capped,
        kind,
        multiple: acc.multiple,
        owner,
        internal,
        sample,
    }
}

fn plugins(inv: &Inventory) -> BTreeMap<String, Plugin> {
    let mut out: BTreeMap<String, Plugin> = BTreeMap::new();
    let mut add = |name: &str, evidence: String| {
        let p = out.entry(name.to_string()).or_default();
        p.evidence.insert(evidence);
        p.handling = if IMPORTED_PLUGINS.contains(&name) {
            "imported"
        } else {
            "reported"
        }
        .into();
    };
    for keys in inv.fields.values() {
        for (key, f) in keys {
            if let Some(o) = f.owner.as_deref().filter(|o| *o != "WordPress") {
                add(o, format!("meta {key}"));
            }
        }
    }
    for (tag, s) in &inv.shortcodes {
        if let Some(o) = s.owner.as_deref().filter(|o| *o != "WordPress") {
            add(o, format!("shortcode [{tag}]"));
        }
    }
    for name in inv.blocks.keys() {
        if let Some((ns, _)) = name.split_once('/')
            && ns != "core"
            && ns != "core-embed"
        {
            add(&format!("Unknown plugin “{ns}”"), format!("block {name}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(values: &[&str]) -> FieldKind {
        let mut acc = FieldAcc::default();
        for v in values {
            let k = kinds_of(v);
            if let Ok(i) = v.parse::<u64>() {
                acc.ints.push(i);
            }
            acc.kinds = Some(match acc.kinds.take() {
                None => k,
                Some(prev) => prev.intersection(&k).copied().collect(),
            });
        }
        finish_field("k", acc, &HashSet::from([7, 9]), &HashSet::new()).kind
    }

    fn kind_of_key(key: &str, values: &[&str]) -> FieldKind {
        let mut acc = FieldAcc::default();
        for v in values {
            acc.ints.push(v.parse().unwrap());
            acc.kinds = Some(kinds_of(v));
        }
        finish_field(key, acc, &HashSet::from([7, 9]), &HashSet::new()).kind
    }

    #[test]
    fn infers_the_most_specific_shared_kind() {
        assert_eq!(kind(&["0", "1"]), FieldKind::Bool);
        assert_eq!(kind(&["5", "12"]), FieldKind::Int);
        assert_eq!(kind_of_key("hero_image", &["7"]), FieldKind::IdRef);
        assert_eq!(kind_of_key("_thumbnail_id", &["9"]), FieldKind::IdRef);
        // Ids by value but not by name: a coincidence.
        assert_eq!(kind_of_key("rating", &["7"]), FieldKind::Int);
        assert_eq!(kind(&["7", "1.5"]), FieldKind::Float);
        assert_eq!(kind(&["2024-01-31"]), FieldKind::Date);
        assert_eq!(kind(&["2024-01-31 10:00:00"]), FieldKind::Datetime);
        assert_eq!(
            kind(&["https://ex.test/", "https://ex.test/a"]),
            FieldKind::Url
        );
        assert_eq!(kind(&["a@b.test"]), FieldKind::Email);
        assert_eq!(kind(&["a:1:{i:0;i:1;}"]), FieldKind::Serialized);
        assert_eq!(kind(&["{\"a\":1}"]), FieldKind::Json);
        assert_eq!(kind(&["<p>hi</p>"]), FieldKind::Html);
        assert_eq!(kind(&["5", "five"]), FieldKind::Text);
        assert_eq!(kind(&[]), FieldKind::Empty);
    }

    #[test]
    fn mojibake_pattern() {
        assert!(MOJIBAKE.is_match("CafÃ©"));
        assert!(MOJIBAKE.is_match("â€œquotedâ€\u{9D}"));
        assert!(!MOJIBAKE.is_match("Café “quoted” 漢字 🦀"));
    }

    #[test]
    fn hosts() {
        assert_eq!(
            host("https://WWW.Ex.test:8080/a?b").as_deref(),
            Some("www.ex.test")
        );
        assert_eq!(host("/relative"), None);
    }
}
