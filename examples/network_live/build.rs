//! Compiles a Rust network model into the crate. `RSYSDSL_LIVE_MODEL` names a `.rs` file with one
//! `pub fn <name>() -> Network` (what `rsysdsl net-import` writes, or a hand-written model that
//! uses only `sysml_net`); without it, the checked-in Baseline8 import is used.
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=RSYSDSL_LIVE_MODEL");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let path = match env::var_os("RSYSDSL_LIVE_MODEL") {
        Some(p) => PathBuf::from(p),
        None => manifest.join("../../crates/sysml-net/tests/generated/baseline8_import.rs"),
    };
    println!("cargo:rerun-if-changed={}", path.display());
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("RSYSDSL_LIVE_MODEL: cannot read {}: {e}", path.display()));
    // Inner doc comments cannot be included into a module.
    let body: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//!"))
        .map(|l| format!("{l}\n"))
        .collect();
    let builders: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub fn "))
        .filter(|rest| rest.replace(' ', "").contains("()->Network"))
        .filter_map(|rest| rest.split('(').next())
        .collect();
    let name = match builders.as_slice() {
        [one] => one.trim().to_string(),
        other => panic!(
            "{}: expected one `pub fn <name>() -> Network`, found {}",
            path.display(),
            other.len()
        ),
    };
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("model.rs");
    let code = format!(
        "{body}\n/// The compiled-in model.\npub fn live_model() -> Network {{\n    {name}()\n}}\n"
    );
    fs::write(&out, code).unwrap();
}
