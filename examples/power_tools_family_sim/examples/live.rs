//! Run every PowerTools scenario and write one live HTML page: block diagram, data flow, events, verdicts.
//! Usage: cargo run -p power-tools-family-sim --example live [OUTPUT_DIR]   (default: target/sim-live)

use std::path::Path;

fn main() -> std::io::Result<()> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/sim-live".to_string());
    let page = sysml_sim::live::write_page(
        "PowerTools",
        power_tools_family_sim::scenarios(),
        Some(&power_tools_family_sim::diagram()),
        Path::new(&out),
    )?;
    println!("{}", page.display());
    Ok(())
}
