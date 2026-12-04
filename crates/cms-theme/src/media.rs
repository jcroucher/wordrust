//! The `picture()` template function: responsive images from core's variants
//! (E05-03).
//!
//! ```jinja
//! {{ picture(page.featured_image, sizes="(min-width: 48rem) 45rem, 100vw", loading="eager", fetchpriority="high") }}
//! ```
//!
//! For a JPEG, PNG or WebP it emits a `<picture>` with an AVIF (and WebP)
//! `<source>` and an `<img>` whose `srcset` lists the allow-listed widths in the
//! original's format, ending with the original itself. Other images (GIF, SVG)
//! get a plain `<img>`. `width`/`height` are always set (no layout shift), the
//! focal point becomes `fx-*`/`fy-*` classes for `object-position` (no inline style: CSP), and `alt` comes from the media
//! library unless overridden.
//!
//! Keyword arguments: `sizes` (default `100vw`), `alt`, `class`, `loading`
//! (`lazy` or `eager`, default `lazy`), `fetchpriority` (`high`, `low`, `auto`).

use cms_core::media::variants::{self, Format};
use minijinja::value::Kwargs;
use minijinja::{Error, ErrorKind, Value};

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
}

fn attr_str(v: &Value, key: &str) -> Option<String> {
    v.get_attr(key)
        .ok()
        .filter(|x| !x.is_undefined() && !x.is_none())
        .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
}

