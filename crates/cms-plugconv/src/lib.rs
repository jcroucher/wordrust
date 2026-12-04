//! WordPress plugin conversion intake (M8, `docs/migration/plugins.md`):
//! what's known about a plugin before any model reads its source.
//!
//! - [`archive`]: the uploaded zip, read in memory and defensively (it is
//!   untrusted input); nothing is unpacked or run.
//! - [`header`]: the main file's plugin header.
//! - [`licence`]: the licence, from the header, licence files and
//!   `composer.json`, classed for the licensing gate (§4).
//! - [`inventory`]: a static scan of the PHP (§1 step 1): hooks, shortcodes,
//!   blocks, types, options, tables, REST routes, cron, mail, remote hosts,
//!   admin pages, assets, and licence-key and update code.
//! - [`hooks`]: the WordPress hook map (`docs/extension-api.md` §10 and §11):
//!   each hook is mapped or a gap.
//! - [`tier`]: the proposed compatibility tier (§5).
//! - [`goldens`]: normalising what the oracle records (§3.4).
//! - [`replay`]: comparing a converted module with the goldens, and the score.
//!
//! The scan reads PHP as text, with comments and strings handled by a small
//! lexer; it finds literal names, and says so where a name is computed.

pub mod archive;
pub mod goldens;
pub mod header;
pub mod hooks;
pub mod inventory;
pub mod licence;
pub mod replay;
pub mod tier;

use serde::Serialize;

/// Everything the intake learns about one plugin.
#[derive(Debug, Clone, Serialize)]
pub struct Intake {
    pub header: header::Header,
    /// The main file, relative to the plugin's folder.
    pub main_file: String,
    pub licence: licence::Licence,
    pub inventory: inventory::Inventory,
    pub tier: tier::Proposal,
}

/// Reads an uploaded plugin zip and inspects it.
pub fn inspect(zip: &[u8]) -> anyhow::Result<Intake> {
    let plugin = archive::read(zip)?;
    let (main_file, header) = plugin.main()?;
    let licence = licence::detect(&plugin, &header);
    let inventory = inventory::scan(&plugin);
    let tier = tier::propose(&header, &plugin, &inventory);
    Ok(Intake {
        header,
        main_file,
        licence,
        inventory,
        tier,
    })
}
