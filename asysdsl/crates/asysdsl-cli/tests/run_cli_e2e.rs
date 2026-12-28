//! End-to-end CLI tests for `asysdsl run` and `asysdsl net-run` (powered by `wasmi`).

use std::fs;
use std::process::Command;

const MODEL: &str = r#"
pkg RunDemo {
  part Heater {
    attr temp = 300.0 [K]
    attr power = 100.0 [W]
  }
  calc rate(temp: K, power: W) -> K/s (rate_of: Heater::temp) {
    (power * 0.05 [K/(W*s)]) - ((temp - 295.0 [K]) * 0.1 [1/s])
  }
  req Safe "R-01" on Heater {
    attr limit = 380.0 [K]
    attr actual = 300.0 [K] @evidence
    require actual <= limit
  }
}
"#;

const NET: &str = r#"
net RunNet {
  duration 1.0 [s]
  gptp grandmaster ecu1 sync_interval 125 [ms]
  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 10.0
    start_offset 15 [us]
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> ecu1.eth delay 30 [ns]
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
fn cli_run_and_net_run_execute_wasm_in_wasmi_with_fuel() {
    let dir = tempfile::tempdir().unwrap();
    let mp = dir.path().join("demo.msysml");
    let np = dir.path().join("demo.net");
    fs::write(&mp, MODEL).unwrap();
    fs::write(&np, NET).unwrap();

    let bin = env!("CARGO_BIN_EXE_asysdsl");

    let r1 = Command::new(bin)
        .args([
            "run",
            mp.to_str().unwrap(),
            "--steps",
            "50",
            "--dt",
            "0.05",
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(
        r1.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&r1.stdout),
        String::from_utf8_lossy(&r1.stderr)
    );
    let out1 = String::from_utf8_lossy(&r1.stdout);
    assert!(out1.contains("\"runtime\": \"wasmi\""));
    assert!(out1.contains("\"ok\": true"));

    // Tight fuel budget must fail cleanly
    let r_fuel = Command::new(bin)
        .args([
            "run",
            mp.to_str().unwrap(),
            "--steps",
            "50",
            "--fuel",
            "10",
            "--no-stdlib",
        ])
        .output()
        .unwrap();
    assert!(!r_fuel.status.success());

    let r2 = Command::new(bin)
        .args([
            "net-run",
            np.to_str().unwrap(),
            "--ticks",
            "10",
            "--burst",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&r2.stdout),
        String::from_utf8_lossy(&r2.stderr)
    );
    let out2 = String::from_utf8_lossy(&r2.stdout);
    assert!(out2.contains("\"runtime\": \"wasmi\""));
    assert!(out2.contains("\"ok\": true"));
}
