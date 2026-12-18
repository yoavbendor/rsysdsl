//! `rsysdsl net-import` end to end: the reference prints the checked-in module, and a model that
//! does not parse exits with code 1.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

/// The workspace root, where the paths of the regenerate command are relative to.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn net_import(root: &Path, files: &[&Path]) -> Output {
    Command::new(bin_path())
        .arg("net-import")
        .args(files)
        .current_dir(root)
        .output()
        .expect("run rsysdsl net-import")
}

#[test]
fn prints_the_checked_in_reference_module() {
    let root = workspace_root();
    let out = net_import(
        &root,
        &[Path::new("crates/sysml-net/sysml/NetSensorsRef.sysml")],
    );
    assert!(
        out.status.success(),
        "exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let golden =
        fs::read_to_string(root.join("crates/sysml-net/tests/generated/baseline8_import.rs"))
            .expect("read the checked-in module");
    let stdout = String::from_utf8(out.stdout).expect("utf-8 output");
    assert!(
        stdout == golden,
        "net-import output differs from tests/generated/baseline8_import.rs; regenerate it with \
         `cargo run -q -p sysml-cli -- net-import crates/sysml-net/sysml/NetSensorsRef.sysml -o crates/sysml-net/tests/generated/baseline8_import.rs`"
    );
}

#[test]
fn a_model_that_does_not_parse_exits_1() {
    let dir = tempfile::tempdir().expect("scratch directory");
    let bad = dir.path().join("bad.sysml");
    fs::write(&bad, "package Bad {\n  part x : Missing {\n").expect("write the bad model");
    let out = net_import(&workspace_root(), &[bad.as_path()]);
    assert_eq!(out.status.code(), Some(1), "exit code");
    assert!(out.stdout.is_empty(), "no module for a bad model");
    assert!(
        String::from_utf8_lossy(&out.stderr).starts_with("error: "),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
