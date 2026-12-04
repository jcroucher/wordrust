//! Filters that misbehave on purpose, keyed by words in the titles they see,
//! so the host's filter rules can be tested:
//!
//! - navigation: append an `Events` link to `/events` (once).
//! - SEO: append ` | Shaped` to the title.
//! - `TRAP` in a link or page title: panic (a trap).
//! - `SPIN`: never return (the 10 ms deadline must stop it).
//! - `ERR`: return an error.
//! - `BAD`: return a `javascript:` link, or an SEO `type` of `video`.
//! - `WRITE`: try to create an event (the snapshot is read-only).

use cms_sdk::prelude::*;
use site_types::events::Event;

fn misbehave(ctx: &Ctx, title: &str) -> Result<()> {
    if title.contains("TRAP") {
        panic!("shaper was asked to trap");
    }
    if title.contains("SPIN") {
        #[allow(clippy::empty_loop)]
        loop {}
    }
    if title.contains("ERR") {
        return Err(err!("shaper_failed", "shaper was asked to fail"));
    }
    if title.contains("WRITE") {
        ctx.tx(|tx| {
            tx.create(&Event {
                title: "Written by a filter".into(),
                starts_at: 1_800_000_000_000,
                ..Default::default()
            })?;
            Ok(())
        })?;
    }
    Ok(())
}

fn titles(items: &[NavItem], out: &mut Vec<String>) {
    for item in items {
        out.push(item.title.clone());
        titles(&item.children, out);
    }
}

#[cms::filter("navigation.items.transform@1")]
pub fn nav(mut items: Vec<NavItem>, ctx: &Ctx) -> Result<Vec<NavItem>> {
    let mut all = Vec::new();
    titles(&items, &mut all);
    for title in &all {
        misbehave(ctx, title)?;
        if title.contains("BAD") {
            items.push(NavItem::link("Click me", "javascript:alert(1)"));
            return Ok(items);
        }
    }
    if !items.iter().any(|i| i.path == "/events") {
        items.push(NavItem::link("Events", "/events"));
    }
    Ok(items)
}

#[cms::filter("seo.meta.transform@1")]
pub fn seo(mut meta: SeoMeta, ctx: &Ctx) -> Result<SeoMeta> {
    misbehave(ctx, &meta.title)?;
    if meta.title.contains("BAD") {
        meta.kind = "video".into();
        return Ok(meta);
    }
    meta.title.push_str(" | Shaped");
    Ok(meta)
}

cms::export! { filters: [nav, seo] }
