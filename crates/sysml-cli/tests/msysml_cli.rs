//! End-to-end tests for unified `.msysml` support in `rsysdsl` (`check`, `run`, `paint`, `view`,
//! `audit`, `tbd`, and frozen-package patch rejection).

use std::path::PathBuf;
use std::process::Command;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

fn cooler_msysml() -> &'static str {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```msysml\n").unwrap();
    let (model, _) = after.split_once("```").unwrap();
    model
}

#[test]
fn cli_check_run_paint_view_audit_and_tbd_on_msysml() {
    let dir = tempfile::tempdir().unwrap();
    let model_path = dir.path().join("cooler.msysml");
    std::fs::write(&model_path, cooler_msysml()).unwrap();

    // `check`
    let out = Command::new(bin_path())
        .args(["check", model_path.to_str().unwrap()])
        .output()
        .expect("run rsysdsl check");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let check_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(check_json["ok"], true);

    // `run` with --event and --emit-wasm
    let wasm_path = dir.path().join("cooler.wasm");
    let out = Command::new(bin_path())
        .args([
            "run",
            model_path.to_str().unwrap(),
            "--steps",
            "100",
            "--dt",
            "0.1",
            "--event",
            "1:Start",
            "--emit-wasm",
            wasm_path.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let run_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(run_json["ok"], true);
    assert_eq!(run_json["runtime"], "wasmi");
    assert!(wasm_path.is_file());
    let history = run_json["history"].as_array().unwrap();
    assert!(history.iter().any(|h| h["mode"] == "On"));
    assert!(history.iter().any(|h| h["mode"] == "Off" && h["t"] == 6.0));

    // `paint`
    let paint_path = dir.path().join("cooler.paint.html");
    let out = Command::new(bin_path())
        .args([
            "paint",
            model_path.to_str().unwrap(),
            "-o",
            paint_path.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl paint");
    assert_eq!(out.status.code(), Some(0));
    let html = std::fs::read_to_string(&paint_path).unwrap();
    assert!(html.contains("Cooler"));
    assert!(html.contains("wasm") || html.contains("WASM"));

    // `view` drops added library packages and renders user packages only
    let view_path = dir.path().join("cooler.html");
    let out = Command::new(bin_path())
        .args([
            "view",
            model_path.to_str().unwrap(),
            "-o",
            view_path.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl view");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let view_html = std::fs::read_to_string(&view_path).unwrap();
    assert!(view_html.contains("Cooler"));
    assert!(!view_html.contains("library package SysmlStd"));

    // `audit`
    let out = Command::new(bin_path())
        .args(["audit", model_path.to_str().unwrap()])
        .output()
        .expect("run rsysdsl audit");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // `tbd` finds the TBD mass attribute in Fan
    let out = Command::new(bin_path())
        .args(["tbd", model_path.to_str().unwrap()])
        .output()
        .expect("run rsysdsl tbd");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("not in the sheet"));
}

#[test]
fn cli_check_freeze_rejects_patch_on_frozen_package() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.msysml");
    let patch = dir.path().join("patch.msysml");
    std::fs::write(&base, cooler_msysml()).unwrap();
    std::fs::write(
        &patch,
        "pkg Cooler {\n  req PowerLimit \"PWR-001\" @rationale(\"changed\") {\n    attr total = 0.0 [W]\n    attr limit = 999.0 [W]\n    require total <= limit\n  }\n}\n",
    )
    .unwrap();
    let out = Command::new(bin_path())
        .args([
            "check",
            base.to_str().unwrap(),
            "--freeze",
            "Cooler",
            "--patch",
            patch.to_str().unwrap(),
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl check --freeze");
    assert_eq!(out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["stage_reached"], "freeze");
    assert!(json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "frozen_package"));
}

#[test]
fn cli_run_reports_transient_limit_breach_in_missed_first_at_s() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("heater.msysml");
    std::fs::write(
        &model,
        r#"
pkg HeaterSys {
  item Pulse {}
  part Boiler {
    attr temp = 300.0 [K]
    attr power = 100.0 [W]
    attr cap = 10.0 [J/K]
    exhibit Cycle
  }
  action Cool(b: &mut Boiler) { b.power = -100.0 }
  state Cycle on Boiler {
    initial Hot
    mode Hot
    mode Cold entry: Cool
    on Pulse from Hot -> Cold
  }
  calc dtemp(power: W, cap: J/K) -> K/s (rate_of: Boiler::temp) {
    power / cap
  }
  req StayCool "TMP-001" @rationale("limit below peak") {
    attr temp = 0.0 [K]
    attr limit = 305.0 [K]
    require temp <= limit
  }
  part System {
    part boiler : Boiler
    satisfy StayCool id: "TMP-001" by boiler (bind temp = boiler.temp)
  }
}
"#,
    )
    .unwrap();
    let out = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "20",
            "--dt",
            "0.1",
            "--event",
            "1:Pulse",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run transient breach");
    assert_eq!(out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["missed_first_at_s"]["StayCool"], 0.6);
}

#[test]
fn cli_run_supports_parameterized_events_and_multi_instance_states() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("dual.msysml");
    std::fs::write(
        &model,
        include_str!("../../sysml-micro/tests/fixtures/dual_pumps.msysml"),
    )
    .unwrap();
    let out = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "5",
            "--dt",
            "0.1",
            "--set",
            "Station::right::rated=200",
            "--event",
            "0.1:Start(level=0.9)",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run dual");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let states = json["states"].as_object().unwrap();
    assert_eq!(states.len(), 2, "states: {states:?}");
    assert!(states.values().all(|v| v == "On"), "states: {states:?}");
    assert_eq!(json["attrs"]["Station::left::power"], 100.0);
    assert_eq!(json["attrs"]["Station::right::power"], 200.0);
}

#[test]
fn cli_paint_and_view_support_rust_crate_and_match_msysml_and_bfs() {
    let dir = tempfile::tempdir().unwrap();
    let starter =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/starter_model");
    let crate_paint = dir.path().join("starter.paint.html");
    let out = Command::new(bin_path())
        .args([
            "paint",
            starter.to_str().unwrap(),
            "-o",
            crate_paint.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl paint on Rust crate");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let paint_html = std::fs::read_to_string(&crate_paint).expect("read starter paint html");
    assert!(paint_html.contains("const PAYLOAD ="));

    let msysml_src = r#"
pkg TwinViewPkg {
  item CmdStart { attr flow_ratio = 1.0 [1] }
  item CmdStop {}
  part Controller { attr active = 1.0 [1] }
  part Pump { attr power = 0.0 [W]; exhibit PumpMode }
  part Tank { attr temp = 310.0 [K] }
  part ThermalLoop {
    part controller : Controller
    part left : Pump
    part right : Pump
    part tank : Tank
    satisfy PowerBudget id: "PWR-001" by left (bind total = left.power)
    satisfy TempSafety id: "TMP-001" by tank (bind actual = tank.temp)
  }
  state PumpMode on Pump {
    initial Idle
    mode Idle
    mode Running
    on CmdStart from Idle -> Running when event.flow_ratio > 0.2
    on CmdStop from Running -> Idle
  }
  req PowerBudget "PWR-001" @rationale("limit") { attr total = 0.0 [W]; attr limit = 300.0 [W]; require total <= limit }
  req TempSafety "TMP-001" @rationale("limit") { attr actual = 0.0 [K]; attr limit = 350.0 [K]; require actual <= limit }
}
"#;
    let sysml_src = r#"
package TwinViewPkg {
  private import ScalarValues::*;
  private import SI::*;
  item def CmdStart { attribute flowRatio : Real default 1.0; }
  item def CmdStop {}
  part def Controller { attribute active : Real default 1.0; }
  part def Pump { attribute power : Real default 0.0 [W]; exhibit state mode : PumpMode; }
  part def Tank { attribute temp : Real default 310.0 [K]; }
  state def PumpMode {
    ref part target : Pump;
    entry; then idle;
    state idle {}
    state running {}
    transition first idle accept payload : CmdStart if payload.flowRatio > 0.2 then running;
    transition first running accept CmdStop then idle;
  }
  requirement def <'PWR-001'> PowerBudget { attribute total : Real; attribute limit : Real default 300.0 [W]; require constraint { total <= limit } }
  requirement def <'TMP-001'> TempSafety { attribute actual : Real; attribute limit : Real default 350.0 [K]; require constraint { actual <= limit } }
  part def ThermalLoop {
    part controller : Controller;
    part left : Pump;
    part right : Pump;
    part tank : Tank;
    satisfy requirement : PowerBudget { attribute :>> total = left.power; }
    satisfy requirement : TempSafety { attribute :>> actual = tank.temp; }
  }
}
"#;
    let mp = dir.path().join("twin.msysml");
    let sp = dir.path().join("twin.sysml");
    let mv = dir.path().join("twin_msysml.html");
    let sv = dir.path().join("twin_sysml.html");
    std::fs::write(&mp, msysml_src).unwrap();
    std::fs::write(&sp, sysml_src).unwrap();

    for (src, dst) in [(&mp, &mv), (&sp, &sv)] {
        let vo = Command::new(bin_path())
            .args(["view", src.to_str().unwrap(), "-o", dst.to_str().unwrap()])
            .output()
            .expect("run rsysdsl view");
        assert_eq!(
            vo.status.code(),
            Some(0),
            "view failed on {}: {}",
            src.display(),
            String::from_utf8_lossy(&vo.stderr)
        );
        let html = std::fs::read_to_string(dst).unwrap();
        for needle in [
            "ThermalLoop",
            "Controller",
            "Pump",
            "Tank",
            "PWR-001",
            "TMP-001",
        ] {
            assert!(
                html.contains(needle),
                "{} missing `{needle}`",
                dst.display()
            );
        }
    }

    let mut session = sysml_micro::MicroSession::new();
    assert!(session.apply_patch(msysml_src, false).ok);
    let lifted = sysml_lift::lift_sysml_units(&[("twin.sysml".into(), sysml_src.into())]);
    assert!(lifted.parse_errors.is_empty());
    let mb = sysml_sim::bfs::check_ir_state_machines(&session.model());
    let sb = sysml_sim::bfs::check_ir_state_machines(&lifted.model);
    assert_eq!(mb.len(), 1);
    assert_eq!(sb.len(), 1);
    assert_eq!(mb[0].declared_states, sb[0].declared_states);
    assert_eq!(mb[0].reachable_states, sb[0].reachable_states);
    assert!(mb[0].unreachable_states.is_empty());
    assert!(sb[0].unreachable_states.is_empty());
    assert!(mb[0].non_safe_sink_states.is_empty());
    assert!(sb[0].non_safe_sink_states.is_empty());
}
