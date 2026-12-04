//! Static accessibility checks on a rendered page (E11-11): a subset of the
//! WCAG 2.2 A/AA rules axe-core checks that need no browser, run on the HTML
//! the perf run renders. The checks gate compares counts per rule with
//! `main`'s, so only what a change request adds fails it.
//!
//! | rule | WCAG |
//! |---|---|
//! | `html-has-lang` | 3.1.1 |
//! | `document-title` | 2.4.2 |
//! | `image-alt` | 1.1.1 |
//! | `link-name` | 2.4.4, 4.1.2 |
//! | `label` (form controls) | 1.3.1, 4.1.2 |
//! | `duplicate-id` | 4.1.1 (best practice since 2.2) |
//! | `heading-order` | 1.3.1 (best practice) |

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use lol_html::{RewriteStrSettings, element, rewrite_str, text};
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub count: usize,
    /// The first offending element, abbreviated.
    pub example: String,
}

#[derive(Default)]
struct State {
    findings: BTreeMap<&'static str, Finding>,
    lang: Option<String>,
    title: String,
    /// Per link: whether it has an accessible name, and how it looked.
    links: Vec<(bool, String)>,
    ids: BTreeSet<String>,
    label_for: BTreeSet<String>,
    /// Controls named only by an id a `<label for>` must match.
    unlabelled: Vec<(String, String)>,
    wrapped: bool,
    last_heading: u8,
}

impl State {
    fn find(&mut self, rule: &'static str, example: impl Into<String>) {
        let f = self.findings.entry(rule).or_default();
        if f.count == 0 {
            f.example = example.into();
        }
        f.count += 1;
    }
}

fn attr_set(el: &lol_html::html_content::Element, name: &str) -> bool {
    el.get_attribute(name).is_some_and(|v| !v.trim().is_empty())
}

/// The findings for one page, by rule.
pub fn check(html: &str) -> BTreeMap<&'static str, Finding> {
    let state = RefCell::new(State::default());
    let tag = |el: &lol_html::html_content::Element| {
        let mut s = format!("<{}", el.tag_name());
        for a in ["id", "class", "name", "type", "href", "src"] {
            if let Some(v) = el.get_attribute(a) {
                let v: String = v.chars().take(40).collect();
                s.push_str(&format!(" {a}=\"{v}\""));
            }
        }
        s.push('>');
        s
    };
    let result = rewrite_str(
        html,
        RewriteStrSettings::new()
            .append_element_content_handler(element!("html", |el| {
                state.borrow_mut().lang = el.get_attribute("lang");
                Ok(())
            }))
            .append_element_content_handler(text!("title", |t| {
                state.borrow_mut().title.push_str(t.as_str());
                Ok(())
            }))
            .append_element_content_handler(element!("img", |el| {
                if el.get_attribute("alt").is_none()
                    && el.get_attribute("role").as_deref() != Some("presentation")
                {
                    state.borrow_mut().find("image-alt", tag(el));
                }
                Ok(())
            }))
            .append_element_content_handler(element!("a[href]", |el| {
                let named = attr_set(el, "aria-label")
                    || attr_set(el, "aria-labelledby")
                    || attr_set(el, "title");
                state.borrow_mut().links.push((named, tag(el)));
                Ok(())
            }))
            .append_element_content_handler(text!("a[href]", |t| {
                if !t.as_str().trim().is_empty()
                    && let Some(last) = state.borrow_mut().links.last_mut()
                {
                    last.0 = true;
                }
                Ok(())
            }))
            .append_element_content_handler(element!("a[href] img[alt]", |el| {
                if attr_set(el, "alt")
                    && let Some(last) = state.borrow_mut().links.last_mut()
                {
                    last.0 = true;
                }
                Ok(())
            }))
            .append_element_content_handler(element!("[id]", |el| {
                let id = el.get_attribute("id").unwrap_or_default();
                let fresh = state.borrow_mut().ids.insert(id.clone());
                if !fresh {
                    state
                        .borrow_mut()
                        .find("duplicate-id", format!("id=\"{id}\""));
                }
                Ok(())
            }))
            .append_element_content_handler(element!("label[for]", |el| {
                if let Some(f) = el.get_attribute("for") {
                    state.borrow_mut().label_for.insert(f);
                }
                Ok(())
            }))
            // Registered before the plain control handler, so it runs first
            // for a control inside a label.
            .append_element_content_handler(element!(
                "label input, label select, label textarea",
                |_el| {
                    state.borrow_mut().wrapped = true;
                    Ok(())
                }
            ))
            .append_element_content_handler(element!("input, select, textarea", |el| {
                let mut s = state.borrow_mut();
                let wrapped = std::mem::take(&mut s.wrapped);
                let kind = el
                    .get_attribute("type")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(
                    kind.as_str(),
                    "hidden" | "submit" | "button" | "reset" | "image"
                ) {
                    return Ok(());
                }
                if wrapped
                    || attr_set(el, "aria-label")
                    || attr_set(el, "aria-labelledby")
                    || attr_set(el, "title")
                {
                    return Ok(());
                }
                let id = el.get_attribute("id").unwrap_or_default();
                let example = tag(el);
                s.unlabelled.push((id, example));
                Ok(())
            }))
            .append_element_content_handler(element!("h1, h2, h3, h4, h5, h6", |el| {
                let level = el.tag_name().as_bytes()[1] - b'0';
                let mut s = state.borrow_mut();
                if s.last_heading > 0 && level > s.last_heading + 1 {
                    let example = format!("<h{}> after <h{}>", level, s.last_heading);
                    s.find("heading-order", example);
                }
                s.last_heading = level;
                Ok(())
            })),
    );
    let mut s = state.into_inner();
    if result.is_err() {
        s.find("parse", "the page isn't valid enough HTML to check");
        return s.findings;
    }
    if s.lang.as_deref().is_none_or(|l| l.trim().is_empty()) {
        s.find("html-has-lang", "<html>");
    }
    if s.title.trim().is_empty() {
        s.find("document-title", "<title>");
    }
    for (named, example) in std::mem::take(&mut s.links) {
        if !named {
            s.find("link-name", example);
        }
    }
    for (id, example) in std::mem::take(&mut s.unlabelled) {
        if id.is_empty() || !s.label_for.contains(&id) {
            s.find("label", example);
        }
    }
    s.findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_page_has_no_findings() {
        let html = r#"<!doctype html><html lang="en"><head><title>Home</title></head><body>
            <h1>Hi</h1><h2>Sub</h2><a href="/x">Read</a><a href="/y"><img src="a.png" alt="Logo"></a>
            <label for="q">Search</label><input id="q" name="q"><label>Name <input name="n"></label>
            <input type="hidden" name="t"><img src="d.png" alt=""></body></html>"#;
        assert_eq!(check(html), BTreeMap::new());
    }

    #[test]
    fn each_rule_fires() {
        let html = r#"<html><head></head><body><h1>A</h1><h3>C</h3>
            <a href="/x"></a><a href="/y"><img src="i.png"></a><input name="e" id="e">
            <p id="d"></p><p id="d"></p></body></html>"#;
        let f = check(html);
        let rules: Vec<&str> = f.keys().copied().collect();
        assert_eq!(
            rules,
            [
                "document-title",
                "duplicate-id",
                "heading-order",
                "html-has-lang",
                "image-alt",
                "label",
                "link-name"
            ]
        );
        assert_eq!(f["link-name"].count, 2);
    }
}
