//! Design-from-URL (E16b-10, `docs/migration/themes.md` §5): "make mine look
//! like this site", without copying it.
//!
//! Input: a `--public-site` capture of 1–20 public pages of one site
//! (`e2e/capture/capture.mjs`, which honours robots.txt, rate-limits, sends no
//! credentials and skips login, paywall and bot-challenge pages). Then:
//!
//! 1. a site name that resembles the source's is refused
//!    ([`crate::safety::impersonation`]);
//! 2. the capture becomes the abstract description ([`crate::extract`]):
//!    roles and classifications, no values;
//! 3. an original theme is generated from it ([`crate::generate`]);
//! 4. the source's fingerprints are written beside it (`design-source.json`)
//!    and every safeguard runs ([`crate::safety::check_theme`]); any
//!    failure removes the theme and is an error.
//!
//! The checks gate re-runs step 4's checks on every later change to the
//! theme (`design-safety`), so an edit can't copy the source either.

use std::path::Path;

use anyhow::bail;
use serde_json::{Value as Json, json};

use crate::report::Report;
use crate::safety::{self, Source};

/// The fingerprints file kept with a theme made from a site.
pub const SOURCE_FILE: &str = "design-source.json";

/// Makes an original theme at `out` from `capture`, for a site called
/// `site_name`. Returns the report (its `safety` lists every check).
pub fn design_from_capture(
    capture: &Json,
    site_name: &str,
    out: &Path,
    id: &str,
    name: &str,
) -> anyhow::Result<Report> {
    let pages = capture["pages"].as_array().cloned().unwrap_or_default();
    if pages.is_empty() {
        bail!("the capture has no usable pages (see its skipped list)");
    }
    if pages.iter().any(|p| p["safety"].get("text").is_none()) {
        bail!("capture the site with --public-site: the safeguards need its fingerprints");
    }
    let source = safety::source_from_capture(capture);
    if let Some(why) = safety::impersonation(site_name, &source) {
        bail!("refused: {why}");
    }
    let description = crate::extract::extract(capture)?;
    let hosts: Vec<String> = pages
        .iter()
        .filter_map(|p| p["safety"]["host"].as_str().map(str::to_string))
        .collect();
    let mut report = crate::generate::generate(
        &description,
        out,
        id,
        name,
        json!({ "path": "design-from-url", "hosts": hosts, "skipped": capture["skipped"] }),
    )?;
    std::fs::write(
        out.join(SOURCE_FILE),
        serde_json::to_string(&source)? + "\n",
    )?;
    let checks = safety::check_theme(out, &source);
    let failed: Vec<String> = checks
        .iter()
        .filter(|c| !c.passed)
        .flat_map(|c| c.findings.iter().map(move |f| format!("{}: {f}", c.name)))
        .collect();
    if !failed.is_empty() {
        let _ = std::fs::remove_dir_all(out);
        bail!(
            "the generated theme failed the safeguards: {}",
            failed.join("; ")
        );
    }
    report.safety = checks;
    std::fs::write(
        out.join("conversion-report.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    Ok(report)
}

/// The safeguards for a theme directory that carries `design-source.json`
/// (the checks gate's `design-safety`); `None` for any other theme.
pub fn recheck(theme: &Path) -> Option<anyhow::Result<Vec<safety::Check>>> {
    let path = theme.join(SOURCE_FILE);
    if !path.is_file() {
        return None;
    }
    Some((|| {
        let source: Source = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        Ok(safety::check_theme(theme, &source))
    })())
}
