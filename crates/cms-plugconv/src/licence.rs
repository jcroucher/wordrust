//! The plugin's licence, for the licensing gate (`docs/migration/plugins.md`
//! §4). Evidence comes from the plugin header, `readme.txt`, licence files
//! and `composer.json`. Each piece is classed; any proprietary evidence
//! makes the whole proprietary (a GPL header beside an EULA is a conflict,
//! and the gate treats it as not GPL). No evidence is unknown.
//!
//! Not legal advice: this reads what the plugin says about itself.

use serde::{Deserialize, Serialize};

use crate::archive::{Plugin, is_licence_file};
use crate::header::Header;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// GPL: a source-informed conversion, output GPL with attribution.
    Gpl,
    /// A licence GPL code may include (MIT, BSD, LGPL, Apache-2.0 with GPLv3).
    GplCompatible,
    /// Spec-only conversion or decline.
    Proprietary,
    /// Nothing says: spec-only conversion or decline.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// `header`, `readme.txt`, `LICENSE`, `composer.json`, …
    pub source: String,
    /// What it says (shortened).
    pub text: String,
    pub spdx: Option<String>,
    pub class: Class,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Licence {
    pub class: Class,
    /// The licence's SPDX id, when the evidence agrees on one.
    pub spdx: Option<String>,
    pub evidence: Vec<Evidence>,
    /// GPL (or compatible) evidence beside proprietary evidence.
    pub conflict: bool,
    /// What a source-informed conversion is licensed under (GPL classes only).
    pub output: Option<String>,
}

impl Licence {
    /// Whether the gate allows a source-informed conversion.
    pub fn source_informed_allowed(&self) -> bool {
        matches!(self.class, Class::Gpl | Class::GplCompatible) && !self.conflict
    }
}

/// `(spdx, class)` of a licence name or text.
pub fn classify(text: &str) -> Option<(String, Class)> {
    let t = text.to_ascii_lowercase();
    let t = t.replace(['\n', '\r', '\t'], " ");
    let has = |s: &str| t.contains(s);
    let later =
        has("or later") || has("or-later") || has("any later") || has("+") || has("-or-later");
    if has("proprietary")
        || has("all rights reserved")
        || has("end user license")
        || has("end-user license")
        || has("eula")
        || has("commercial license")
        || has("envato")
        || has("codecanyon")
        || has("themeforest")
        || has("not for redistribution")
    {
        return Some(("LicenseRef-Proprietary".into(), Class::Proprietary));
    }
    if has("lgpl") || has("lesser general public") {
        let v = if has("3") { "LGPL-3.0" } else { "LGPL-2.1" };
        return Some((
            format!("{v}{}", if later { "-or-later" } else { "-only" }),
            Class::GplCompatible,
        ));
    }
    if has("agpl") || has("affero") {
        return Some(("AGPL-3.0-or-later".into(), Class::GplCompatible));
    }
    if has("gpl") || has("general public license") {
        let v3 = has("gplv3")
            || has("gpl-3")
            || has("gpl 3")
            || has("gpl v3")
            || has("version 3")
            || has("gpl-3.0");
        let v = if v3 { "GPL-3.0" } else { "GPL-2.0" };
        // GPL without a version, as WordPress's own "GPL" lines go, is read
        // as "or later" (§4: the gate's output is GPL-2.0-or-later anyway).
        let suffix = if later || !(has("only") || has("version 2 only")) {
            "-or-later"
        } else {
            "-only"
        };
        return Some((format!("{v}{suffix}"), Class::Gpl));
    }
    if has("apache") {
        return Some(("Apache-2.0".into(), Class::GplCompatible));
    }
    if has("mit license")
        || t.trim() == "mit"
        || has("permission is hereby granted, free of charge")
    {
        return Some(("MIT".into(), Class::GplCompatible));
    }
    // Whole words only: "isc" is in "disclaimer".
    for (pattern, id) in [
        (r"\bbsd[- ]?3\b", "BSD-3-Clause"),
        (r"\bbsd[- ]?2\b", "BSD-2-Clause"),
        (r"\bbsd\b", "BSD-3-Clause"),
        (r"\bisc\b", "ISC"),
        (r"\bzlib\b", "Zlib"),
        (r"\bunlicense\b", "Unlicense"),
        (r"\bcc0\b", "CC0-1.0"),
        (r"\bpublic domain\b", "LicenseRef-PublicDomain"),
        (r"\bmpl-2(\.0)?\b|mozilla public license", "MPL-2.0"),
    ] {
        if regex::Regex::new(pattern)
            .expect("static regex")
            .is_match(&t)
        {
            return Some((id.into(), Class::GplCompatible));
        }
    }
    None
}

fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(120) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

