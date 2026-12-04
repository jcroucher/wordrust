//! SVG sanitiser (E05-06): an allow-list rebuild, not a block-list filter.
//!
//! The file is parsed as XML and written out again with only:
//! - allow-listed SVG elements (drawing, text, gradients, filters, `<style>`).
//!   `<a>` is unwrapped (its children stay). Anything else, including `script`,
//!   `foreignObject`, the animation elements (`animate`, `set`, …), `feImage`
//!   and foreign namespaces, is dropped with everything inside it;
//! - allow-listed attributes. Event handlers (`on*`) are never on the list.
//!   `href`/`xlink:href` must point inside the document (`#id`), except that
//!   `<image>` may embed a raster `data:` URI. Values that mention `javascript:`,
//!   `vbscript:` or `data:`, or reference anything outside the file with
//!   `url(…)`, are dropped;
//! - CSS (`<style>`, `style=""`) only when it has no `@import`, no external
//!   `url(…)`, no `image-set(…)`/`src(…)`, no escapes, and none of the old
//!   script hooks (`expression`, `behavior`, `-moz-binding`). A `<style>` keeps
//!   only its text: any element inside it (another `<style>` included) is
//!   dropped with its contents, and the whole text is checked as one sheet.
//!
//! DOCTYPEs, processing instructions (`<?xml-stylesheet …?>`) and comments are
//! dropped. Custom entities are refused, so entity expansion attacks can't work.
//! What comes out is served with a `sandbox` CSP and `nosniff` as well.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

/// Largest SVG we accept.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_DEPTH: usize = 256;
const MAX_ELEMENTS: usize = 200_000;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// Kept, with their allowed attributes.
const ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "symbol",
    "use",
    "title",
    "desc",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "textPath",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "pattern",
    "marker",
    "filter",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "image",
    "style",
    "switch",
    "view",
];

/// Dropped, but their children are kept.
const UNWRAP: &[&str] = &["a"];

const ATTRIBUTES: &[&str] = &[
    // core
    "id",
    "class",
    "style",
    "lang",
    "xml:lang",
    "xml:space",
    "role",
    "aria-label",
    "aria-hidden",
    "aria-labelledby",
    "aria-describedby",
    "focusable",
    "version",
    "xmlns",
    "xmlns:xlink",
    "href",
    "xlink:href",
    "media",
    "type",
    "systemLanguage",
    // geometry
    "viewBox",
    "preserveAspectRatio",
    "width",
    "height",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "d",
    "points",
    "pathLength",
    "transform",
    // paint
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "display",
    "visibility",
    "overflow",
    "clip-path",
    "clip-rule",
    "clipPathUnits",
    "mask",
    "maskUnits",
    "maskContentUnits",
    "filter",
    "filterUnits",
    "primitiveUnits",
    "vector-effect",
    "paint-order",
    "mix-blend-mode",
    "isolation",
    "shape-rendering",
    "text-rendering",
    "image-rendering",
    "color-interpolation",
    "color-interpolation-filters",
    // gradients, patterns, markers
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "offset",
    "stop-color",
    "stop-opacity",
    "fx",
    "fy",
    "fr",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "refX",
    "refY",
    "orient",
    "marker-start",
    "marker-mid",
    "marker-end",
    // text
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "font-variant",
    "font-stretch",
    "text-anchor",
    "dominant-baseline",
    "alignment-baseline",
    "baseline-shift",
    "letter-spacing",
    "word-spacing",
    "text-decoration",
    "writing-mode",
    "dx",
    "dy",
    "rotate",
    "lengthAdjust",
    "textLength",
    "startOffset",
    "method",
    "spacing",
    "side",
    // filters
    "in",
    "in2",
    "result",
    "mode",
    "values",
    "tableValues",
    "slope",
    "intercept",
    "amplitude",
    "exponent",
    "k1",
    "k2",
    "k3",
    "k4",
    "operator",
    "radius",
    "stdDeviation",
    "edgeMode",
    "kernelMatrix",
    "order",
    "divisor",
    "bias",
    "targetX",
    "targetY",
    "kernelUnitLength",
    "preserveAlpha",
    "surfaceScale",
    "diffuseConstant",
    "specularConstant",
    "specularExponent",
    "lighting-color",
    "flood-color",
    "flood-opacity",
    "azimuth",
    "elevation",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "limitingConeAngle",
    "z",
    "scale",
    "xChannelSelector",
    "yChannelSelector",
    "baseFrequency",
    "numOctaves",
    "seed",
    "stitchTiles",
];

/// Raster types `<image>` may embed as a `data:` URI.
const DATA_IMAGES: [&str; 4] = [
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/gif;base64,",
    "data:image/webp;base64,",
];

