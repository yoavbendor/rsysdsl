//! Run every Microwave scenario and write one live HTML page: block diagram derived from the model,
//! data flow, events and verdicts. Usage: cargo run -p microwave-sim --example live [OUTPUT_DIR]
//! (default: target/sim-live)

use std::path::Path;

fn main() -> std::io::Result<()> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/sim-live".to_string());
    let page = sysml_sim::live::write_page(
        "Microwave",
        microwave_sim::scenarios(),
        &microwave::build_model(),
        Path::new(&out),
    )?;
    println!("{}", page.display());
    Ok(())
}
