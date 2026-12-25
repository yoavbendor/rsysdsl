//! SysML that we wrote comes back byte for byte when it is read and written again.
//!
//! The files in `tests/canonical` hold every construct we know of, as we write it. Because the text is
//! also the expected answer, nothing can be lost on the way in and forgotten on the way out.
//! `REGENERATE=1` writes those of `tests/models` again after an intended change: read the difference.
//! `oven.sysml` and `steps.sysml` are written by hand.

use std::collections::BTreeMap;
use std::path::Path;

use sysml_lift::{lift_sysml_units, LiftStats};

fn rewritten(name: &str, text: &str) -> String {
    let units = [(name.to_string(), text.to_string())];
    let report = lift_sysml_units(&units);
    assert_eq!(report.parse_errors, Vec::<String>::new(), "{name}");
    assert_eq!(report.unsupported, [], "{name}");
    sysml_emit::emit_model(&report.model)
}

fn files(dir: &str) -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "sysml"))
        .map(|path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    files
}

fn check(name: &str, text: &str, written: &str) {
    let changed = text.lines().zip(written.lines()).find(|(a, b)| a != b);
    assert!(written == text, "{name} came back different: {changed:?}");
}

#[test]
fn every_construct_comes_back() {
    if std::env::var_os("REGENERATE").is_some() {
        for (name, text) in files("tests/models") {
            let to = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/canonical");
            std::fs::write(to.join(&name), rewritten(&name, &text)).unwrap();
        }
    }
    let files = files("tests/canonical");
    assert!(!files.is_empty());
    for (name, text) in &files {
        check(name, text, &rewritten(name, text));
    }
}

/// What somebody else writes comes out in our way, and nothing of it is left out.
#[test]
fn every_model_is_written_in_our_way() {
    let ours: BTreeMap<_, _> = files("tests/canonical").into_iter().collect();
    for (name, text) in &files("tests/models") {
        check(name, &ours[name], &rewritten(name, text));
    }
}

/// `lift` says how much it has read.
#[test]
fn everything_is_counted() {
    let rare = include_str!("models/rare.sysml");
    let units = [("rare.sysml".to_string(), rare.to_string())];
    let stats = lift_sysml_units(&units).stats;
    let expected = LiftStats {
        files: 1,
        packages: 1,
        imports: 2,
        comments: 5,
        part_defs: 5,
        part_usages: 9,
        attributes: 12,
        port_defs: 1,
        port_usages: 1,
        interface_defs: 1,
        connection_defs: 1,
        connections: 2,
        item_defs: 1,
        enum_defs: 1,
        action_defs: 2,
        perform_actions: 2,
        state_defs: 1,
        transitions: 2,
        requirement_defs: 2,
        requirement_usages: 5,
        satisfy_links: 1,
        verify_links: 2,
        refinements: 1,
        calc_defs: 2,
        analysis_defs: 1,
        analysis_usages: 1,
        portions: 4,
        views: 1,
        unsupported_count: 0,
        rust_dropped_count: 0,
    };
    assert_eq!(stats, expected);
}

/// The models of the golden record, written from Rust.
#[test]
fn every_example_comes_back() {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../golden");
    let mut count = 0;
    for entry in std::fs::read_dir(golden).unwrap() {
        let model = entry.unwrap().path().join("model.sysml");
        if let Ok(text) = std::fs::read_to_string(&model) {
            let name = model.to_str().unwrap();
            // Rust may write more parentheses than a formula needs.
            let plain = |text: &str| text.replace(['(', ')'], "");
            check(name, &plain(&text), &plain(&rewritten(name, &text)));
            count += 1;
        }
    }
    assert!(count > 5, "only {count} models");
}
