//! The model in `docs/MSYSML.md` passes `rsysdsl check` and runs as the guide says.

use std::process::Command;

use serde_json::Value;

fn rsysdsl(args: &[&str]) -> Value {
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../third_party/omg/sysml.library"
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let out = command
        .args(args)
        .env("SYSML_LIBRARY_DIR", library)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn the_model_of_the_guide_works() {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```msysml\n").unwrap();
    let (model, _) = after.split_once("```").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cooler.msysml");
    std::fs::write(&path, model).unwrap();
    let path = path.to_str().unwrap();

    let report = rsysdsl(&["check", path]);
    assert_eq!(report["ok"], true, "{report:#}");
    assert_eq!(report["diagnostics"], serde_json::json!([]));

    let run = rsysdsl(&[
        "run", path, "--steps", "100", "--dt", "0.1", "--event", "1:Start",
    ]);
    let changes: Vec<_> = run["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| &h["mode"])
        .collect();
    assert_eq!(changes, ["Off", "On", "Off"]);
    assert_eq!(run["history"][2]["t"], 6.0);
    let unknown = &run["began_with_0_as_the_model_gives_no_value"];
    assert_eq!(*unknown, serde_json::json!(["Fan::mass"]));
    // 50 K above the air, less by a factor e in 10 s.
    let temp = run["attrs"]["Plate::temp"].as_f64().unwrap();
    assert!(
        (temp - (300.0 + 50.0 / std::f64::consts::E)).abs() < 1e-3,
        "{temp}"
    );
}
