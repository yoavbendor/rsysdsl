//! Guard: the general modeling pipeline must not carry eval-domain content.
//!
//! The eval corpora (Type VII U-boats, Apollo 11/13, OreSat, BIRDS) test whether the pipeline
//! generalizes. If their names, facts or architecture appear in what the modeling agent reads
//! (skill, reference, loop prompt) or in library code, the evals measure recall of our own
//! examples instead. Examples in these paths use an invented product line instead.
//!
//! Scanned: the modeling skill, the modeling loop (`tools/modeling_loop`, its `test_*` files excepted),
//! the small-model tools and the library crates.
//! Not scanned: `docs/`, `examples/`, `tests/fixtures/` (demos, eval material and ground truth)
//! and the table of the CLI's built-in examples, `crates/sysml-cli/src/examples.rs`.

use std::fs;
use std::path::{Path, PathBuf};

const TERMS: &[&str] = &[
    "apollo",
    "u-boat",
    "uboat",
    "type vii",
    "typevii",
    "u-47",
    "u-96",
    "u47",
    "u96",
    "saturn v",
    "oresat",
    "birds-",
    "birds open",
    "torpedo",
    "snorkel",
    "cubesat",
];

const ROOTS: &[&str] = &[
    ".agents/skills/rsysdsl-modeling",
    "tools/small_model_eval",
    "tools/modeling_loop",
    "crates/sysml-core/src",
    "crates/sysml-dsl/src",
    "crates/sysml-emit/src",
    "crates/sysml-analyze/src",
    "crates/sysml-view/src",
    "crates/sysml-ir/src",
    "crates/sysml-macros/src",
    "crates/sysml-std/src",
    "crates/sysml-sim/src",
    "crates/sysml-cli/src",
];

const SKIP: &[&str] = &["crates/sysml-cli/src/examples.rs"];

fn files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for e in fs::read_dir(path).unwrap() {
            files(&e.unwrap().path(), out);
        }
    } else if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("rs" | "md" | "py" | "sh" | "json")
    ) {
        let name = path.file_name().unwrap().to_string_lossy();
        if !name.starts_with("test_") {
            out.push(path.to_path_buf());
        }
    }
}

#[test]
fn pipeline_has_no_eval_domain_terms() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for r in ROOTS {
        files(&repo.join(r), &mut all);
    }
    assert!(all.len() > 20, "guard scanned too few files: {}", all.len());
    let mut hits = Vec::new();
    for f in &all {
        let rel = f
            .strip_prefix(&repo)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if SKIP.contains(&rel.as_str()) {
            continue;
        }
        let text = fs::read_to_string(f).unwrap_or_default();
        for (n, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            for t in TERMS {
                if low.contains(t) {
                    hits.push(format!("{rel}:{}: `{t}`: {}", n + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "eval-domain terms in pipeline files (use a neutral example):\n{}",
        hits.join("\n")
    );
}
