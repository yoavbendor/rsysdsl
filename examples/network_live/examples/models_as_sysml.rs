//! Write every model of this crate as SysML into the folder given: `<folder>/<model>.sysml`.

use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args()
        .nth(1)
        .ok_or("usage: models_as_sysml <folder>")?;
    for (name, network) in network_live::models::all() {
        let file = Path::new(&folder).join(format!("{name}.sysml"));
        std::fs::write(file, network.to_sysml()?)?;
    }
    Ok(())
}