fn attr_u32(v: &Value, key: &str) -> Option<u32> {
    v.get_attr(key)
        .ok()
        .and_then(|x| x.as_i64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}

/// Only site-relative media paths become `src` (the value comes from core,
/// but a theme could pass anything).
fn safe_src(url: &str) -> bool {
    crate::site_path(url)
}

/// The focal point as a percentage rounded to a 5% step (`0`, `5`, … `100`).
fn focal_step(v: f64) -> u32 {
    ((v * 20.0).round() as u32).min(20) * 5
}

/// The `fx-*` / `fy-*` classes `picture()` puts on a cropped image, appended to
/// every theme's stylesheet: `object-position` from two custom properties.
pub fn focal_css() -> String {
    let mut css =
        String::from("img[class*=\"fx-\"] { object-position: var(--fx, 50%) var(--fy, 50%); }\n");
    for step in (0..=100).step_by(5) {
        css.push_str(&format!(
            ".fx-{step} {{ --fx: {step}%; }} .fy-{step} {{ --fy: {step}%; }}\n"
        ));
    }
    css
}

pub fn picture(image: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let sizes: Option<String> = kwargs.get("sizes")?;
    let alt: Option<String> = kwargs.get("alt")?;
    let class: Option<String> = kwargs.get("class")?;
    let loading: Option<String> = kwargs.get("loading")?;
    let priority: Option<String> = kwargs.get("fetchpriority")?;
    kwargs.assert_all_used()?;
    if image.is_undefined() || image.is_none() {
        return Ok(Value::from_safe_string(String::new()));
    }
    let Some(url) = attr_str(&image, "url").filter(|u| safe_src(u)) else {
        return Ok(Value::from_safe_string(String::new()));
    };
    let loading = match loading.as_deref() {
        None | Some("lazy") => "lazy",
        Some("eager") => "eager",
        Some(other) => {
            return Err(Error::new(
                ErrorKind::InvalidOperation,
                format!("picture(): loading must be \"lazy\" or \"eager\", not {other:?}"),
            ));
        }
    };
    let priority = match priority.as_deref() {
        None => None,
        Some(p @ ("high" | "low" | "auto")) => Some(p),
        Some(other) => {
            return Err(Error::new(
                ErrorKind::InvalidOperation,
                format!("picture(): fetchpriority must be high, low or auto, not {other:?}"),
            ));
        }
    };
    let alt = alt.or_else(|| attr_str(&image, "alt")).unwrap_or_default();
    let sizes = sizes.unwrap_or_else(|| "100vw".into());
    let width = attr_u32(&image, "width");
    let height = attr_u32(&image, "height");
    let mime = attr_str(&image, "mime").unwrap_or_default();
    let sha = attr_str(&image, "sha256").unwrap_or_default();

    let mut img = format!("<img src=\"{}\"", esc(&url));
    let mut sources = String::new();
    let native = Format::native(&mime);
    if let (Some(w), Some(native), true) = (width, native, sha.len() == 64) {
        for f in variants::formats_for(&mime) {
            let set = variants::srcset(&sha, &mime, w, &url, *f);
            if *f == native {
                img.push_str(&format!(
                    " srcset=\"{}\" sizes=\"{}\"",
                    esc(&set),
                    esc(&sizes)
                ));
            } else {
                sources.push_str(&format!(
                    "<source type=\"{}\" srcset=\"{}\" sizes=\"{}\">",
                    f.mime(),
                    esc(&set),
                    esc(&sizes)
                ));
            }
        }
    }
    img.push_str(&format!(" alt=\"{}\"", esc(&alt)));
    if let (Some(w), Some(h)) = (width, height) {
        img.push_str(&format!(" width=\"{w}\" height=\"{h}\""));
    }
    let mut classes: Vec<String> = class.into_iter().collect();
    if let Ok(focal) = image.get_attr("focal")
        && let (Ok(x), Ok(y)) = (
            focal.get_attr("x").and_then(f64::try_from),
            focal.get_attr("y").and_then(f64::try_from),
        )
        && (0.0..=1.0).contains(&x)
        && (0.0..=1.0).contains(&y)
    {
        // Classes, not an inline style: the page CSP has no `unsafe-inline`.
        classes.push(format!("fx-{} fy-{}", focal_step(x), focal_step(y)));
    }
    if !classes.is_empty() {
        img.push_str(&format!(" class=\"{}\"", esc(&classes.join(" "))));
    }
    img.push_str(&format!(" loading=\"{loading}\" decoding=\"async\""));
    if let Some(p) = priority {
        img.push_str(&format!(" fetchpriority=\"{p}\""));
    }
    img.push('>');
    let html = if sources.is_empty() {
        img
    } else {
        format!("<picture>{sources}{img}</picture>")
    };
    Ok(Value::from_safe_string(html))
}

#[cfg(test)]
mod tests {
    use super::*;
    use minijinja::Environment;
    use minijinja::value::Serde;
    use serde_json::json;

    fn render(tpl: &str, image: serde_json::Value) -> String {
        let mut env = Environment::new();
        env.add_function("picture", picture);
        env.render_str(
            tpl,
            minijinja::context! { image => Value::from(Serde(image)) },
        )
        .unwrap()
    }

    #[test]
    fn jpeg_gets_sources_and_srcset() {
        let sha = "ab".repeat(32);
        let html = render(
            r#"{{ picture(image, sizes="50vw", loading="eager", fetchpriority="high") }}"#,
            json!({"url": format!("/media/{sha}/a.jpg"), "alt": "A \"cat\"", "width": 700,
                   "height": 350, "mime": "image/jpeg", "sha256": sha, "focal": {"x": 0.25, "y": 0.5}}),
        );
        assert!(html.starts_with("<picture><source type=\""), "{html}");
        assert!(html.contains("<source type=\"image/webp\""));
        assert_eq!(
            html.contains("<source type=\"image/avif\""),
            cms_core::media::variants::AVIF
        );
        assert!(html.contains(&format!("/media/{sha}/v/640.webp 640w")));
        assert!(html.contains(&format!("/media/{sha}/v/700.webp 700w")));
        assert!(html.contains(&format!(
            "srcset=\"/media/{sha}/v/320.jpg 320w, /media/{sha}/v/480.jpg 480w, /media/{sha}/v/640.jpg 640w, /media/{sha}/a.jpg 700w\""
        )));
        assert!(html.contains("sizes=\"50vw\""));
        assert!(html.contains("alt=\"A &quot;cat&quot;\""));
        assert!(html.contains("width=\"700\" height=\"350\""));
        assert!(html.contains("loading=\"eager\""));
        assert!(html.contains("fetchpriority=\"high\""));
        assert!(html.contains("class=\"fx-25 fy-50\""), "{html}");
        assert!(!html.contains("style="));
        assert!(focal_css().contains(".fx-25 { --fx: 25%; }"));
        assert!(html.ends_with("></picture>"));
    }

    #[test]
    fn gif_and_svg_get_a_plain_img() {
        let html = render(
            "{{ picture(image) }}",
            json!({"url": "/media/x/a.gif", "alt": "", "width": 10, "height": 10,
                   "mime": "image/gif", "sha256": "cd".repeat(32)}),
        );
        assert_eq!(
            html,
            r#"<img src="/media/x/a.gif" alt="" width="10" height="10" loading="lazy" decoding="async">"#
        );
    }

    #[test]
    fn nothing_for_none_or_foreign_urls() {
        assert_eq!(render("{{ picture(none) }}", json!(null)), "");
        let html = render(
            "{{ picture(image) }}",
            json!({"url": "javascript:alert(1)", "alt": ""}),
        );
        assert_eq!(html, "");
    }

    #[test]
    fn bad_arguments_fail_the_render() {
        let mut env = Environment::new();
        env.add_function("picture", picture);
        let ctx = minijinja::context! { image => Value::from(Serde(json!({"url": "/a"}))) };
        assert!(
            env.render_str("{{ picture(image, loading='soon') }}", ctx.clone())
                .is_err()
        );
        assert!(
            env.render_str("{{ picture(image, colour='red') }}", ctx)
                .is_err()
        );
    }
}
