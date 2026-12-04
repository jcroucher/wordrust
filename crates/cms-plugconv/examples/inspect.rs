//! `cargo run -p cms-plugconv --example inspect -- plugin.zip`: what the
//! intake finds in a plugin zip, as JSON.
fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: inspect <plugin.zip>"))?;
    let intake = cms_plugconv::inspect(&std::fs::read(path)?)?;
    println!("{}", serde_json::to_string_pretty(&intake)?);
    Ok(())
}