pub struct Clean {
    pub bytes: Vec<u8>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Whether `data` looks like an SVG document (an XML file whose first element is
/// `<svg`). Only a hint for routing: [`sanitize`] decides.
pub fn looks_like_svg(data: &[u8]) -> bool {
    let head = &data[..data.len().min(4096)];
    let Ok(text) =
        std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()]))
    else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !text.starts_with('<') {
        return false;
    }
    text.contains("<svg")
}

/// Rebuilds `data` from allow-listed parts. Errors are user-facing messages.
pub fn sanitize(data: &[u8]) -> Result<Clean, String> {
    if data.len() > MAX_BYTES {
        return Err(format!(
            "SVG files can be at most {} MB.",
            MAX_BYTES / 1024 / 1024
        ));
    }
    let text = std::str::from_utf8(data).map_err(|_| "The SVG must be UTF-8 text.".to_string())?;
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut b = Builder::default();
    let bad = |e: quick_xml::Error| format!("The SVG isn't well-formed XML: {e}");
    loop {
        let event = reader.read_event().map_err(bad)?;
        if b.root_done {
            if matches!(event, Event::Eof) {
                break;
            }
            continue;
        }
        match event {
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::DocType(_) => {}
            Event::Start(_) if b.skip > 0 => b.skip += 1,
            Event::Empty(_) if b.skip > 0 => {}
            Event::End(_) if b.skip > 0 => b.skip -= 1,
            Event::Start(e) => b.open(&e, false)?,
            Event::Empty(e) => b.open(&e, true)?,
            Event::End(_) => b.close()?,
            _ if b.skip > 0 || b.open.is_empty() => {}
            Event::Text(t) => b.text(&t.xml10_content()),
            Event::CData(t) => b.text(&t.into_inner()),
            Event::GeneralRef(r) => {
                let resolved = if r.is_char_ref() {
                    r.resolve_char_ref().ok().flatten().map(String::from)
                } else {
                    quick_xml::escape::resolve_predefined_entity(&r.into_inner())
                        .map(str::to_string)
                };
                let Some(s) = resolved else {
                    return Err("The SVG uses custom XML entities, which aren't allowed.".into());
                };
                b.text(&s);
            }
        }
    }
    if !b.root_done {
        return Err("This file isn't a complete SVG image.".into());
    }
    Ok(Clean {
        bytes: b.out.into_bytes(),
        width: b.width,
        height: b.height,
    })
}

#[derive(Default)]
struct Builder {
    out: String,
    /// One entry per open element: its name and whether it was written.
    open: Vec<(String, bool)>,
    /// Depth inside a dropped subtree (0 = not dropping).
    skip: usize,
    /// The text of an open `<style>`, checked as a whole when it closes.
    style: Option<String>,
    seen_root: bool,
    root_done: bool,
    elements: usize,
    width: Option<u32>,
    height: Option<u32>,
}

impl Builder {
    fn open(&mut self, e: &BytesStart<'_>, empty: bool) -> Result<(), String> {
        self.elements += 1;
        if self.elements > MAX_ELEMENTS || self.open.len() >= MAX_DEPTH {
            return Err("The SVG is too complex.".into());
        }
        // A `<style>` holds text only. Any element inside one (a nested
        // `<style>` above all) is dropped with everything in it, so all text in
        // the stylesheet stays in the one buffer that `css_is_safe` checks.
        if self.style.is_some() {
            if !empty {
                self.skip = 1;
            }
            return Ok(());
        }
        let name = e.name().as_ref().to_string();
        if !self.seen_root {
            if name != "svg" {
                return Err("This file isn't an SVG image.".into());
            }
            self.seen_root = true;
        }
        if ELEMENTS.contains(&name.as_str()) {
            let attrs = clean_attributes(e, &name)?;
            let root = self.open.is_empty();
            if root {
                self.size_from(&attrs);
            }
            write_start(&mut self.out, &name, &attrs, root, empty);
            if empty {
                self.root_done |= root;
            } else {
                if name == "style" {
                    self.style = Some(String::new());
                }
                self.open.push((name, true));
            }
        } else if UNWRAP.contains(&name.as_str()) {
            if !empty {
                self.open.push((name, false));
            }
        } else if !empty {
            self.skip = 1;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<(), String> {
        let (name, written) = self
            .open
            .pop()
            .ok_or_else(|| "The SVG isn't well-formed XML.".to_string())?;
        if written {
            if name == "style"
                && let Some(css) = self.style.take()
                && css_is_safe(&css)
            {
                self.out.push_str(&escape_text(&css));
            }
            self.out.push_str("</");
            self.out.push_str(&name);
            self.out.push('>');
        }
        self.root_done |= self.open.is_empty();
        Ok(())
    }

    fn text(&mut self, s: &str) {
        push_text(&mut self.out, &mut self.style, s);
    }

    /// Intrinsic size from the root's `width`/`height`, else its `viewBox`.
    fn size_from(&mut self, attrs: &[(String, String)]) {
        let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        self.width = get("width").and_then(px);
        self.height = get("height").and_then(px);
        if let Some(vb) = get("viewBox") {
            let n: Vec<f64> = vb
                .split([' ', ','])
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse().ok())
                .collect();
            if n.len() == 4 {
                self.width = self.width.or_else(|| to_px(n[2]));
                self.height = self.height.or_else(|| to_px(n[3]));
            }
        }
    }
}

fn push_text(out: &mut String, style: &mut Option<String>, s: &str) {
    match style {
        Some(css) => css.push_str(s),
        None => out.push_str(&escape_text(s)),
    }
}

fn clean_attributes(e: &BytesStart<'_>, element: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|e| format!("The SVG has a malformed attribute: {e}"))?;
        let key = attr.key.as_ref().to_string();
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
            .map_err(|_| "The SVG uses custom XML entities, which aren't allowed.".to_string())?
            .into_owned();
        if let Some(v) = allowed_attribute(element, &key, &value) {
            out.push((key, v));
        }
    }
    Ok(out)
}

