//! Golden CLI tests for `rsysdsl diff`: change sets, summary lines, recall numbers, self-diffs
//! and exit codes. Fixtures live in `tests/fixtures/diff/` (`old.sysml`, `new.sysml`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/diff")
        .join(name)
        .display()
        .to_string()
}

fn diff(args: &[&str]) -> Output {
    Command::new(bin_path())
        .arg("diff")
        .args(args)
        .output()
        .expect("run rsysdsl diff")
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).expect("stdout must be valid JSON")
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("utf-8 stdout")
}

fn pairs(val: &serde_json::Value) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = val["changes"]
        .as_array()
        .expect("changes array")
        .iter()
        .map(|c| {
            (
                c["change"].as_str().unwrap().to_string(),
                c["path"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    v.sort();
    v
}

fn pair(change: &str, path: &str) -> (String, String) {
    (change.to_string(), path.to_string())
}

#[test]
fn diff_json_reports_exact_change_set() {
    let out = diff(&[
        "--format",
        "json",
        &fixture("old.sysml"),
        &fixture("new.sysml"),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let val = json(&out);
    let mut expected = vec![
        pair("added", "DiffDemo::Battery"),
        pair("added", "DiffDemo::Battery::capacity"),
        pair("added", "DiffDemo::Car::battery"),
        pair("added", "DiffDemo::Heatsink"),
        pair("added", "DiffDemo::Heatsink::mass"),
        pair("connection_removed", "DiffDemo::Car::fuelLine"),
        pair("removed", "DiffDemo::Car::fuelPort"),
        pair("removed", "DiffDemo::Cooler"),
        pair("removed", "DiffDemo::Cooler::mass"),
        pair("renamed", "DiffDemo::Bracket"),
        pair("source_changed", "DiffDemo"),
        pair("source_changed", "DiffDemo::Chassis"),
        pair("value_changed", "DiffDemo::Engine::mass"),
    ];
    expected.sort();
    assert_eq!(pairs(&val), expected);
}

#[test]
fn diff_renamed_change_carries_old_and_new_paths_and_value_change_shows_units() {
    let val = json(&diff(&[
        "--format",
        "json",
        &fixture("old.sysml"),
        &fixture("new.sysml"),
    ]));
    let changes = val["changes"].as_array().unwrap();
    let renamed = changes
        .iter()
        .find(|c| c["change"] == "renamed")
        .expect("renamed change");
    assert_eq!(renamed["old"], "DiffDemo::Bracket");
    assert_eq!(renamed["new"], "DiffDemo::MountBracket");
    let value = changes
        .iter()
        .find(|c| c["change"] == "value_changed")
        .expect("value change");
    assert_eq!(value["old"], "5.0 kg");
    assert_eq!(value["new"], "6.0 kg");
}

#[test]
fn diff_summary_line_in_markdown() {
    let out = diff(&["--summary", &fixture("old.sysml"), &fixture("new.sysml")]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out),
        "diff: 5 added, 3 removed, 1 connection_removed, 1 renamed, 1 value_changed, 2 source_changed\n"
    );
}

#[test]
fn diff_summary_in_json_is_per_kind_counts() {
    let val = json(&diff(&[
        "--summary",
        "--format",
        "json",
        &fixture("old.sysml"),
        &fixture("new.sysml"),
    ]));
    assert_eq!(val["added"], 5);
    assert_eq!(val["removed"], 3);
    assert_eq!(val["connection_removed"], 1);
    assert_eq!(val["renamed"], 1);
    assert_eq!(val["value_changed"], 1);
    assert_eq!(val["source_changed"], 2);
    assert_eq!(val.as_object().unwrap().len(), 6);
}

#[test]
fn diff_markdown_table_lists_every_change() {
    let out = diff(&[&fixture("old.sysml"), &fixture("new.sysml")]);
    let text = stdout(&out);
    assert!(text.contains("| change | kind | path | old | new |"));
    assert!(
        text.contains("| value_changed | attribute | DiffDemo::Engine::mass | 5.0 kg | 6.0 kg |")
    );
    assert!(text.contains(
        "| renamed | part_def | DiffDemo::Bracket | DiffDemo::Bracket | DiffDemo::MountBracket |"
    ));
}

#[test]
fn diff_recall_numbers_match_the_fixture() {
    let out = diff(&[
        "--against",
        &fixture("old.sysml"),
        "--format",
        "json",
        &fixture("new.sysml"),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let val = json(&out);
    let cats = val["categories"].as_array().unwrap();
    let find = |name: &str| {
        cats.iter()
            .find(|c| c["category"] == name)
            .unwrap_or_else(|| panic!("category {name}"))
            .clone()
    };
    let parts = find("parts");
    assert_eq!(
        (parts["reference"].as_u64(), parts["matched"].as_u64()),
        (Some(9), Some(7))
    );
    assert_eq!(parts["recall_pct"], 77.78);
    assert_eq!(
        parts["missing"],
        serde_json::json!(["DiffDemo::Bracket", "DiffDemo::Cooler"])
    );
    let ports = find("ports");
    assert_eq!(
        (ports["reference"].as_u64(), ports["matched"].as_u64()),
        (Some(3), Some(2))
    );
    assert_eq!(ports["recall_pct"], 66.67);
    let conns = find("connections");
    assert_eq!(
        (conns["reference"].as_u64(), conns["matched"].as_u64()),
        (Some(1), Some(0))
    );
    let attrs = find("attributes");
    assert_eq!(
        (attrs["reference"].as_u64(), attrs["matched"].as_u64()),
        (Some(6), Some(6))
    );
    let reqs = find("requirements");
    assert_eq!(
        (reqs["reference"].as_u64(), reqs["matched"].as_u64()),
        (Some(2), Some(2))
    );
    assert_eq!(val["value_matches"], 4);
    assert_eq!(val["value_total"], 6);
    assert_eq!(val["overall_pct"], 80.95);
}

#[test]
fn diff_recall_summary_line() {
    let out = diff(&[
        "--against",
        &fixture("old.sysml"),
        "--summary",
        &fixture("new.sysml"),
    ]);
    assert_eq!(
        stdout(&out),
        "recall: overall 80.95% (17 of 21 reference elements)\n"
    );
}

#[test]
fn diff_builtin_against_itself_has_no_changes() {
    let out = diff(&["--format", "json", "builtin:microwave", "builtin:microwave"]);
    assert_eq!(out.status.code(), Some(0));
    let val = json(&out);
    assert!(val["changes"].as_array().unwrap().is_empty());
    assert!(val["summary"].as_object().unwrap().is_empty());
    let text = diff(&["--summary", "builtin:microwave", "builtin:microwave"]);
    assert_eq!(stdout(&text), "diff: no changes\n");
}

#[test]
fn diff_apollo11_against_itself_has_no_changes_and_a_large_listing() {
    let model = apollo11_model::build_apollo11_model();
    assert!(sysml_emit::elements::list_elements(&model).len() > 100);
    let out = diff(&[
        "--summary",
        "builtin:apollo11-model",
        "builtin:apollo11-model",
    ]);
    assert_eq!(stdout(&out), "diff: no changes\n");
    let recall = json(&diff(&[
        "--against",
        "builtin:apollo11-model",
        "--format",
        "json",
        "builtin:apollo11-model",
    ]));
    assert_eq!(recall["overall_pct"], 100.0);
}

#[test]
fn diff_accepts_a_directory_of_sysml_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::copy(fixture("old.sysml"), dir.path().join("old.sysml")).unwrap();
    fs::write(dir.path().join("notes.txt"), "not sysml").unwrap();
    let out = diff(&[
        "--summary",
        dir.path().to_str().unwrap(),
        &fixture("old.sysml"),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "diff: no changes\n");
}

#[test]
fn diff_parse_error_exits_two() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("bad.sysml");
    fs::write(&bad, "package Bad {\n part def X {\n").unwrap();
    let out = diff(&[bad.to_str().unwrap(), &fixture("old.sysml")]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("parse error"));
}

#[test]
fn diff_wrong_argument_count_and_stray_kg_exit_two() {
    let one = diff(&["builtin:microwave"]);
    assert_eq!(one.status.code(), Some(2));
    let kg = diff(&[
        "--kg",
        &fixture("old.sysml"),
        "builtin:microwave",
        "builtin:microwave",
    ]);
    assert_eq!(kg.status.code(), Some(2));
    let unknown = diff(&["builtin:no-such-model", "builtin:microwave"]);
    assert_eq!(unknown.status.code(), Some(2));
}
