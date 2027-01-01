//! End-to-end tests for unified `.msysml` support in `rsysdsl` (`check`, `run`, `paint`, `view`,
//! `audit`, `tbd`, and frozen-package patch rejection).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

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

#[test]
fn cli_diagnostics_report_accurate_locations_and_fixes_for_msysml_and_rust() {
    let dir = tempfile::tempdir().unwrap();
    let msysml_src = "\
pkg DiagPkg {
  item Start {}
  part Pump { exhibit PumpMode }
  state PumpMode on Pump {
    initial Idle
    mode Idle
    mode Running
    mode Orphan
    on Start from Idle -> Running
  }
}
";
    let mp = dir.path().join("diag.msysml");
    std::fs::write(&mp, msysml_src).unwrap();
    let out = Command::new(bin_path())
        .args(["check", mp.to_str().unwrap(), "--no-stdlib"])
        .output()
        .expect("run rsysdsl check on msysml");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let fsm = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "FSM-UNREACHABLE")
        .unwrap_or_else(|| panic!("expected FSM-UNREACHABLE in {json:#}"));
    assert_eq!(fsm["file"], mp.to_str().unwrap());
    assert_eq!(fsm["line"], 8, "expected line 8 for `mode Orphan`: {fsm:#}");
    let fix = fsm["fix"].as_str().unwrap_or("");
    assert!(
        fix.contains("add a transition") && !fix.contains("#[sysml::transition]"),
        "expected .msysml-native fix, got: {fix}"
    );

    // Rust crate check: use a fake `CARGO` script (like `check_line_cli.rs`) so CI does not
    // invoke `rustup` or re-compile crates concurrently, while still exercising lift -> audit ->
    // lint -> BFS -> `locate::attach_rust_locations`.
    let rust_dir = dir.path().join("rust_diag");
    std::fs::create_dir_all(rust_dir.join("src/bin")).unwrap();
    std::fs::write(
        rust_dir.join("Cargo.toml"),
        "[package]\nname = \"rust-diag\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        rust_dir.join("src/lib.rs"),
        r#"use sysml_dsl::prelude::*;

#[sysml::package(name = "RustDiagPkg")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod rust_diag_pkg {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Go {}

    #[sysml::part]
    #[sysml::exhibit(name = "mode", state = LampMode)]
    #[derive(Debug, Clone, Copy)]
    pub struct Lamp {}

    #[sysml::state(subject = Lamp)]
    pub enum LampMode {
        #[sysml::initial]
        #[sysml::transition(on = Go, to = On)]
        Off,
        On,
        Orphan,
    }
}

pub fn build_model() -> Model {
    Model::new(vec![rust_diag_pkg::sysml_package()])
}