/// The value to keep for `key`, or `None` to drop the attribute.
fn allowed_attribute(element: &str, key: &str, value: &str) -> Option<String> {
    if !ATTRIBUTES.contains(&key) || key.to_ascii_lowercase().starts_with("on") {
        return None;
    }
    let squashed = squash(value);
    match key {
        "xmlns" => return (value == SVG_NS).then(|| value.to_string()),
        "xmlns:xlink" => return (value == XLINK_NS).then(|| value.to_string()),
        "href" | "xlink:href" => {
            let v = value.trim();
            if v.starts_with('#') && !v.contains(['(', ':']) {
                return Some(v.to_string());
            }
            if element == "image" {
                let lower = squashed.clone();
                if DATA_IMAGES.iter().any(|p| lower.starts_with(p))
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=:;,-".contains(&b))
                {
                    return Some(v.to_string());
                }
            }
            return None;
        }
        "style" => return css_is_safe(value).then(|| value.to_string()),
        _ => {}
    }
    if ["javascript:", "vbscript:", "data:"]
        .iter()
        .any(|p| squashed.contains(p))
    {
        return None;
    }
    if squashed.contains("url(") && !urls_are_local(&squashed) {
        return None;
    }
    if LOADERS.iter().any(|l| squashed.contains(l)) {
        return None;
    }
    Some(value.to_string())
}

/// Lower-cased with whitespace and control characters removed, so
/// `java\tscript:` and `URL ( x )` are caught.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .flat_map(char::to_lowercase)
        .collect()
}

/// CSS functions that load a resource from a plain string, without `url(`.
const LOADERS: [&str; 2] = ["image-set(", "src("];

/// Every `url(` in `squashed` points at a fragment (`url(#id)`).
fn urls_are_local(squashed: &str) -> bool {
    squashed.match_indices("url(").all(|(i, _)| {
        let rest = squashed[i + 4..].trim_start_matches(['\'', '"']);
        rest.starts_with('#')
    })
}

/// Whether a stylesheet or `style` attribute is free of external loads and
/// script hooks. Escapes are refused outright: they could spell any of these.
fn css_is_safe(css: &str) -> bool {
    let mut s = squash(css);
    // Comments could split a keyword (`@im/**/port`).
    while let Some(start) = s.find("/*") {
        match s[start + 2..].find("*/") {
            Some(end) => s.replace_range(start..start + 2 + end + 2, ""),
            None => s.truncate(start),
        }
    }
    if s.contains('\\') || s.contains('<') {
        return false;
    }
    let banned = [
        "@import",
        "expression(",
        "javascript:",
        "vbscript:",
        "behavior",
        "-moz-binding",
        "data:",
        "@font-face",
    ];
    !banned.iter().chain(&LOADERS).any(|b| s.contains(b)) && urls_are_local(&s)
}

fn write_start(out: &mut String, name: &str, attrs: &[(String, String)], root: bool, empty: bool) {
    out.push('<');
    out.push_str(name);
    if root && !attrs.iter().any(|(k, _)| k == "xmlns") {
        out.push_str(" xmlns=\"");
        out.push_str(SVG_NS);
        out.push('"');
    }
    for (k, v) in attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        out.push_str(&escape_attr(v));
        out.push('"');
    }
    out.push_str(if empty { "/>" } else { ">" });
}

fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(s: &str) -> String {
    escape_text(s).replace('"', "&quot;")
}

/// `"120"` or `"120px"` → 120.
fn px(v: &str) -> Option<u32> {
    let v = v.trim();
    let n = v.strip_suffix("px").unwrap_or(v).trim();
    n.parse::<f64>().ok().and_then(to_px)
}

fn to_px(n: f64) -> Option<u32> {
    (n.is_finite() && (1.0..=100_000.0).contains(&n)).then(|| n.round() as u32)
}

#[cfg(test)]
#[path = "svg_tests.rs"]
mod tests;
