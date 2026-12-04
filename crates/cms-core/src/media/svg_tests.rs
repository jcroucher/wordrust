//! The SVG sanitiser's hostile fixture corpus (E05-06).

use super::*;

/// OWASP-style SVG XSS and exfiltration vectors.
const HOSTILE: &[&str] = &[
    r#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect width="1" height="1"/></svg>"#,
    r#"<svg><script>alert(1)</script></svg>"#,
    r#"<svg><script><![CDATA[alert(1)]]></script></svg>"#,
    r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><script xlink:href="data:,alert(1)"/></svg>"#,
    r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><a xlink:href="javascript:alert(1)"><rect width="5" height="5"/></a></svg>"#,
    r#"<svg><a href="javascript&#58;alert(1)"><text>x</text></a></svg>"#,
    r#"<svg><foreignObject><iframe xmlns="http://www.w3.org/1999/xhtml" src="javascript:alert(1)"/></foreignObject></svg>"#,
    r#"<svg><animate attributeName="href" values="javascript:alert(1)"/></svg>"#,
    r#"<svg><set attributeName="onmouseover" to="alert(1)"/></svg>"#,
    r#"<svg><image href="https://evil.example/x.png"/></svg>"#,
    r#"<svg><image href="data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+"/></svg>"#,
    r#"<svg><use href="https://evil.example/s.svg#x"/></svg>"#,
    r#"<svg><style>@import url(https://evil.example/x.css);</style></svg>"#,
    r#"<svg><style>rect{fill:url('https://evil.example/x')}</style><rect/></svg>"#,
    r#"<svg><style>@im\port url(evil)</style></svg>"#,
    r#"<svg><style>@im/**/port 'evil'</style></svg>"#,
    r#"<svg><rect style="fill:url(https://evil.example/x)"/></svg>"#,
    r#"<svg><rect style="width:expression(alert(1))"/></svg>"#,
    r#"<svg><rect fill="url(https://evil.example/x#a)"/></svg>"#,
    r#"<?xml-stylesheet href="https://evil.example/x.css"?><svg><rect/></svg>"#,
    r#"<svg><rect onclick="alert(1)" ONMOUSEOVER="alert(2)" OnFocus="alert(3)"/></svg>"#,
    r#"<svg><handler xmlns:ev="http://www.w3.org/2001/xml-events" ev:event="load">alert(1)</handler></svg>"#,
    r#"<svg><filter id="f"><feImage href="https://evil.example/x"/></filter></svg>"#,
    r#"<svg><iframe srcdoc="&lt;script&gt;alert(1)&lt;/script&gt;"/></svg>"#,
    r#"<svg><text x="javascript:alert(1)">hi</text></svg>"#,
    r#"<svg><text>&lt;script&gt;alert(1)&lt;/script&gt;</text></svg>"#,
    r#"<svg><desc><![CDATA[</desc><script>alert(1)</script>]]></desc></svg>"#,
    r#"<svg><SCRIPT>alert(1)</SCRIPT></svg>"#,
    r#"<svg><a><g><script>alert(1)</script></g></a></svg>"#,
    r#"<svg><rect fill="java&#x09;script:alert(1)"/></svg>"#,
    r#"<svg><metadata><x:xmpmeta xmlns:x="adobe:ns:meta/">gps</x:xmpmeta></metadata></svg>"#,
    // Nested <style>: text after the inner one closes must still be checked.
    r#"<svg><style><style></style>@import url(https://evil.example/x.css); rect{fill:url(https://evil.example/t)}</style><rect/></svg>"#,
    r#"<svg><style><style/>@import url(https://evil.example/x.css);</style><rect/></svg>"#,
    r#"<svg><style><g><style>a{}</style></g>@import 'evil';</style></svg>"#,
    r#"<svg><style><style><style></style></style>rect{fill:url(https://evil.example/t)}</style></svg>"#,
    r#"<svg><style>a{}<style>b{}</style>@import 'evil';<style/>c{fill:url(https://evil.example/t)}</style></svg>"#,
    r#"<svg><style><a><style></style></a>@import 'evil';</style></svg>"#,
    r#"<svg><style><script>alert(1)</script>@import 'evil';</style></svg>"#,
    r#"<svg><g><style><style></style>@import 'evil';</style></g></svg>"#,
    r#"<svg><a><style><style></style>@import 'evil';</style></a></svg>"#,
    r#"<svg><foreignObject><style><style></style>@import 'evil';</style></foreignObject><rect/></svg>"#,
    r#"<svg><script><style></style>@import 'evil';</script><rect/></svg>"#,
    r#"<svg><defs><style><![CDATA[@import 'evil';]]></style></defs></svg>"#,
    // Loaders that take a plain string.
    r#"<svg><style>rect{fill:image-set('https://evil.example/x.png' 1x)}</style><rect/></svg>"#,
    r#"<svg><style>rect{background:-webkit-image-set("https://evil.example/x.png" 1x)}</style></svg>"#,
    r#"<svg><style>rect{background-image:src('https://evil.example/x.png')}</style></svg>"#,
    r#"<svg><rect style="background:image-set('https://evil.example/x.png' 1x)"/></svg>"#,
    r#"<svg><rect fill="image-set('https://evil.example/x.png' 1x)"/></svg>"#,
];