sysml_emit::sysml_checks!(build_model);
"#,
    )
    .unwrap();
    std::fs::write(
        rust_dir.join("src/bin/emit.rs"),
        "fn main() -> std::process::ExitCode {\n    rust_diag::emit_sysml()\n}\n",
    )
    .unwrap();
    std::fs::write(
        rust_dir.join("rust_diag.sysml"),
        "package RustDiagPkg {\n\
           private import ScalarValues::*;\n\
           private import SI::*;\n\
           item def Go {}\n\
           state def LampMode {\n\
             ref part target : Lamp;\n\
             entry; then off;\n\
             state off {}\n\
             state on {}\n\
             state orphan {}\n\
             transition first off accept Go then on;\n\
           }\n\
           part def Lamp { exhibit state mode : LampMode; }\n\
         }\n",
    )
    .unwrap();
    let here = rust_dir.display();
    let fake_cargo = rust_dir.join("cargo");
    std::fs::write(
        &fake_cargo,
        format!(
            "#!/bin/sh\n\
             [ \"$1\" = check ] && exit 0\n\
             case \"$*\" in *--allowed*) exit 0;; esac\n\
             while [ \"$1\" != -o ]; do shift; done\n\
             cp {here}/rust_diag.sysml \"$2\"\n"
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let src_text = std::fs::read_to_string(rust_dir.join("src/lib.rs")).unwrap();
    let orphan_line = src_text
        .lines()
        .position(|l| l.trim() == "Orphan,")
        .unwrap() as u64
        + 1;

    // Default run hits `lint` (`unreachable_state`) with exact `src/lib.rs:<orphan_line>`.
    let rout = Command::new(bin_path())
        .args(["check", rust_dir.to_str().unwrap()])
        .env("CARGO", &fake_cargo)
        .output()
        .expect("run rsysdsl check on rust crate");
    let rjson: serde_json::Value = serde_json::from_slice(&rout.stdout).unwrap();
    let rdiags = rjson["diagnostics"].as_array().expect("diagnostics array");
    let rlint = rdiags
        .iter()
        .find(|d| {
            d["message"]
                .as_str()
                .unwrap_or("")
                .contains("[unreachable_state]")
        })
        .unwrap_or_else(|| panic!("expected unreachable_state lint in {rjson:#}"));
    assert!(
        rlint["file"].as_str().unwrap_or("").ends_with("src/lib.rs"),
        "unexpected file: {rlint:#}"
    );
    assert_eq!(rlint["line"].as_u64(), Some(orphan_line), "{rlint:#}");
    assert!(
        rlint["fix"]
            .as_str()
            .unwrap_or("")
            .contains("#[sysml::transition"),
        "expected Rust-native fix, got: {rlint:#}"
    );

    // `--no-lint` hits BFS `FSM-UNREACHABLE` with exact `src/lib.rs:<orphan_line>`.
    let bout = Command::new(bin_path())
        .args(["check", rust_dir.to_str().unwrap(), "--no-lint"])
        .env("CARGO", &fake_cargo)
        .output()
        .expect("run rsysdsl check --no-lint on rust crate");
    let bjson: serde_json::Value = serde_json::from_slice(&bout.stdout).unwrap();
    let bdiags = bjson["diagnostics"].as_array().expect("diagnostics array");
    let rfsm = bdiags
        .iter()
        .find(|d| d["code"] == "FSM-UNREACHABLE")
        .unwrap_or_else(|| panic!("expected FSM-UNREACHABLE in {bjson:#}"));
    assert!(
        rfsm["file"].as_str().unwrap_or("").ends_with("src/lib.rs"),
        "unexpected file: {rfsm:#}"
    );
    assert_eq!(rfsm["line"].as_u64(), Some(orphan_line), "{rfsm:#}");
    assert!(
        !rfsm["fix"].as_str().unwrap_or("").trim().is_empty(),
        "{rfsm:#}"
    );
}

#[test]
fn cli_run_rejects_tbd_in_requirement_and_accepts_snake_and_camel_case() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("tbd_req.msysml");
    std::fs::write(
        &model,
        r#"
pkg TbdPkg {
  item CmdStart { attr flow_ratio = 1.0 [1] }
  part Tank {
    attr temp_k = 300.0 [K]
    attr max_limit = TBD("pending thermal limit") [K]
    exhibit Mode
  }
  state Mode on Tank {
    initial Idle
    mode Idle
    mode Active
    on CmdStart from Idle -> Active when event.flow_ratio > 0.2
  }
  req LimitCheck "LIM-001" @rationale("TBD test") {
    attr actual = 0.0 [K]
    attr limit = 0.0 [K]
    require actual <= limit
  }
  part Sys {
    part tank : Tank
    satisfy LimitCheck id: "LIM-001" by tank (bind actual = tank.temp_k, bind limit = tank.max_limit)
  }
}
"#,
    )
    .unwrap();

    // 1. Without --set, TBD-fed requirement must fail loudly.
    let out = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "5",
            "--dt",
            "0.1",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run with TBD");
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["requirements"]["LimitCheck"], false);
    assert!(json["tbd_required"]["LimitCheck"].is_array(), "{json:#}");
    assert!(json["tbd_fix"].is_string(), "{json:#}");

    // 2. Overriding with camelCase (`maxLimit`) and snake_case event payload succeeds.
    let out_ok = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "5",
            "--dt",
            "0.1",
            "--set",
            "Tank::maxLimit=350",
            "--event",
            "0.1:cmd_start(flowRatio=0.8)",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run with camelCase override");
    assert_eq!(
        out_ok.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_ok.stdout),
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let json_ok: serde_json::Value = serde_json::from_slice(&out_ok.stdout).unwrap();
    assert_eq!(json_ok["ok"], true);
    assert!(json_ok.get("tbd_required").is_none(), "{json_ok:#}");
    assert_eq!(json_ok["requirements"]["LimitCheck"], true);

    // 3. Unknown --set and --event suggest the closest match.
    let bad_set = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "1",
            "--set",
            "max_lim=350",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run with bad --set");
    assert_ne!(bad_set.status.code(), Some(0));
    let bad_set_msg = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_set.stdout),
        String::from_utf8_lossy(&bad_set.stderr)
    );
    assert!(bad_set_msg.contains("did you mean"), "got: {bad_set_msg}");

    let bad_ev = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "2",
            "--dt",
            "0.1",
            "--event",
            "0.1:CmdStrt",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run with bad --event");
    assert_ne!(bad_ev.status.code(), Some(0));
    let bad_ev_msg = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_ev.stdout),
        String::from_utf8_lossy(&bad_ev.stderr)
    );
    // "CmdStrt" has no exact normalized match; test substring hint with "Start".
    let bad_ev2 = Command::new(bin_path())
        .args([
            "run",
            model.to_str().unwrap(),
            "--steps",
            "2",
            "--dt",
            "0.1",
            "--event",
            "0.1:Start",
            "--no-stdlib",
        ])
        .output()
        .expect("run rsysdsl run with substring --event");
    let bad_ev2_msg = format!(
        "{}{}",
        String::from_utf8_lossy(&bad_ev2.stdout),
        String::from_utf8_lossy(&bad_ev2.stderr)
    );
    assert!(
        bad_ev2_msg.contains("did you mean `CmdStart`"),
        "got: {bad_ev2_msg} (bad_ev was: {bad_ev_msg})"
    );
}

