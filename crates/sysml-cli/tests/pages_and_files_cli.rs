//! The commands that write a page, a network or Rust source, started as a user starts them.

use std::path::Path;
use std::process::Command;

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn rsysdsl(args: &[&str]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let out = command.current_dir(root()).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}\n{err}");
    String::from_utf8(out.stdout).unwrap()
}

/// `net-config` | `net-sim` | `net-view`: a generated network runs and is drawn.
#[test]
fn a_generated_network_runs_and_is_drawn() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let (model, run, page) = (path("net.sysml"), path("run"), path("run.html"));
    let size = ["--sensors", "8", "--switches", "2", "--duration", "0.5"];
    let mut args = vec!["net-config", "--warmup", "0.1", "-o", &model];
    args.extend(size);
    rsysdsl(&args);
    rsysdsl(&["net-sim", &model, "--out", &run]);
    rsysdsl(&["net-view", &run, "-o", &page]);
    let html = std::fs::read_to_string(&page).unwrap();
    for name in ["sw1", "sw2", "ecu1"] {
        assert!(html.contains(name), "no `{name}` in the page");
    }
}

#[test]
fn lift_writes_rust_source() {
    let file = "tests/fixtures/apollo-11-sysml-v2/CoSMA/CoSMAPackage.sysml";
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("cosma.rs");
    rsysdsl(&["lift", file, "-o", out.to_str().unwrap()]);
    let rust = std::fs::read_to_string(out).unwrap();
    assert!(rust.contains("#[sysml::package"), "{rust}");
}
