//! End-to-end CLI tests for `asysdsl net-*` subcommands.

use std::fs;
use std::process::Command;

const NET_SRC: &str = r#"
net MiniNet {
  duration 1.0 [s]
  seed 3
  gptp grandmaster ecu1 sync_interval 125 [ms]
  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 10.0
  }
  bridge sw1 [p1, p2: 1 Gbps, vlan 10] {
    shared_buffer 64000
    queue_capacity 32000
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> sw1.p1 delay 40 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 40 [ns]
  stream vid: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 6000
    period 50 [ms]
    pattern paced
    deadline 5 [ms]
  }
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline vid max_loss 0.0
}
"#;

#[test]
fn net_cli_full_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let net_path = dir.path().join("mini.net");
    let run_path = dir.path().join("run.jsonl");
    let wasm_path = dir.path().join("mini.wasm");
    let sysml_path = dir.path().join("mini.sysml");
    let html_path = dir.path().join("mini.html");
    fs::write(&net_path, NET_SRC).unwrap();

    let bin = env!("CARGO_BIN_EXE_asysdsl");

    let check = Command::new(bin)
        .args(["net-check", net_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let sim = Command::new(bin)
        .args([
            "net-sim",
            net_path.to_str().unwrap(),
            "--out",
            run_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        sim.status.success(),
        "{}",
        String::from_utf8_lossy(&sim.stdout)
    );
    assert!(run_path.exists());

    let query = Command::new(bin)
        .args([
            "net-query",
            run_path.to_str().unwrap(),
            "MiniNet.cam1.clock.servo.servoState",
            "--at",
            "900ms",
        ])
        .output()
        .unwrap();
    assert!(query.status.success());
    assert!(String::from_utf8_lossy(&query.stdout).contains("locked"));

    let wasm = Command::new(bin)
        .args([
            "net-emit-wasm",
            net_path.to_str().unwrap(),
            "-o",
            wasm_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(wasm.status.success());
    let val = Command::new(bin)
        .args(["validate-wasm", wasm_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        val.status.success(),
        "{}",
        String::from_utf8_lossy(&val.stderr)
    );

    let sysml = Command::new(bin)
        .args([
            "net-emit-sysml",
            net_path.to_str().unwrap(),
            "-o",
            sysml_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(sysml.status.success());
    assert!(fs::read_to_string(&sysml_path)
        .unwrap()
        .contains("SysmlStdNet"));

    let view = Command::new(bin)
        .args([
            "net-view",
            net_path.to_str().unwrap(),
            "-o",
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(view.status.success());
    let html = fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("MiniNet") && html.contains("<svg id=\"topo\""));
}
