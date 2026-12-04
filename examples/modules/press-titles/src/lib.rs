//! Press Titles, converted: WordPress's `document_title_parts` filter added
//! " (Press)" to every title but the front page's; here that's the page
//! title before the site name, in `seo.meta.transform@1`.

use cms_sdk::prelude::*;

/// Between a page's title and the site's name, as the theme writes it.
const SEPARATOR: &str = " – ";

#[cms::filter("seo.meta.transform@1")]
pub fn seo(mut meta: SeoMeta, _ctx: &Ctx) -> Result<SeoMeta> {
    let canonical_path = meta
        .canonical
        .as_deref()
        .and_then(|c| c.split_once("://").map(|(_, rest)| rest))
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or("/");
    if canonical_path == "/" {
        return Ok(meta);
    }
    meta.title = match meta.title.rsplit_once(SEPARATOR) {
        Some((page, site)) => format!("{page} (Press){SEPARATOR}{site}"),
        None => format!("{} (Press)", meta.title),
    };
    Ok(meta)
}

cms::export! { filters: [seo] }