const WITH_A_NETWORK: &str = "pkg Lab { part Host { attr mass = 1.0 [kg] } }
net LabNet {
  duration 0.3 s
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] {
    forwarding store_and_forward
  }
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 { bytes 40000; period 33 ms; deadline 10 ms }
  req R_VID: stream_deadline video max_loss 0.0
}
";

/// One file has the parts and their network: each command takes it, and none leaves the network
/// out without a word.
#[test]
fn a_network_beside_the_packages_is_checked_written_and_simulated() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lab.msysml");
    let run = |text: &str, args: &[&str]| {
        std::fs::write(&file, text).unwrap();
        let mut command = Command::new(bin_path());
        let out = command.args(args).arg(&file).output().unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let (ok, checked, _) = run(WITH_A_NETWORK, &["check"]);
    assert!(ok, "{checked}");
    let (ok, sysml, _) = run(WITH_A_NETWORK, &["emit"]);
    assert!(ok && sysml.contains("package Lab {") && sysml.contains("package LabNetModel"));
    let (ok, met, _) = run(WITH_A_NETWORK, &["net-sim", "--strict"]);
    assert!(ok && met.contains("R_VID"), "{met}");

    let dropping = WITH_A_NETWORK.replace("forwarding store_and_forward", "rule all -> drop");
    let (ok, failed, _) = run(&dropping, &["net-sim", "--strict"]);
    assert!(!ok && failed.contains("R_VID"), "{failed}");

    let typo = WITH_A_NETWORK.replace("store_and_forward", "cut_trough");
    let (ok, checked, _) = run(&typo, &["check"]);
    let report: serde_json::Value = serde_json::from_str(&checked).unwrap();
    assert!(!ok);
    assert_eq!(report["diagnostics"][0]["line"], 8, "{checked}");
    assert!(checked.contains("cut_trough"));
    let (ok, _, error) = run(&typo, &["net-sim"]);
    assert!(!ok && error.contains("line 8: "), "{error}");
}

