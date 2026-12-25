//! SysML that we wrote comes back byte for byte when it is read and written again.
//!
//! The files in `tests/canonical` hold every construct we know of, as we write it. Because the text is
//! also the expected answer, nothing can be lost on the way in and forgotten on the way out.
//! `REGENERATE=1` writes those of `tests/models` again after an intended change: read the difference.
//! `oven.sysml` and `steps.sysml` are written by hand.

use std::path::Path;

use sysml_lift::lift_sysml_units;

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
