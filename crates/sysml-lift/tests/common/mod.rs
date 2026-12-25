//! Compile and run generated Rust.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Build `main_rs` as a crate named `name` and return what it prints.
pub fn run_generated(name: &str, main_rs: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    let tmp = tempfile::tempdir().expect("create tempdir");
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    let cargo_toml = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"

[dependencies]
sysml-dsl = {{ path = "{root}/crates/sysml-dsl" }}
sysml-ir = {{ path = "{root}/crates/sysml-ir" }}
sysml-emit = {{ path = "{root}/crates/sysml-emit" }}
sysml-analyze = {{ path = "{root}/crates/sysml-analyze" }}
"#,
        root = root.display()
    );
    std::fs::write(tmp.path().join("Cargo.toml"), cargo_toml).unwrap();
    std::fs::write(tmp.path().join("src/main.rs"), main_rs).unwrap();

    // A target directory that is kept makes the next build fast and offline-friendly.
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or(root.join("target"), PathBuf::from);
    let output = Command::new("cargo")
        .args(["run", "--quiet", "--manifest-path"])
        .arg(tmp.path().join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target.join("roundtrip-check"))
        .output()
        .expect("invoke cargo run on lifted Rust DSL");
    let errors = String::from_utf8_lossy(&output.stderr);
    let start: Vec<&str> = main_rs.lines().take(120).collect();
    assert!(
        output.status.success(),
        "Generated Rust DSL failed to compile/run!\nstderr:\n{errors}\n\nGenerated Rust (first 120 lines):\n{}",
        start.join("\n")
    );
    String::from_utf8(output.stdout).expect("valid utf-8")
}
