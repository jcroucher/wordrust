//! Every Twenty Twenty-Five pattern the templates and parts use evaluates
//! statically (E16b-02); the rest are reported, never run.
use std::path::Path;

#[test]
fn twenty_twenty_five_patterns_evaluate() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/themes/twentytwentyfive/patterns");
    let mut failed = Vec::new();
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let path = e.unwrap().path();
        let p = cms_themeconv::php::pattern(&std::fs::read_to_string(&path).unwrap());
        n += 1;
        if let Err(e) = &p.markup {
            failed.push(format!(
                "{}: {e}",
                path.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    assert!(n > 90, "{n} patterns");
    assert!(
        failed.is_empty(),
        "{} of {n} not evaluated:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// E16b-01: Twenty Twenty-Five's `theme.json` maps onto tokens that load as
/// a wordrust theme's, with what wasn't mapped listed.
#[test]
fn twenty_twenty_five_tokens_map() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/themes/twentytwentyfive");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("theme.json")).unwrap()).unwrap();
    let c = cms_themeconv::tokens::convert(&json);
    let t = &c.tokens;
    assert_eq!(t["color"]["light"]["base"], "#FFFFFF");
    assert_eq!(t["color"]["light"]["accent-3"], "#503AA8");
    assert_eq!(t["color"]["light"]["bg"], "var(--color-base)");
    assert_eq!(t["color"]["light"]["text"], "var(--color-contrast)");
    assert_eq!(
        t["size"]["medium"],
        "clamp(1rem, calc(1rem + 0.125 * (100vw - 20rem) / 80), 1.125rem)"
    );
    assert_eq!(t["size"]["small"], "0.875rem");
    assert_eq!(t["size"]["h1"], "var(--size-xx-large)");
    assert_eq!(t["space"]["50"], "clamp(30px, 5vw, 50px)");
    assert_eq!(t["space"]["gutter"], "var(--space-50)");
    assert_eq!(t["layout"]["content"], "645px");
    assert_eq!(t["font"]["body"], "var(--font-manrope)");
    assert_eq!(t["font"]["manrope"], "Manrope, sans-serif");
    assert_eq!(c.fonts.len(), 2);
    assert_eq!(
        c.fonts[0].src,
        "assets/fonts/manrope/Manrope-VariableFont_wght.woff2"
    );
    // The tokens compile, and the CSS only uses them.
    let names = cms_theme::tokens::variable_names(t).unwrap();
    let css = format!("{}{}", cms_theme::tokens::to_css(t).unwrap(), c.css);
    cms_theme::tokens::check_var_refs(&css, &names).unwrap();
    assert!(
        c.css
            .contains("body { background-color: var(--color-base); color: var(--color-contrast);"),
        "{}",
        c.css
    );
    assert!(
        c.css.contains(
            ".button, button[type=\"submit\"] { background-color: var(--color-contrast);"
        ),
        "{}",
        c.css
    );
    assert!(c.css.contains(".button:hover"), "{}", c.css);
    // What isn't mapped is listed.
    assert!(
        c.unmapped
            .iter()
            .any(|u| u.starts_with("styles.blocks.core/comment-date")),
        "{:#?}",
        c.unmapped
    );
    assert!(
        c.unmapped
            .iter()
            .any(|u| u.contains("custom CSS isn't copied")),
        "{:#?}",
        c.unmapped
    );
    assert!(c.mapped >= 20, "{}", c.mapped);
}
