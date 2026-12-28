//! End-to-end CLI tests for `asysdsl` (zero-Rust workflow: check, freeze, emit-wasm, validate-wasm, emit-sysml, view).

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_asysdsl")
}

#[test]
fn cli_full_pipeline_and_frozen_package_lock() {
    let dir = tempfile::tempdir().expect("tempdir");
    let model = dir.path().join("demo.msysml");
    let bad_patch = dir.path().join("tamper.msysml");
    let ok_patch = dir.path().join("design.msysml");
    let wasm = dir.path().join("demo.wasm");
    let layout = dir.path().join("demo.layout.json");
    let sysml = dir.path().join("demo.sysml");
    let html = dir.path().join("demo.html");

    std::fs::write(
        &model,
        r#"
pkg Reqs {
  req MaxPower "R-01" {
    attr limit = 100.0 [W]
    attr actual = 40.0 [W]
    require actual <= limit
  }
}
pkg Design {
  part Unit {
    attr power = 40.0 [W]
  }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &bad_patch,
        "in pkg Reqs { set MaxPower.limit = 500.0 [W] }\n",
    )
    .unwrap();
    std::fs::write(&ok_patch, "in pkg Design { set Unit.power = 60.0 [W] }\n").unwrap();

    // Check + valid patch succeeds
    let out = Command::new(bin())
        .args([
            "check",
            model.to_str().unwrap(),
            "--no-stdlib",
            "--freeze",
            "Reqs",
            "--patch",
            ok_patch.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Check + tampered frozen package patch is refused
    let out = Command::new(bin())
        .args([
            "check",
            model.to_str().unwrap(),
            "--no-stdlib",
            "--freeze",
            "Reqs",
            "--patch",
            bad_patch.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("frozen_package"));

    // emit-wasm + validate-wasm
    let out = Command::new(bin())
        .args([
            "emit-wasm",
            model.to_str().unwrap(),
            "-o",
            wasm.to_str().unwrap(),
            "--layout",
            layout.to_str().unwrap(),
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(bin())
        .args(["validate-wasm", wasm.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // emit-sysml
    let out = Command::new(bin())
        .args([
            "emit-sysml",
            model.to_str().unwrap(),
            "-o",
            sysml.to_str().unwrap(),
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(std::fs::read_to_string(&sysml)
        .unwrap()
        .contains("package Design"));

    // view
    let out = Command::new(bin())
        .args([
            "view",
            model.to_str().unwrap(),
            "-o",
            html.to_str().unwrap(),
            "--title",
            "CLI Demo",
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(std::fs::read_to_string(&html).unwrap().contains("CLI Demo"));
}
