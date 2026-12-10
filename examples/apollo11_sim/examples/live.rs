//! Run every Apollo11 scenario and write one live HTML page: block diagram derived from the model,
//! data flow, events and verdicts. Usage: cargo run -p apollo11-sim --example live [OUTPUT_DIR]
//! (default: target/sim-live)

use std::path::Path;

fn main() -> std::io::Result<()> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/sim-live".to_string());
    let page = sysml_sim::live::write_page(
        "Apollo11",
        apollo11_sim::scenarios(),
        &apollo11_model::build_apollo11_model(),
        Path::new(&out),
    )?;
    println!("{}", page.display());
    Ok(())
}
