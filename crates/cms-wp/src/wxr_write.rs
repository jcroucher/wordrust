//! Writes a [`Wxr`] back out as a WXR 1.2 file that [`crate::wxr::parse`]
//! reads to the same value (E14-15: a site read over the REST API becomes an
//! export the importer and the migration wizard take unchanged).
//!
//! Every term is written as `wp:term`; free text goes in CDATA sections (a
//! `]]>` inside is split across two), everything else is escaped.

use std::io::{self, Write};

use chrono::NaiveDateTime;

use crate::wxr::{Comment, Item, Term, Wxr};

/// `]]>` can't appear inside a CDATA section: end it and start another.
fn cdata(s: &str) -> String {
    format!("<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn date(d: Option<NaiveDateTime>) -> String {
    d.map_or_else(
        || "0000-00-00 00:00:00".to_string(),
        |d| d.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// Writes `wxr` as a WXR document.
pub fn write<W: Write>(wxr: &Wxr, out: W) -> io::Result<()> {
    let mut w = io::BufWriter::new(out);
    let c = &wxr.channel;
    writeln!(w, r#"<?xml version="1.0" encoding="UTF-8" ?>"#)?;
    writeln!(
        w,
        r#"<rss version="2.0" xmlns:excerpt="http://wordpress.org/export/1.2/excerpt/" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:wfw="http://wellformedweb.org/CommentAPI/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:wp="http://wordpress.org/export/1.2/">"#
    )?;
    writeln!(w, "<channel>")?;
    writeln!(w, "\t<title>{}</title>", esc(&c.title))?;
    writeln!(w, "\t<link>{}</link>", esc(&c.link))?;
    writeln!(w, "\t<description>{}</description>", esc(&c.description))?;
    writeln!(w, "\t<language>{}</language>", esc(&c.language))?;
    let version = if c.wxr_version.is_empty() {
        "1.2"
    } else {
        &c.wxr_version
    };
    writeln!(w, "\t<wp:wxr_version>{}</wp:wxr_version>", esc(version))?;
    writeln!(
        w,
        "\t<wp:base_site_url>{}</wp:base_site_url>",
        esc(&c.base_site_url)
    )?;
    writeln!(
        w,
        "\t<wp:base_blog_url>{}</wp:base_blog_url>",
        esc(&c.base_blog_url)
    )?;
    for a in &wxr.authors {
        writeln!(
            w,
            "\t<wp:author><wp:author_id>{}</wp:author_id><wp:author_login>{}</wp:author_login><wp:author_email>{}</wp:author_email><wp:author_display_name>{}</wp:author_display_name><wp:author_first_name>{}</wp:author_first_name><wp:author_last_name>{}</wp:author_last_name></wp:author>",
            a.id,
            cdata(&a.login),
            cdata(&a.email),
            cdata(&a.display_name),
            cdata(&a.first_name),
            cdata(&a.last_name),
        )?;
    }
    for t in &wxr.terms {
        term(&mut w, t)?;
    }
    if !c.generator.is_empty() {
        writeln!(w, "\t<generator>{}</generator>", esc(&c.generator))?;
    }
    for i in &wxr.items {
        item(&mut w, i)?;
    }
    writeln!(w, "</channel>")?;
    writeln!(w, "</rss>")?;
    w.flush()
}

fn term<W: Write>(w: &mut W, t: &Term) -> io::Result<()> {
    write!(
        w,
        "\t<wp:term><wp:term_id>{}</wp:term_id><wp:term_taxonomy>{}</wp:term_taxonomy><wp:term_slug>{}</wp:term_slug><wp:term_parent>{}</wp:term_parent><wp:term_name>{}</wp:term_name><wp:term_description>{}</wp:term_description>",
        t.id,
        cdata(&t.taxonomy),
        cdata(&t.slug),
        cdata(&t.parent),
        cdata(&t.name),
        cdata(&t.description),
    )?;
    for (k, v) in &t.meta {
        write!(
            w,
            "<wp:termmeta><wp:meta_key>{}</wp:meta_key><wp:meta_value>{}</wp:meta_value></wp:termmeta>",
            cdata(k),
            cdata(v)
        )?;
    }
    writeln!(w, "</wp:term>")
}

fn item<W: Write>(w: &mut W, i: &Item) -> io::Result<()> {
    writeln!(w, "\t<item>")?;
    writeln!(w, "\t\t<title>{}</title>", cdata(&i.title))?;
    writeln!(w, "\t\t<link>{}</link>", esc(&i.link))?;
    writeln!(w, "\t\t<guid isPermaLink=\"false\">{}</guid>", esc(&i.guid))?;
    writeln!(w, "\t\t<dc:creator>{}</dc:creator>", cdata(&i.creator))?;
    writeln!(
        w,
        "\t\t<content:encoded>{}</content:encoded>",
        cdata(&i.content)
    )?;
    writeln!(
        w,
        "\t\t<excerpt:encoded>{}</excerpt:encoded>",
        cdata(&i.excerpt)
    )?;
    writeln!(w, "\t\t<wp:post_id>{}</wp:post_id>", i.post_id)?;
    writeln!(
        w,
        "\t\t<wp:post_date>{}</wp:post_date>",
        cdata(&date(i.post_date))
    )?;
    writeln!(
        w,
        "\t\t<wp:post_date_gmt>{}</wp:post_date_gmt>",
        cdata(&date(i.post_date_gmt))
    )?;
    writeln!(
        w,
        "\t\t<wp:post_modified_gmt>{}</wp:post_modified_gmt>",
        cdata(&date(i.post_modified_gmt))
    )?;
    writeln!(
        w,
        "\t\t<wp:comment_status>{}</wp:comment_status>",
        cdata(&i.comment_status)
    )?;
    writeln!(
        w,
        "\t\t<wp:ping_status>{}</wp:ping_status>",
        cdata(&i.ping_status)
    )?;
    writeln!(
        w,
        "\t\t<wp:post_name>{}</wp:post_name>",
        cdata(&i.post_name)
    )?;
    writeln!(w, "\t\t<wp:status>{}</wp:status>", cdata(&i.status))?;
    writeln!(w, "\t\t<wp:post_parent>{}</wp:post_parent>", i.post_parent)?;
    writeln!(w, "\t\t<wp:menu_order>{}</wp:menu_order>", i.menu_order)?;
    writeln!(
        w,
        "\t\t<wp:post_type>{}</wp:post_type>",
        cdata(&i.post_type)
    )?;
    writeln!(
        w,
        "\t\t<wp:post_password>{}</wp:post_password>",
        cdata(&i.post_password)
    )?;
    writeln!(
        w,
        "\t\t<wp:is_sticky>{}</wp:is_sticky>",
        u8::from(i.is_sticky)
    )?;
    if let Some(url) = &i.attachment_url {
        writeln!(
            w,
            "\t\t<wp:attachment_url>{}</wp:attachment_url>",
            cdata(url)
        )?;
    }
    for t in &i.terms {
        writeln!(
            w,
            "\t\t<category domain=\"{}\" nicename=\"{}\">{}</category>",
            esc(&t.domain),
            esc(&t.slug),
            cdata(&t.name)
        )?;
    }
    for (k, v) in &i.postmeta {
        writeln!(
            w,
            "\t\t<wp:postmeta><wp:meta_key>{}</wp:meta_key><wp:meta_value>{}</wp:meta_value></wp:postmeta>",
            cdata(k),
            cdata(v)
        )?;
    }
    for c in &i.comments {
        comment(w, c)?;
    }
    writeln!(w, "\t</item>")
}

fn comment<W: Write>(w: &mut W, c: &Comment) -> io::Result<()> {
    write!(
        w,
        "\t\t<wp:comment><wp:comment_id>{}</wp:comment_id><wp:comment_author>{}</wp:comment_author><wp:comment_author_email>{}</wp:comment_author_email><wp:comment_author_url>{}</wp:comment_author_url><wp:comment_date_gmt>{}</wp:comment_date_gmt><wp:comment_content>{}</wp:comment_content><wp:comment_approved>{}</wp:comment_approved><wp:comment_type>{}</wp:comment_type><wp:comment_parent>{}</wp:comment_parent><wp:comment_user_id>{}</wp:comment_user_id>",
        c.id,
        cdata(&c.author),
        cdata(&c.author_email),
        cdata(&c.author_url),
        cdata(&date(c.date_gmt)),
        cdata(&c.content),
        cdata(&c.approved),
        cdata(&c.comment_type),
        c.parent,
        c.user_id,
    )?;
    for (k, v) in &c.meta {
        write!(
            w,
            "<wp:commentmeta><wp:meta_key>{}</wp:meta_key><wp:meta_value>{}</wp:meta_value></wp:commentmeta>",
            cdata(k),
            cdata(v)
        )?;
    }
    writeln!(w, "</wp:comment>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wxr::{Author, Channel, TermRef, parse};

    #[test]
    fn awkward_text_round_trips() {
        let wxr = Wxr {
            channel: Channel {
                title: "A & <B>".into(),
                base_site_url: "https://ex.test".into(),
                wxr_version: "1.2".into(),
                ..Default::default()
            },
            authors: vec![Author {
                id: 1,
                login: "ada".into(),
                display_name: "Ada \"L\"".into(),
                ..Default::default()
            }],
            terms: vec![Term {
                id: 3,
                taxonomy: "category".into(),
                slug: "news".into(),
                name: "News & Views".into(),
                meta: vec![("colour".into(), "red".into())],
                ..Default::default()
            }],
            items: vec![Item {
                title: "Code ]]> here".into(),
                content: "<p>a]]>b</p><![CDATA[x]]>".into(),
                post_id: 9,
                post_type: "post".into(),
                status: "publish".into(),
                post_date: NaiveDateTime::parse_from_str(
                    "2024-01-02 03:04:05",
                    "%Y-%m-%d %H:%M:%S",
                )
                .ok(),
                terms: vec![TermRef {
                    domain: "category".into(),
                    slug: "news".into(),
                    name: "News & Views".into(),
                }],
                postmeta: vec![("k".into(), "a:1:{i:0;s:3:\"]]>\";}".into())],
                ..Default::default()
            }],
        };
        let mut out = Vec::new();
        write(&wxr, &mut out).unwrap();
        let back = parse(std::io::BufReader::new(out.as_slice())).unwrap();
        assert_eq!(back, wxr);
    }
}
