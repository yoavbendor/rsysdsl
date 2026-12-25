//! Every command that reads a model takes it in the same way, and never guesses one.

use std::process::{Command, Output};

/// The commands with the options that they need besides the model.
const COMMANDS: [&[&str]; 19] = [
    &["emit"],
    &["product-matrix"],
    &["layer", "--products", "Lamp"],
    &["audit"],
    &["tbd"],
    &["trace-matrix"],
    &["safety-report"],
    &["lint"],
    &["review"],
    &["view", "--json-snapshot"],
    &["reconcile", "--kg", KG],
    &["budget"],
    &["trade-study"],
    &["what-if"],
    &["refute"],
    &["elevate"],
    &["slice", "--aspect", "power"],
    &["blast-radius", "--req", "R-1"],
    &["codependence"],
];
const KG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
const MODEL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lamp.sysml");

fn run(command: &[&str], model: &[&str]) -> Output {
    let tool = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args(command)
        .args(model)
        .output();
    tool.unwrap()
}

#[test]
fn without_a_model_there_is_no_answer() {
    for command in COMMANDS {
        let out = run(command, &[]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{command:?}: {said}");
        assert!(said.contains("--model <EXAMPLE>"), "{command:?}: {said}");
        assert!(out.stdout.is_empty(), "{command:?}");
    }
}

#[test]
fn a_file_that_is_not_there_is_no_answer_either() {
    for command in COMMANDS {
        let out = run(command, &["--files", "no-such.sysml"]);
        assert_eq!(out.status.code(), Some(2), "{command:?}");
        assert!(out.stdout.is_empty(), "{command:?}");
    }
}

#[test]
fn files_come_with_and_without_the_option() {
    for command in COMMANDS.into_iter().filter(|c| c[0] != "reconcile") {
        let (plain, option) = (run(command, &[MODEL]), run(command, &["--files", MODEL]));
        assert!(!plain.stdout.is_empty(), "{command:?}: {plain:?}");
        assert_eq!(plain, option, "{command:?}");
    }
}