pub fn detect(plugin: &Plugin, header: &Header) -> Licence {
    let mut evidence = Vec::new();
    let mut push = |source: &str, text: &str| {
        let (spdx, class) = classify(text).map_or((None, Class::Unknown), |(s, c)| (Some(s), c));
        evidence.push(Evidence {
            source: source.into(),
            text: short(text),
            spdx,
            class,
        });
    };
    if let Some(l) = &header.licence {
        push("header License", l);
    }
    if let Some(u) = &header.licence_uri {
        push("header License URI", u);
    }
    for (path, src) in &plugin.files {
        if path.eq_ignore_ascii_case("readme.txt")
            && let Some(l) = src.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("License")
                    .then(|| v.trim().to_string())
            })
        {
            push("readme.txt License", &l);
        }
        if is_licence_file(path) {
            // The licence's own opening says which it is.
            let head: String = src.chars().take(2000).collect();
            push(path, &head);
        }
        if path == "composer.json"
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(src)
        {
            match &v["license"] {
                serde_json::Value::String(s) => push("composer.json", s),
                serde_json::Value::Array(a) => {
                    for s in a.iter().filter_map(|x| x.as_str()) {
                        push("composer.json", s);
                    }
                }
                _ => {}
            }
        }
    }
    let known: Vec<&Evidence> = evidence
        .iter()
        .filter(|e| e.class != Class::Unknown)
        .collect();
    let proprietary = known.iter().any(|e| e.class == Class::Proprietary);
    let open = known
        .iter()
        .any(|e| matches!(e.class, Class::Gpl | Class::GplCompatible));
    let class = if proprietary {
        Class::Proprietary
    } else if known.iter().any(|e| e.class == Class::Gpl) {
        Class::Gpl
    } else if open {
        Class::GplCompatible
    } else {
        Class::Unknown
    };
    let ids: std::collections::BTreeSet<&str> = known
        .iter()
        .filter(|e| e.class == class)
        .filter_map(|e| e.spdx.as_deref())
        .collect();
    let spdx = (ids.len() == 1)
        .then(|| ids.iter().next().map(|s| (*s).to_string()))
        .flatten();
    let output = matches!(class, Class::Gpl | Class::GplCompatible).then(|| {
        // GPLv3-only material (and Apache-2.0) can only go into GPLv3.
        if ids.iter().any(|s| {
            s.starts_with("GPL-3.0")
                || s.starts_with("LGPL-3.0")
                || s.starts_with("AGPL")
                || *s == "Apache-2.0"
        }) {
            "GPL-3.0-or-later".to_string()
        } else {
            "GPL-2.0-or-later".to_string()
        }
    });
    Licence {
        class,
        spdx,
        evidence,
        conflict: proprietary && open,
        output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(files: &[(&str, &str)]) -> Plugin {
        Plugin {
            folder: Some("p".into()),
            files: files
                .iter()
                .map(|(p, s)| ((*p).to_string(), (*s).to_string()))
                .collect(),
            other: vec![],
        }
    }

    fn header(licence: Option<&str>) -> Header {
        Header {
            name: "P".into(),
            licence: licence.map(str::to_string),
            ..Header::default()
        }
    }

    #[test]
    fn names_are_classed() {
        assert_eq!(
            classify("GPLv2 or later"),
            Some(("GPL-2.0-or-later".into(), Class::Gpl))
        );
        assert_eq!(
            classify("GPL-2.0+"),
            Some(("GPL-2.0-or-later".into(), Class::Gpl))
        );
        assert_eq!(
            classify("GPLv3"),
            Some(("GPL-3.0-or-later".into(), Class::Gpl))
        );
        assert_eq!(
            classify("GPL v2 only"),
            Some(("GPL-2.0-only".into(), Class::Gpl))
        );
        assert_eq!(classify("MIT").map(|x| x.1), Some(Class::GplCompatible));
        assert_eq!(
            classify("Proprietary").map(|x| x.1),
            Some(Class::Proprietary)
        );
        assert_eq!(
            classify("Copyright 2026 Acme. All rights reserved.").map(|x| x.1),
            Some(Class::Proprietary)
        );
        assert_eq!(classify("see website"), None);
        assert_eq!(classify("See the disclaimer."), None, "whole words only");
    }

    #[test]
    fn evidence_combines() {
        let gpl = detect(
            &plugin(&[(
                "LICENSE",
                "GNU GENERAL PUBLIC LICENSE\n Version 2, June 1991 ... or (at your option) any later version",
            )]),
            &header(Some("GPLv2 or later")),
        );
        assert_eq!(
            (gpl.class, gpl.spdx.as_deref(), gpl.output.as_deref()),
            (
                Class::Gpl,
                Some("GPL-2.0-or-later"),
                Some("GPL-2.0-or-later")
            )
        );
        assert!(gpl.source_informed_allowed());

        let mixed = detect(
            &plugin(&[(
                "license.txt",
                "End User License Agreement. All rights reserved.",
            )]),
            &header(Some("GPLv2")),
        );
        assert_eq!(mixed.class, Class::Proprietary);
        assert!(mixed.conflict && !mixed.source_informed_allowed());

        let none = detect(&plugin(&[]), &header(None));
        assert_eq!(none.class, Class::Unknown);
        assert!(!none.source_informed_allowed());

        let mit = detect(
            &plugin(&[("composer.json", r#"{"license": "MIT"}"#)]),
            &header(None),
        );
        assert_eq!(
            (mit.class, mit.output.as_deref()),
            (Class::GplCompatible, Some("GPL-2.0-or-later"))
        );
        let apache = detect(&plugin(&[]), &header(Some("Apache-2.0")));
        assert_eq!(apache.output.as_deref(), Some("GPL-3.0-or-later"));
    }
}
