//! Attachments from a WXR file, indexed by WordPress id and by upload path.

use crate::php::{PhpValue, maybe_unserialize};
use crate::uploads::{canonical_upload_path, parse_upload_url};
use crate::wxr::Item;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Attachment {
    pub id: u64,
    pub parent: u64,
    pub menu_order: i64,
    pub title: String,
    /// Caption (`post_excerpt`).
    pub caption: String,
    /// Description (`post_content`).
    pub description: String,
    pub alt: String,
    /// The URL WordPress serves as "full" size (`-scaled` for big images).
    pub url: String,
    /// `_wp_attached_file`, relative to uploads (e.g. `2024/03/harbour-scaled.jpg`).
    pub file: Option<String>,
    /// The pre-scaling original (`original_image` in the metadata), relative to uploads.
    pub original_file: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Generated size variants, relative to uploads.
    pub sizes: Vec<String>,
}

impl Attachment {
    /// Candidate files to import, best first: the pre-scaling original, then
    /// the attached file. Relative to `wp-content/uploads/`.
    pub fn source_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(o) = &self.original_file {
            out.push(o.clone());
        }
        if let Some(f) = &self.file
            && !out.contains(f)
        {
            out.push(f.clone());
        }
        if out.is_empty()
            && let Some(p) = parse_upload_url(&self.url)
        {
            out.push(p.relative);
        }
        out
    }

    pub fn from_item(item: &Item) -> Attachment {
        let file = item.meta("_wp_attached_file").map(str::to_string);
        let meta = item.meta("_wp_attachment_metadata").map(maybe_unserialize);
        let dir = file
            .as_deref()
            .and_then(|f| f.rsplit_once('/').map(|(d, _)| format!("{d}/")))
            .unwrap_or_default();
        let dim = |k: &str| {
            meta.as_ref()
                .and_then(|m| m.get(k))
                .and_then(PhpValue::as_i64)
                .and_then(|v| u32::try_from(v).ok())
        };
        let original_file = meta
            .as_ref()
            .and_then(|m| m.get("original_image"))
            .and_then(PhpValue::as_str)
            .map(|o| format!("{dir}{o}"));
        let sizes = match meta.as_ref().and_then(|m| m.get("sizes")) {
            Some(PhpValue::Array(sizes)) => sizes
                .iter()
                .filter_map(|(_, s)| s.get("file").and_then(PhpValue::as_str))
                .map(|f| format!("{dir}{f}"))
                .collect(),
            _ => Vec::new(),
        };
        Attachment {
            id: item.post_id,
            parent: item.post_parent,
            menu_order: item.menu_order,
            title: item.title.clone(),
            caption: item.excerpt.clone(),
            description: item.content.clone(),
            alt: item
                .meta("_wp_attachment_image_alt")
                .unwrap_or("")
                .to_string(),
            url: item
                .attachment_url
                .clone()
                .unwrap_or_else(|| item.guid.clone()),
            file,
            original_file,
            width: dim("width"),
            height: dim("height"),
            sizes,
        }
    }
}

/// All attachments of an export, looked up by id, by parent or by any URL of
/// any of their sizes.
#[derive(Debug, Clone, Default)]
pub struct AttachmentIndex {
    by_id: BTreeMap<u64, Attachment>,
    by_path: HashMap<String, u64>,
}

impl AttachmentIndex {
    pub fn from_items<'a>(items: impl IntoIterator<Item = &'a Item>) -> Self {
        let mut idx = AttachmentIndex::default();
        for item in items.into_iter().filter(|i| i.post_type == "attachment") {
            idx.insert(Attachment::from_item(item));
        }
        idx
    }

    pub fn insert(&mut self, a: Attachment) {
        let mut keys: Vec<String> = Vec::new();
        for f in a
            .file
            .iter()
            .chain(a.original_file.iter())
            .chain(a.sizes.iter())
        {
            keys.extend(canonical_upload_path(f));
        }
        keys.extend(parse_upload_url(&a.url).map(|p| p.canonical));
        for k in keys {
            self.by_path.entry(k).or_insert(a.id);
        }
        self.by_id.insert(a.id, a);
    }

    pub fn get(&self, id: u64) -> Option<&Attachment> {
        self.by_id.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Attachment> {
        self.by_id.values()
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Attachments whose parent is `post_id`, by menu order then id (the
    /// `[gallery]` default order).
    pub fn children_of(&self, post_id: u64) -> Vec<&Attachment> {
        let mut v: Vec<_> = self
            .by_id
            .values()
            .filter(|a| a.parent == post_id)
            .collect();
        v.sort_by_key(|a| (a.menu_order, a.id));
        v
    }

    /// The attachment any uploads URL (any size variant) belongs to.
    pub fn find_by_url(&self, url: &str) -> Option<&Attachment> {
        let p = parse_upload_url(url)?;
        self.by_path
            .get(&p.canonical)
            .and_then(|id| self.by_id.get(id))
    }
}
