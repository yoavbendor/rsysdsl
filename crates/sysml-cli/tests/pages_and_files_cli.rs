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
fn a_simulation_page_shows_the_model_and_its_verdicts() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().to_str().unwrap();
    rsysdsl(&["sim-view", "--model", "dishwasher", "--out", out]);
    let html = std::fs::read_to_string(dir.path().join("dishwasher.html")).unwrap();
    for part in ["<html", "sprayArm", "DW-001"] {
        assert!(html.contains(part), "no `{part}` in the page");
    }
}

/// A correct model holds in every state; a wrong one gives the shortest way to the failure.
#[test]
fn the_model_check_tells_a_good_model_from_a_bad_one() {
    let list = rsysdsl(&["model-check", "--list"]);
    assert!(list.contains("ptp-bmca-nominal"), "{list}");
    let good = rsysdsl(&["model-check", "--check", "ptp-bmca-nominal"]);
    let good: serde_json::Value = serde_json::from_str(&good).unwrap();
    assert_eq!(
        (&good["status"], &good["exhaustive"]),
        (&"pass".into(), &true.into())
    );

    let mut bad = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let bad = bad.args(["model-check", "--check", "ptp-bmca-split-brain"]);
    let bad = bad.output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    let bad: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad["violations"][0]["trace"][1]["action"], "FailoverToGm2");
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
