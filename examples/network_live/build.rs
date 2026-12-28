//! Compiles a Rust network model into the crate. `RSYSDSL_LIVE_MODEL` names a `.rs` file with one
//! `pub fn <name>() -> Network` (what `rsysdsl net-import` writes, or a hand-written model that
//! uses only `sysml_net`). A catalog build sets `RSYSDSL_LIVE_MODELS` to a
//! newline-delimited list of those paths in board-selector order.
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=RSYSDSL_LIVE_MODEL");
    println!("cargo:rerun-if-env-changed=RSYSDSL_LIVE_MODELS");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let paths = match env::var_os("RSYSDSL_LIVE_MODELS") {
        Some(list) => {
            let list = PathBuf::from(list);
            println!("cargo:rerun-if-changed={}", list.display());
            fs::read_to_string(&list)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", list.display()))
                .lines()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        }
        None => vec![env::var_os("RSYSDSL_LIVE_MODEL").map_or_else(
            || manifest.join("../../crates/sysml-net/tests/generated/baseline8_import.rs"),
            PathBuf::from,
        )],
    };
    assert!(!paths.is_empty(), "at least one board model is required");
    let count = paths.len();
    let mut modules = String::new();
    let mut arms = String::new();
    for (index, path) in paths.into_iter().enumerate() {
        let (body, name) = read_model(path);
        modules.push_str(&format!("mod board_{index} {{\n{body}\n}}\n"));
        arms.push_str(&format!("{index} => Some(board_{index}::{name}()),\n"));
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("model.rs");
    let code = format!(
        "{modules}\npub const MODEL_COUNT: u32 = {count};\npub fn select_model(board: u32) -> Option<sysml_net::net::Network> {{\n\
         match board {{ {arms} _ => None }}\n}}\n\
         pub fn live_model() -> sysml_net::net::Network {{ select_model(0).expect(\"default model\") }}\n"
    );
    fs::write(&out, code).unwrap();
}

fn read_model(path: PathBuf) -> (String, String) {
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
        // Without the line the page gets a watermark.
        [_] if body.contains("sysml_checks!(") => "checked_network".to_string(),
        [one] => one.trim().to_string(),
        other => panic!(
            "{}: expected one `pub fn <name>() -> Network`, found {}",
            path.display(),
            other.len()
        ),
    };
    (body, name)
}