const BANNED: &[&str] = &[
    "<script",
    "onload",
    "onclick",
    "onmouseover",
    "onfocus",
    "javascript",
    "foreignobject",
    "<iframe",
    "evil",
    "@import",
    "<animate",
    "<set",
    "<handler",
    "image/svg",
    "<?xml",
    "expression",
    "xmpmeta",
    "srcdoc",
];

fn assert_clean(input: &str, out: &str) {
    let lower = out.to_ascii_lowercase();
    for b in BANNED {
        assert!(
            !lower.contains(b),
            "{b:?} survived in {out:?} (from {input:?})"
        );
    }
    // The output is itself a valid SVG, and sanitising it again changes nothing.
    let again = sanitize(out.as_bytes()).expect("output re-parses");
    assert_eq!(
        String::from_utf8(again.bytes).unwrap(),
        out,
        "not idempotent"
    );
}

#[test]
fn hostile_corpus_is_neutralised() {
    let mut kept = 0;
    for input in HOSTILE {
        // Refusing a file is also safe; most are cleaned rather than refused.
        if let Ok(c) = sanitize(input.as_bytes()) {
            kept += 1;
            assert_clean(input, std::str::from_utf8(&c.bytes).unwrap());
        }
    }
    assert!(kept > HOSTILE.len() / 2, "only {kept} cleaned");
}

#[test]
fn style_keeps_only_its_own_safe_text() {
    // The nested <style> is dropped; the outer sheet is checked as a whole.
    let out = |s: &str| String::from_utf8(sanitize(s.as_bytes()).unwrap().bytes).unwrap();
    assert_eq!(
        out("<svg><style>a{fill:red}<style>b{}</style> c{fill:blue}</style></svg>"),
        r#"<svg xmlns="http://www.w3.org/2000/svg"><style>a{fill:red} c{fill:blue}</style></svg>"#
    );
    assert_eq!(
        out("<svg><style><style></style>@import 'x';</style><rect/></svg>"),
        r#"<svg xmlns="http://www.w3.org/2000/svg"><style></style><rect/></svg>"#
    );
}

#[test]
fn entities_and_non_svg_are_refused() {
    let xxe =
        r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg><text>&x;</text></svg>"#;
    assert!(sanitize(xxe.as_bytes()).is_err());
    let laughs =
        r#"<!DOCTYPE svg [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;&a;">]><svg><text>&b;</text></svg>"#;
    assert!(sanitize(laughs.as_bytes()).is_err());
    assert!(sanitize(b"<html><svg/></html>").is_err());
    assert!(sanitize(b"<svg><g></svg>").is_err());
    assert!(sanitize(b"<svg>").is_err());
}

