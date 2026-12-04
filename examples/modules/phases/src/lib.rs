//! Records each lifecycle phase as a `phases.note` (its schema is in
//! `crates/cms-deploy/tests/fixtures/`, added to the artifact by the tests, so
//! `examples/site-types` stays the events module's), so tests can see which
//! phases ran and with what: `install`, `migrate` (with the old version) and
//! `uninstall` write a note; `start` tries to and must be refused (read-only).

use cms_sdk::prelude::*;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
}

impl Object for Note {
    const TYPE_ID: &'static str = "phases.note";
    const VERSION: u32 = 1;
}

fn note(ctx: &Ctx, text: String) -> Result<()> {
    ctx.tx(|tx| {
        tx.create(&Note { text })?;
        Ok(())
    })
}

#[cms::lifecycle("install")]
pub fn install(_from: Option<String>, ctx: &Ctx) -> Result<()> {
    note(ctx, "Seeded by install".into())
}

#[cms::lifecycle("migrate")]
pub fn migrate(from: Option<String>, ctx: &Ctx) -> Result<()> {
    note(ctx, format!("Migrated from {}", from.unwrap_or_default()))
}

#[cms::lifecycle("start")]
pub fn start(_from: Option<String>, ctx: &Ctx) -> Result<()> {
    // Read-only: this must fail, and start carries on.
    let _ = note(ctx, "Written by start".into());
    Ok(())
}

#[cms::lifecycle("uninstall")]
pub fn uninstall(_from: Option<String>, ctx: &Ctx) -> Result<()> {
    note(ctx, "Uninstall ran".into())
}

cms::export! { lifecycle: [install, migrate, start, uninstall] }
