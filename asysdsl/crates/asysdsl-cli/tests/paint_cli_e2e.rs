//! End-to-end CLI tests for `asysdsl paint` and `asysdsl net-paint`.

use std::fs;
use std::process::Command;

const MODEL: &str = r#"
pkg Demo {
  part Heater {
    attr temp = 300.0 [K]
    attr power = 80.0 [W]
  }
  state Mode on Heater {
    initial Off
    mode Off
    mode On
    on Start from Off -> On
  }
}
"#;

const CSS: &str = r#"
part Heater[state="On"] {
  --accent: #22c55e;
  border-color: #22c55e;
}
"#;

const NET: &str = r#"
net Mini {
  duration 1.0 [s]
  gptp grandmaster ecu1 sync_interval 125 [ms]
  sensor cam1 [eth: 100 Mbps, vlan 10]
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> ecu1.eth delay 20 [ns]
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
}
"#;

#[test]
fn paint_cli_emits_self_painting_html_for_models_and_networks() {
    let dir = tempfile::tempdir().unwrap();
    let mp = dir.path().join("demo.msysml");
    let cp = dir.path().join("demo.css");
    let np = dir.path().join("mini.net");
    let mout = dir.path().join("demo.html");
    let nout = dir.path().join("mini.html");
    fs::write(&mp, MODEL).unwrap();
    fs::write(&cp, CSS).unwrap();
    fs::write(&np, NET).unwrap();

    let bin = env!("CARGO_BIN_EXE_asysdsl");
    let r1 = Command::new(bin)
        .args([
            "paint",
            mp.to_str().unwrap(),
            "-o",
            mout.to_str().unwrap(),
            "--css",
            cp.to_str().unwrap(),
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "{}",
        String::from_utf8_lossy(&r1.stderr)
    );
    let html1 = fs::read_to_string(&mout).unwrap();
    assert!(
        html1.contains("Heater")
            && html1.contains("instantiateWasmVm")
            && html1.contains("#22c55e")
    );

    let r2 = Command::new(bin)
        .args([
            "net-paint",
            np.to_str().unwrap(),
            "-o",
            nout.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "{}",
        String::from_utf8_lossy(&r2.stderr)
    );
    let html2 = fs::read_to_string(&nout).unwrap();
    assert!(html2.contains("cam1") && html2.contains("step_sync"));
}