#[test]
fn harmless_drawing_survives() {
    let input = r##"<?xml version="1.0"?><!-- logo --><svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="120" height="60" viewBox="0 0 120 60"><defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/></linearGradient></defs><style>.a { fill: url(#g) } g > rect { stroke: #000 }</style><g><rect class="a" width="10" height="10" fill="url(#g)"/><use xlink:href="#g"/><text x="1" y="2">A &amp; B</text></g></svg>"##;
    let c = sanitize(input.as_bytes()).unwrap();
    let out = String::from_utf8(c.bytes).unwrap();
    assert!(
        out.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg""#),
        "{out}"
    );
    assert!(out.contains(r##"fill="url(#g)""##));
    assert!(out.contains(r##"xlink:href="#g""##));
    assert!(out.contains("A &amp; B"));
    assert!(out.contains("g &gt; rect"), "{out}");
    assert_eq!((c.width, c.height), (Some(120), Some(60)));
    let viewbox_only = sanitize(br#"<svg viewBox="0 0 300 150"/>"#).unwrap();
    assert_eq!(
        (viewbox_only.width, viewbox_only.height),
        (Some(300), Some(150))
    );
}

#[test]
fn data_raster_images_are_kept() {
    let input =
        r#"<svg><image href="data:image/png;base64,iVBORw0KGgo=" width="1" height="1"/></svg>"#;
    let out = String::from_utf8(sanitize(input.as_bytes()).unwrap().bytes).unwrap();
    assert!(out.contains("data:image/png;base64,iVBORw0KGgo="), "{out}");
}

/// Fuzz-ish: random splices of hostile and benign fragments never panic, never
/// let a banned construct through, and are idempotent.
#[test]
fn random_splices_stay_clean() {
    const PARTS: &[&str] = &[
        "<g>",
        "</g>",
        "<rect width=\"1\"/>",
        "<script>alert(1)</script>",
        "<a href=\"javascript:x\">",
        "</a>",
        "<style>@import 'evil';</style>",
        "<style>",
        "</style>",
        "<style><style></style>@import 'evil';</style>",
        "<style>a{fill:image-set('evil' 1x)}</style>",
        "<text>&lt;script&gt;</text>",
        "<foreignObject><b>x</b></foreignObject>",
        "<rect onload=\"x\"/>",
        "<![CDATA[<script>]]>",
        "<!-- c -->",
        "&amp;",
        "&#60;",
        "<use href=\"https://evil/x#y\"/>",
        "<animate attributeName=\"x\"/>",
        "<image href=\"data:text/html,x\"/>",
        "<rect style=\"fill:url(evil)\"/>",
        "text",
        "<g onclick=\"y\">",
        "<filter><feImage href=\"evil\"/></filter>",
        "<?pi x?>",
    ];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut cleaned = 0;
    for _ in 0..3000 {
        let n = (next() % 12) as usize;
        let mut doc = String::from("<svg>");
        for _ in 0..n {
            doc.push_str(PARTS[(next() % PARTS.len() as u64) as usize]);
        }
        doc.push_str("</svg>");
        if let Ok(c) = sanitize(doc.as_bytes()) {
            cleaned += 1;
            assert_clean(&doc, std::str::from_utf8(&c.bytes).unwrap());
        }
    }
    assert!(cleaned > 500, "only {cleaned} documents were well-formed");
}

#[test]
fn sniffing_hint() {
    assert!(looks_like_svg(
        b"\xEF\xBB\xBF  <?xml version=\"1.0\"?><svg/>"
    ));
    assert!(looks_like_svg(
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
    ));
    assert!(!looks_like_svg(b"GIF89a<svg"));
    assert!(!looks_like_svg(b"<?php echo 1; ?>"));
}
