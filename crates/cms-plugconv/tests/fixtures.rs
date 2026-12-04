//! The fixture plugins (fixtures/plugins): each licence class the gate
//! handles, and each tier shape the inventory proposes (E16c-08, E16c-09).

use std::io::Write;
use std::path::{Path, PathBuf};

use cms_plugconv::hooks::Class;
use cms_plugconv::licence;

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The fixture plugin `name`, zipped as WordPress plugins are: in its folder.
fn zip(name: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plugins");
    let dir = root.join(name);
    let mut list = Vec::new();
    files(&dir, &mut list);
    list.sort();
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        for p in list {
            let rel = p.strip_prefix(&root).unwrap().display().to_string();
            w.start_file(rel, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(&std::fs::read(&p).unwrap()).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn licence_classes_and_tiers() {
    for (name, class, tier) in [
        ("gpl-toc", licence::Class::Gpl, "T1"),
        ("hello-lyrics", licence::Class::Gpl, "T1"),
        ("mit-tables", licence::Class::GplCompatible, "T2"),
        ("pro-widgets", licence::Class::Proprietary, "T2"),
        ("no-licence", licence::Class::Unknown, "T1"),
    ] {
        let i = cms_plugconv::inspect(&zip(name)).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert_eq!(i.licence.class, class, "{name}: {:#?}", i.licence.evidence);
        assert_eq!(i.tier.tier, tier, "{name}: {:?}", i.tier.reasons);
        assert!(!i.inventory.hooks.is_empty(), "{name}");
        assert_eq!(i.main_file, format!("{name}.php"));
    }
}

#[test]
fn what_the_gate_and_the_inventory_say() {
    let toc = cms_plugconv::inspect(&zip("gpl-toc")).unwrap();
    assert!(toc.licence.source_informed_allowed());
    assert_eq!(toc.licence.output.as_deref(), Some("GPL-2.0-or-later"));
    assert_eq!(toc.inventory.shortcodes[0].name, "toc");
    assert_eq!(toc.inventory.admin_pages[0].name, "Table of Contents");
    assert_eq!(toc.inventory.gaps().count(), 0);

    let mit = cms_plugconv::inspect(&zip("mit-tables")).unwrap();
    assert_eq!(mit.licence.spdx.as_deref(), Some("MIT"));
    let gaps: Vec<&str> = mit.inventory.gaps().map(|h| h.name.as_str()).collect();
    assert_eq!(gaps, ["posts_where", "pre_option_blogname"]);
    let digest = mit
        .inventory
        .hooks
        .iter()
        .find(|h| h.name == "booking_log_digest")
        .unwrap();
    assert_eq!(digest.class, Class::Own);
    assert_eq!(mit.inventory.tables[0].name, "booking_log");
    assert_eq!(mit.inventory.cron[0].name, "booking_log_digest");
    assert_eq!(mit.inventory.rest_routes[0].name, "booking-log/v1/entries");
    assert_eq!(mit.inventory.lifecycle[0].name, "activation");

    // A GPL header beside an EULA: proprietary, a conflict, and no
    // source-informed conversion. Its licence and update code is flagged.
    let pro = cms_plugconv::inspect(&zip("pro-widgets")).unwrap();
    assert!(pro.licence.conflict && !pro.licence.source_informed_allowed());
    assert_eq!(pro.licence.output, None);
    assert_eq!(
        pro.header.update_uri.as_deref(),
        Some("https://updates.pro-widgets.example/")
    );
    let flagged: Vec<&str> = pro
        .inventory
        .licence_code
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    for f in [
        "pre_set_site_transient_update_plugins",
        "plugins_api",
        "license_key",
        "check_license",
    ] {
        assert!(flagged.contains(&f), "{f}: {flagged:?}");
    }
    assert_eq!(
        pro.inventory.remote[0].name,
        "licensing.pro-widgets.example"
    );

    let quiet = cms_plugconv::inspect(&zip("no-licence")).unwrap();
    assert!(quiet.licence.evidence.is_empty());
    assert!(!quiet.licence.source_informed_allowed());
}
