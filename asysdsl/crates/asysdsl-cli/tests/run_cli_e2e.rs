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

const LAMP: &str = r#"
pkg P {
  item Press {}
  part Lamp { attr lit = 0.0 [1]; attr hold = 1.0 [s] }
  action On(l: &mut Lamp) { l.lit = 1.0 }
  action Off(l: &mut Lamp) { l.lit = 0.0 }
  state Light on Lamp {
    initial Dark
    mode Dark
    mode Lit entry: On exit: Off
    on Press from Dark -> Lit
    after 1.0 [s] from Lit -> Dark
  }
}
"#;

fn run_lamp(args: &[&str]) -> (bool, serde_json::Value, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lamp.msysml");
    fs::write(&path, LAMP).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_asysdsl"));
    command.arg("run").arg(&path).arg("--no-stdlib").args(args);
    let out = command.output().unwrap();
    let result = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), result, errors)
}

/// A state machine can be tried from the command line: events go in, and the modes come out.
#[test]
fn run_sends_events_and_tells_the_modes() {
    let (is_ok, result, errors) =
        run_lamp(&["--steps", "30", "--dt", "0.1", "--event", "0.5:Press"]);
    assert!(is_ok, "{errors}");
    assert_eq!(result["states"]["Light"], "Dark");
    let history = serde_json::json!([
        {"t": 0.0, "state": "Light", "mode": "Dark"},
        {"t": 0.5, "state": "Light", "mode": "Lit"},
        {"t": 1.5, "state": "Light", "mode": "Dark"},
    ]);
    assert_eq!(result["history"], history);
}

#[test]
fn run_sets_values_and_names_what_it_does_not_know() {
    let (is_ok, result, _) = run_lamp(&["--set", "Lamp::hold=7.5"]);
    assert!(is_ok);
    assert_eq!(result["attrs"]["Lamp::hold"], 7.5);
    for (args, word) in [
        (["--set", "Lamp::nope=1"], "Lamp::hold"),
        (["--event", "0.1:Nope"], "Press"),
        (["--event", "99:Press"], "after the end"),
        (["--event", "Press"], "usage"),
        (["--steps", "many"], "no number"),
    ] {
        let (is_ok, _, errors) = run_lamp(&args);
        assert!(!is_ok && errors.contains(word), "{args:?}: {errors}");
    }
}