#[test]
fn a_network_alone_is_a_model_too() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("net.msysml");
    let (_, net) = WITH_A_NETWORK.split_once('\n').unwrap();
    std::fs::write(&file, net).unwrap();
    let out = Command::new(bin_path())
        .arg("check")
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// `review --requirements` with `options`: the exit code, stdout and stderr.
fn review_requirements(file: &std::path::Path, options: &[&str]) -> (Option<i32>, String, String) {
    let mut command = Command::new(bin_path());
    command.args(["review", "--requirements"]).arg(file);
    let out = command.args(options).output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn requirements_are_reviewed_without_a_design() {
    let page = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/requirements_desk");
    let (robot, corrected) = (
        page.join("warehouse_robot.msysml"),
        page.join("warehouse_robot_corrected.msysml"),
    );
    let (code, text, _) = review_requirements(&robot, &[]);
    assert_eq!(code, Some(0), "warnings alone are not a failure\n{text}");
    for part in [
        "14 requirement(s), 6 item(s) still to be designed, 9 finding(s).",
        "- line 14: [req_contradiction] `speed >= 1.8 [m/s]` contradicts `SYS-003` in line 11",
        "| `Drive` (TBD) | SYS-003, SYS-004 | `1.8 <= speed <= 1.5 [m/s]`: nothing |",
    ] {
        assert!(text.contains(part), "`{part}` is not in\n{text}");
    }
    assert_eq!(review_requirements(&robot, &["--strict"]).0, Some(1));
    let (code, json, _) = review_requirements(&corrected, &["--strict", "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!((code, &report["ok"]), (Some(0), &true.into()), "{json}");
    assert!(report["model"]
        .as_str()
        .unwrap()
        .contains("abstract part Battery"));
}

#[test]
fn a_review_of_requirements_can_leave_out_a_warning_but_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reqs.msysml");
    let req = "req A \"R-1\" on Door { require width >= 0.9 [m] }";
    std::fs::write(&file, format!("pkg P {{ {req} }}")).unwrap();
    assert_eq!(review_requirements(&file, &["--strict"]).0, Some(1));
    let ignore = ["--strict", "--ignore", "req_without_source,parse_error"];
    assert_eq!(review_requirements(&file, &ignore).0, Some(0));
    std::fs::write(&file, format!("pkg P {{ {req}")).unwrap();
    let (code, text, _) = review_requirements(&file, &ignore);
    assert_eq!(code, Some(1), "{text}");
    let (code, _, error) = review_requirements(&dir.path().join("reqs.sysml"), &[]);
    assert_eq!(code, Some(2), "{error}");
}

/// `rsysdsl check <args>` with `input` on standard input: the exit code and the report.
fn check_stdin(dir: &std::path::Path, args: &[&str], input: &str) -> (i32, String) {
    let mut child = Command::new(bin_path())
        .arg("check")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rsysdsl check");
    // A refused command ends without reading, and the pipe is then closed.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
}

#[test]
fn cli_check_reads_a_model_from_standard_input_and_writes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out) = check_stdin(dir.path(), &["-"], cooler_msysml());
    assert_eq!(code, 0, "{out}");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["crate_dir"], "<stdin>");
    assert!(report["readiness"].is_object(), "{out}");

    let broken = cooler_msysml().replace("part fan : Fan", "part fan : Fann");
    let (code, out) = check_stdin(dir.path(), &["-"], &broken);
    assert_eq!(code, 1, "{out}");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    let first = &report["diagnostics"][0];
    assert_eq!(first["file"], "<stdin>", "{out}");
    assert!(first["fix"].as_str().unwrap().starts_with("fix: "), "{out}");

    let (code, out) = check_stdin(dir.path(), &["-"], "");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("[empty_model]"), "{out}");

    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn cli_check_tries_a_patch_from_standard_input_on_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("cooler.msysml");
    std::fs::write(&base, cooler_msysml()).unwrap();
    let args = ["cooler.msysml", "--patch", "-"];

    let broken = cooler_msysml().replace("part fan : Fan", "part fan : Fann");
    let (code, out) = check_stdin(dir.path(), &args, &broken);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("\"file\": \"<stdin>\"") || out.contains("\"file\":\"<stdin>\""));
    assert_eq!(std::fs::read_to_string(&base).unwrap(), cooler_msysml());

    let frozen = ["cooler.msysml", "--patch", "-", "--freeze", "Cooler"];
    let (code, out) = check_stdin(dir.path(), &frozen, cooler_msysml());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("frozen_package"), "{out}");

    let (code, out) = check_stdin(dir.path(), &["-", "--patch", "-"], "");
    assert_ne!(code, 0);
    assert!(out.contains("`-` can be given once"), "{out}");
}

#[test]
fn cli_explain_says_what_a_code_of_a_finding_means() {
    let run = |args: &[&str]| {
        let out = Command::new(bin_path()).args(args).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.code().unwrap(), String::from_utf8(text).unwrap())
    };
    let dir = tempfile::tempdir().unwrap();
    let (_, out) = check_stdin(dir.path(), &["-"], "pkg P { part A { attr m = 1.0 } }");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    let code = report["diagnostics"][0]["code"].as_str().unwrap();
    assert_eq!(code, "missing_unit", "{out}");

    let (status, out) = run(&["explain", code]);
    assert_eq!(status, 0, "{out}");
    let told: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(told["codes"][0]["code"], "missing_unit");

    let (status, out) = run(&["explain", "--format", "markdown"]);
    assert_eq!(status, 0, "{out}");
    assert!(
        out.contains("## Network") && out.contains("`E001`"),
        "{out}"
    );

    let (status, out) = run(&["explain", "unit"]);
    assert_eq!(status, 2, "{out}");
    assert!(out.contains("did you mean"), "{out}");
}

/// The tool reads the model back from its SysML. The report has to be that of the library, which
/// `sysml-micro/tests/review_report.rs` checks.
#[test]
fn the_review_of_a_msysml_model_is_that_of_the_library_and_speaks_msysml() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sysml-micro/tests/fixtures");
    let file = fixtures.join("review_report.msysml");
    let wanted = std::fs::read_to_string(fixtures.join("review_report.md")).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(bin_path())
            .args(args)
            .arg(&file)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let said = run(&["review", "--maturity", "concept"]);
    let body = |text: &str| text.split_once('\n').unwrap().1.trim_end().to_string();
    assert_eq!(body(&said), body(&wanted));
    let lint = run(&["lint"]);
    assert!(lint.contains("tautological_requirement"), "{lint}");
    assert!(!lint.contains("#[sysml"), "{lint}");
}
