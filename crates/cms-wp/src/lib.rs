//! Pure WordPress import logic for the content slice: no database, no network.
//!
//! - [`wxr`]: streaming WXR parser; [`wxr_write`]: writes one back out.
//! - [`blocks`]: `parse_blocks()` port.
//! - [`convert_content`]: post content (blocks or classic) → Tiptap JSON with warnings.
//! - [`wpautop`](wpautop::wpautop), [`shortcodes`]: classic-content helpers.
//! - [`uploads`]: upload-URL matching and URL rewriting (HTML and Tiptap).
//! - [`php`]: safe `unserialize()` subset.
//! - [`inventory`]: what a WordPress export contains, for the mapping plan.
//! - [`passwords`]: WordPress password-hash verification.
//!
//! Parts of this crate are ports of WordPress 7.1.3 code (`wpautop()`,
//! `WP_Block_Parser`, the shortcode regex, `wp_check_password()`), tested
//! against WordPress's own outputs (`fixtures/wp/wp-vectors.json`). So, unlike
//! the rest of the workspace, this crate is licensed GPL-2.0-or-later, the
//! same as WordPress (see `COPYING` and the repository's `NOTICE`).

pub mod attachments;
pub mod blocks;
mod convert;
pub mod dump;
mod html;
pub mod inventory;
pub mod passwords;
pub mod php;
pub mod shortcodes;
pub mod uploads;
pub mod warnings;
pub mod wpautop;
pub mod wxr;
pub mod wxr_write;

pub use attachments::{Attachment, AttachmentIndex};
pub use convert::{
    ConvertContext, Converted, DYNAMIC_NODE, Support, block_support, convert_content,
    oembed_provider, shortcode_support,
};
pub use passwords::verify_wp_password;
pub use uploads::{
    UploadPath, UrlKind, for_each_image_mut, parse_upload_url, rewrite_doc_urls, rewrite_html_urls,
};
pub use warnings::{Warning, WarningKind, Warnings};
pub use wxr::{Wxr, WxrError, WxrReader, parse as parse_wxr};
pub use wxr_write::write as write_wxr;
