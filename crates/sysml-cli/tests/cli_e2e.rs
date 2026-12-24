//! End-to-end CLI tests for `rsysdsl` verifying JSON stdout, stderr diagnostics,
//! traceability audit, and clean exit codes (`0` = ok, `1` = failure, `2` = IO/parse error).

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn cli_emit_outputs_valid_json_and_zero_exit() {
    let out = Command::new(bin_path())
        .args(["emit", "--model", "apollo11-model"])
        .output()
        .expect("run rsysdsl emit");
    assert_eq!(out.status.code(), Some(0));
    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("stdout must be valid compact JSON");
    assert_eq!(val["validation_ok"], true);
    assert_eq!(val["validation_errors"], 0);
    assert_eq!(val["packages"], 10);
}

#[test]
fn cli_audit_with_verify_passes_with_zero_findings() {
    let out = Command::new(bin_path())
        .args(["audit", "--model", "apollo11-model", "--verify"])
        .output()
        .expect("run rsysdsl audit");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["validation_ok"], true);
    assert_eq!(val["orphan_requirements"].as_array().unwrap().len(), 0);
    assert_eq!(
        val["unverified_constrained_requirements"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(val["total_calcs"], 3);
}

#[test]
fn cli_verify_nominal_and_fault_exit_codes() {
    let nom = Command::new(bin_path())
        .args(["verify", "--scenario", "nominal"])
        .output()
        .expect("run rsysdsl verify nominal");
    assert_eq!(nom.status.code(), Some(0));
    let nom_json: serde_json::Value = serde_json::from_slice(&nom.stdout).unwrap();
    assert_eq!(nom_json["all_passed"], true);
    assert_eq!(nom_json["passed"], 4);

    let fault = Command::new(bin_path())
        .args(["verify", "--scenario", "fault"])
        .output()
        .expect("run rsysdsl verify fault");
    assert_eq!(fault.status.code(), Some(1));
    let fault_json: serde_json::Value = serde_json::from_slice(&fault.stdout).unwrap();
    assert_eq!(fault_json["all_passed"], false);
    assert!(fault_json["failed"].as_u64().unwrap() >= 2);
}

#[test]
fn cli_verify_scenario_registry_list_all_and_trace() {
    let list = Command::new(bin_path())
        .args(["verify", "--list"])
        .output()
        .expect("run rsysdsl verify --list");
    assert_eq!(list.status.code(), Some(0));
    let list_json: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let entries = list_json.as_array().unwrap();
    assert!(
        entries.iter().all(|s| s["requirement_ids"].is_array()
            && !s["requirement_ids"].as_array().unwrap().is_empty()),
        "every verify --list entry should include non-empty requirement_ids: {list_json}"
    );
    let names: Vec<_> = entries
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"nominal_tranquility_base_landing".to_string()));
    assert!(names.contains(&"fault_dps_throttle_stuck_65pct".to_string()));

    let all = Command::new(bin_path())
        .args(["verify", "--scenario", "all"])
        .output()
        .expect("run rsysdsl verify all");
    assert_eq!(all.status.code(), Some(0));
    let all_json: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    assert_eq!(all_json["ok"], true);
    assert_eq!(all_json["nominal"]["all_passed"], true);
    assert_eq!(all_json["fault_injection"]["all_passed"], false);

    let unknown = Command::new(bin_path())
        .args(["verify", "--scenario", "no_such_scenario"])
        .output()
        .expect("run rsysdsl verify unknown");
    assert_eq!(unknown.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown scenario"));

    let dir = tempfile::tempdir().unwrap();
    let trace_path = dir.path().join("trace.json");
    let traced = Command::new(bin_path())
        .args([
            "verify",
            "--scenario",
            "fault_dps_throttle_stuck_65pct",
            "--trace",
        ])
        .arg(&trace_path)
        .output()
        .expect("run rsysdsl verify --trace");
    assert_eq!(traced.status.code(), Some(1));
    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&trace_path).unwrap()).unwrap();
    assert_eq!(run["scenario"], "fault_dps_throttle_stuck_65pct");
    assert!(run["trace"]["time_s"].as_array().unwrap().len() > 100);
    let dps = run["verdicts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["requirement_id"] == "CLR-R057")
        .unwrap();
    assert_eq!(dps["pass"], false);
    assert_eq!(dps["first_violation_s"], 0.0);
}

#[test]
fn cli_verify_microwave_fault_scenarios_and_trace_matrix() {
    let all = Command::new(bin_path())
        .args(["verify", "--scenario", "all"])
        .output()
        .expect("run rsysdsl verify all");
    assert_eq!(all.status.code(), Some(0));
    let all_json: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    assert_eq!(all_json["microwave_nominal"]["all_passed"], true);
    assert_eq!(all_json["microwave_door_open"]["all_passed"], true);
    assert_eq!(
        all_json["microwave_primary_interlock_welded"]["all_passed"],
        true
    );
    assert_eq!(all_json["microwave_broken_interlock"]["all_passed"], false);

    // Deliberately broken interlock: expected failure, exit 1, MW-004 is the failing requirement.
    let broken = Command::new(bin_path())
        .args(["verify", "--scenario", "mw-broken-interlock"])
        .output()
        .expect("run rsysdsl verify mw-broken-interlock");
    assert_eq!(broken.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&broken.stdout).unwrap();
    let failed: Vec<_> = report["verdicts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["status"] == "fail")
        .map(|v| v["req_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(failed, vec!["MW-004"]);

    let md = Command::new(bin_path())
        .args([
            "trace-matrix",
            "--model",
            "microwave",
            "--verify",
            "--format",
            "markdown",
        ])
        .output()
        .expect("run rsysdsl trace-matrix microwave");
    assert_eq!(md.status.code(), Some(0));
    let md = String::from_utf8(md.stdout).unwrap();
    assert!(
        md.contains("2 verified PASS / 0 FAIL / 2 unverified"),
        "{md}"
    );
    assert!(
        md.contains("microwave_door_open_mid_cook, microwave_door_open_primary_interlock_welded")
    );
}

#[test]
fn cli_roundtrip_check_on_apollo11_slice_passes() {
    let root = workspace_root().join("tests/fixtures/apollo-11-sysml-v2");
    let out = Command::new(bin_path())
        .arg("roundtrip-check")
        .arg(root.join("CoSMA/CoSMAPackage.sysml"))
        .arg(root.join("Logical/LogicalComponentsPackage.sysml"))
        .arg(root.join("Technical/TechnicalPortsPackage.sysml"))
        .arg(root.join("Technical/TechnicalComponentsPackage.sysml"))
        .output()
        .expect("run rsysdsl roundtrip-check");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["validation_ok"], true);
    assert_eq!(val["roundtrip"]["fidelity_ok"], true);
}

#[test]
fn cli_missing_file_returns_exit_code_2() {
    let out = Command::new(bin_path())
        .args(["validate", "/nonexistent/does_not_exist.sysml"])
        .output()
        .expect("run rsysdsl validate missing");
    assert_eq!(out.status.code(), Some(2));
    assert!(!out.stderr.is_empty());
}

#[test]
fn cli_audit_with_stdlib_and_strict_passes_with_zero_warnings() {
    let out = Command::new(bin_path())
        .args([
            "audit",
            "--model",
            "apollo11-model",
            "--verify",
            "--stdlib",
            "--strict",
        ])
        .output()
        .expect("run rsysdsl audit --stdlib --strict");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["stdlib_loaded"], true);
    assert_eq!(val["validation_errors"], 0);
    assert_eq!(val["validation_warnings"], 0);
}

#[test]
fn cli_trace_matrix_json_markdown_csv_and_sysml_files() {
    // 1. JSON with verification verdicts on apollo11-model
    let json_out = Command::new(bin_path())
        .args([
            "trace-matrix",
            "--model",
            "apollo11-model",
            "--verify",
            "--format",
            "json",
        ])
        .output()
        .expect("run rsysdsl trace-matrix json");
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(val["summary"]["total_requirements"], 5);
    assert_eq!(val["summary"]["satisfied_requirements"], 5);
    assert_eq!(val["summary"]["satisfaction_coverage_pct"], 100.0);
    assert_eq!(val["summary"]["verified_pass"], 4);
    assert_eq!(val["summary"]["verified_fail"], 0);
    assert_eq!(val["summary"]["total_calcs"], 3);

    // 2. Markdown table
    let md_out = Command::new(bin_path())
        .args([
            "trace-matrix",
            "--model",
            "apollo11-model",
            "--verify",
            "--format",
            "markdown",
        ])
        .output()
        .expect("run rsysdsl trace-matrix markdown");
    assert_eq!(md_out.status.code(), Some(0));
    let md = String::from_utf8(md_out.stdout).unwrap();
    assert!(md.contains("# ASPICE Bidirectional Traceability Matrix"));
    assert!(md.contains("| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification |"));
    assert!(md.contains("HLR-R002"));
    assert!(md.contains("CLR-R050"));
    assert!(md.contains("CLR-R057"));
    assert!(md.contains("CLR-R058"));

    // 3. RFC-4180 CSV
    let csv_out = Command::new(bin_path())
        .args([
            "trace-matrix",
            "--model",
            "apollo11-model",
            "--verify",
            "--format",
            "csv",
        ])
        .output()
        .expect("run rsysdsl trace-matrix csv");
    assert_eq!(csv_out.status.code(), Some(0));
    let csv = String::from_utf8(csv_out.stdout).unwrap();
    assert!(csv.starts_with(
        "req_id,req_name,package,satisfied_by,allocated_functions,constraints,refines,verification_status,verification_scenario,evidence_source,tbds\n"
    ));
    assert!(csv.contains("CLR-R050"));

    // 4. Directly on real Airbus Apollo 11 .sysml fixture files
    let root = workspace_root().join("tests/fixtures/apollo-11-sysml-v2");
    let files_out = Command::new(bin_path())
        .arg("trace-matrix")
        .arg("--files")
        .arg(root.join("Requirements/TechnicalRequirementsPackage.sysml"))
        .arg(root.join("Technical/SystemSpecificationPackage.sysml"))
        .args(["--format", "json"])
        .output()
        .expect("run rsysdsl trace-matrix --files");
    assert_eq!(
        files_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&files_out.stderr)
    );
    let fval: serde_json::Value = serde_json::from_slice(&files_out.stdout).unwrap();
    assert!(fval["summary"]["total_requirements"].as_u64().unwrap() >= 50);
    assert!(fval["summary"]["satisfied_requirements"].as_u64().unwrap() >= 40);
}

#[test]
fn cli_audit_with_files_stdlib_strict_passes() {
    let dir = tempfile::tempdir().unwrap();
    let emitted_path = dir.path().join("apollo11.sysml");

    let emit_out = Command::new(bin_path())
        .args(["emit", "--model", "apollo11-model", "--raw", "-o"])
        .arg(&emitted_path)
        .output()
        .expect("emit apollo11-model to temp file");
    assert_eq!(emit_out.status.code(), Some(0));

    let audit_out = Command::new(bin_path())
        .arg("audit")
        .arg("--files")
        .arg(&emitted_path)
        .args(["--stdlib", "--strict"])
        .output()
        .expect("run rsysdsl audit --files --stdlib --strict");
    assert_eq!(
        audit_out.status.code(),
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&audit_out.stderr),
        String::from_utf8_lossy(&audit_out.stdout)
    );
    let val: serde_json::Value = serde_json::from_slice(&audit_out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["stdlib_loaded"], true);
    assert_eq!(val["validation_errors"], 0);
    assert_eq!(val["validation_warnings"], 0);
    assert_eq!(val["orphan_requirements"].as_array().unwrap().len(), 0);
}

#[test]
fn cli_safety_report_builtin_and_files_passes() {
    // 1. Built-in embedded-flight-controller JSON report
    let json_out = Command::new(bin_path())
        .args([
            "safety-report",
            "--model",
            "embedded-flight-controller",
            "--format",
            "json",
        ])
        .output()
        .expect("run rsysdsl safety-report json");
    assert_eq!(
        json_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(val["total_safety_goals"], 1);
    assert_eq!(val["total_decompositions"], 1);
    assert_eq!(val["total_fmea_entries"], 2);
    assert_eq!(val["max_rpn"], 60);
    assert_eq!(val["single_point_fault_count"], 0);
    assert_eq!(val["dual_channel_cut_set_count"], 1);

    // 2. Markdown report
    let md_out = Command::new(bin_path())
        .args([
            "safety-report",
            "--model",
            "embedded-flight-controller",
            "--format",
            "markdown",
        ])
        .output()
        .expect("run rsysdsl safety-report markdown");
    assert_eq!(md_out.status.code(), Some(0));
    let md = String::from_utf8(md_out.stdout).unwrap();
    assert!(md.contains("# ISO 26262 Safety, FMEA & Cut-Set Report"));
    assert!(md.contains("SG-001"));
    assert!(md.contains("SpuriousThrottleHigh"));
    assert!(md.contains("dual_channel_decomposed"));

    // 3. Emit to .sysml -> safety-report --files round-trip!
    let dir = tempfile::tempdir().unwrap();
    let emitted = dir.path().join("flight_controller.sysml");
    let emit_out = Command::new(bin_path())
        .args([
            "emit",
            "--model",
            "embedded-flight-controller",
            "--raw",
            "-o",
        ])
        .arg(&emitted)
        .output()
        .expect("emit embedded-flight-controller");
    assert_eq!(emit_out.status.code(), Some(0));

    let files_out = Command::new(bin_path())
        .arg("safety-report")
        .arg("--files")
        .arg(&emitted)
        .args(["--format", "json"])
        .output()
        .expect("run rsysdsl safety-report --files");
    assert_eq!(
        files_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&files_out.stderr)
    );
    let fval: serde_json::Value = serde_json::from_slice(&files_out.stdout).unwrap();
    assert_eq!(fval["total_safety_goals"], 1);
    assert_eq!(fval["total_decompositions"], 1);
    assert_eq!(fval["total_fmea_entries"], 2);
    assert_eq!(fval["max_rpn"], 60);
    assert_eq!(fval["single_point_fault_count"], 0);
    assert_eq!(fval["dual_channel_cut_set_count"], 1);
}

#[test]
fn cli_view_generates_standalone_html_for_files_and_builtin_models() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Built-in embedded-flight-controller with --view state (dark default theme)
    let fc_html_path = dir.path().join("fc.html");
    let fc_out = Command::new(bin_path())
        .args([
            "view",
            "--model",
            "embedded-flight-controller",
            "--view",
            "state",
            "-o",
        ])
        .arg(&fc_html_path)
        .output()
        .expect("run rsysdsl view built-in model");
    assert_eq!(
        fc_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&fc_out.stderr)
    );
    let fc_json: serde_json::Value =
        serde_json::from_slice(&fc_out.stdout).expect("stdout must be valid JSON");
    assert_eq!(fc_json["ok"], true);
    assert_eq!(fc_json["view"], "state");
    assert_eq!(fc_json["theme"], "dark");
    assert!(fc_html_path.exists());
    let fc_html = std::fs::read_to_string(&fc_html_path).unwrap();
    assert!(fc_html.contains("<!DOCTYPE html>"));
    assert!(fc_html.contains("SysMLDiagramRuntime.mount"));
    assert!(fc_html.contains("\"currentView\":\"state\""));
    assert!(fc_html.contains("ControllerMode"));
    assert!(fc_html.contains("data-theme=\"dark\""));

    // 2. Lift a .sysml file and render interconnection (ibd) view in light theme
    let demo_sysml_path = dir.path().join("demo.sysml");
    std::fs::write(
        &demo_sysml_path,
        r#"package ThermalDemo {
    port def TempPort {
        out item t : Real;
    }
    part def Sensor {
        port out_p : TempPort;
    }
    part def Controller {
        port in_p : ~TempPort;
    }
    part def Monitor {
        part s : Sensor;
        part c : Controller;
        connection link connect s.out_p to c.in_p;
    }
}
"#,
    )
    .unwrap();

    let demo_html_path = dir.path().join("demo.html");
    let demo_out = Command::new(bin_path())
        .arg("view")
        .arg(&demo_sysml_path)
        .args(["--view", "interconnection", "--theme", "light", "-o"])
        .arg(&demo_html_path)
        .output()
        .expect("run rsysdsl view on .sysml file");
    assert_eq!(
        demo_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&demo_out.stderr)
    );
    let demo_json: serde_json::Value =
        serde_json::from_slice(&demo_out.stdout).expect("stdout must be valid JSON");
    assert_eq!(demo_json["ok"], true);
    assert_eq!(demo_json["view"], "ibd");
    assert_eq!(demo_json["theme"], "light");
    let demo_html = std::fs::read_to_string(&demo_html_path).unwrap();
    assert!(demo_html.contains("data-theme=\"light\""));
    assert!(demo_html.contains("\"currentView\":\"ibd\""));
    assert!(demo_html.contains("ThermalDemo"));
    assert!(demo_html.contains("s.out_p"));

    // 3. --json-snapshot prints valid ViewerSnapshot JSON with "command": "update"
    let snap_out = Command::new(bin_path())
        .arg("view")
        .arg(&demo_sysml_path)
        .args(["--view", "interconnection", "--json-snapshot"])
        .output()
        .expect("run rsysdsl view --json-snapshot");
    assert_eq!(
        snap_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&snap_out.stderr)
    );
    let snap_json: serde_json::Value =
        serde_json::from_slice(&snap_out.stdout).expect("snapshot must be valid JSON");
    assert_eq!(snap_json["command"], "update");
    assert_eq!(snap_json["currentView"], "ibd");
}

#[test]
fn cli_view_draws_the_files_packages_not_the_library_it_resolves_against() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("uses_std.sysml");
    std::fs::write(
        &path,
        "package UsesStd {\n    private import SysmlStdPower::*;\n    part def Board;\n}\n",
    )
    .unwrap();
    let out = Command::new(bin_path())
        .arg("view")
        .arg(&path)
        .arg("--json-snapshot")
        .output()
        .expect("run rsysdsl view --json-snapshot");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let snap: serde_json::Value = serde_json::from_slice(&out.stdout).expect("snapshot JSON");
    let names: Vec<&str> = snap["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert_eq!(names, ["UsesStd"], "library packages drawn: {names:?}");
}

/// The `const PRODUCT_DIM = [...]` a product-line page embeds, as (product, names to grey out).
fn product_dim_of(html: &str) -> Option<Vec<(String, Vec<String>)>> {
    let start = html.find("const PRODUCT_DIM = ")? + "const PRODUCT_DIM = ".len();
    let end = start + html[start..].find(";\n")?;
    let sets: serde_json::Value =
        serde_json::from_str(&html[start..end]).expect("PRODUCT_DIM JSON");
    Some(
        sets.as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let dim = s["dim"].as_array().unwrap().iter();
                let dim = dim.map(|d| d.as_str().unwrap().to_string()).collect();
                (s["product"].as_str().unwrap().to_string(), dim)
            })
            .collect(),
    )
}

#[test]
fn cli_view_greys_out_what_the_picked_product_does_not_use() {
    let dir = tempfile::tempdir().unwrap();
    let html_path = dir.path().join("line.html");
    let out = Command::new(bin_path())
        .args(["view", "--model", "power-tools-line", "-o"])
        .arg(&html_path)
        .output()
        .expect("run rsysdsl view");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(
        html.contains("id = 'rsysdsl-products'"),
        "no product buttons"
    );
    let sets = product_dim_of(&html).expect("a product line embeds PRODUCT_DIM");
    let products: Vec<&str> = sets.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        products,
        ["Drill", "HammerDrill", "ImpactDriver", "CircularSaw"]
    );
    for (product, dim) in &sets {
        for other in &products {
            assert_eq!(
                dim.contains(&other.to_string()),
                other != product,
                "{product} vs {other}: {dim:?}"
            );
        }
        for shared in ["CordlessPlatform", "BatteryPack", "BrushlessMotor"] {
            assert!(
                !dim.contains(&shared.to_string()),
                "{product} greys out shared {shared}"
            );
        }
    }
    let drill = &sets[0].1;
    for not_in_drill in [
        "Hammer",
        "HammerClutch",
        "Impact",
        "Cutting",
        "BatteryPack5Ah",
    ] {
        assert!(
            drill.contains(&not_in_drill.to_string()),
            "Drill keeps {not_in_drill}: {drill:?}"
        );
    }
    assert!(
        !drill.contains(&"Drilling".to_string()),
        "Drill greys out its own feature"
    );

    // A model without products gets neither the buttons nor the sets.
    let plain_path = dir.path().join("plain.html");
    let out = Command::new(bin_path())
        .args(["view", "--model", "microwave", "-o"])
        .arg(&plain_path)
        .output()
        .expect("run rsysdsl view");
    assert_eq!(out.status.code(), Some(0));
    let plain = std::fs::read_to_string(&plain_path).unwrap();
    assert!(product_dim_of(&plain).is_none() && !plain.contains("rsysdsl-products"));
}

/// A line whose spraying module performs an action and has a state machine: a product
/// without the module greys out the module's behaviour too, and keeps the shared one.
const MOWER_LINE: &str = r#"package MowerModules {
    item def Go {
        attribute on : ScalarValues::Real;
    }
    action def Spray {
        first start;
        then action openValve;
        then action closeValve;
        then done;
    }
    action def Cut {
        first start;
        then action spinUp;
        then done;
    }
    state def SprayMode {
        ref part target : Sprayer;
        entry;
        then idle;
        state idle;
        state spraying;
        transition first idle accept payload : Go if payload.on > 0.5 then spraying;
        transition first spraying accept payload : Go if payload.on <= 0.5 then idle;
    }
    part def Blade {
        @SysmlStdProductLine::PlElement { role = "module"; }
        perform action cut : Cut;
    }
    part def Sprayer {
        @SysmlStdProductLine::PlElement { role = "module"; }
        perform action spray : Spray;
    }
}
package MowerCore {
    private import MowerModules::*;
    abstract part def MowerCore {
        @SysmlStdProductLine::PlElement { role = "core"; }
        part blade : Blade;
    }
}
package MowerFeatures {
    private import MowerModules::*;
    private import MowerCore::*;
    abstract part def Spraying :> MowerCore {
        @SysmlStdProductLine::PlElement { role = "feature"; }
        part sprayer : Sprayer;
    }
}
package MowerProducts {
    private import MowerCore::*;
    private import MowerFeatures::*;
    part def BasicMower :> MowerCore {
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
    part def ProMower :> MowerCore, Spraying {
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
}
"#;

#[test]
fn cli_view_greys_out_the_behaviour_of_modules_a_product_does_not_use() {
    let dir = tempfile::tempdir().unwrap();
    let model = dir.path().join("line.sysml");
    std::fs::write(&model, MOWER_LINE).unwrap();
    let html_path = dir.path().join("line.html");
    let out = Command::new(bin_path())
        .arg("view")
        .arg(&model)
        .arg("-o")
        .arg(&html_path)
        .output()
        .expect("run rsysdsl view");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let html = std::fs::read_to_string(&html_path).unwrap();
    let sets = product_dim_of(&html).expect("a product line embeds PRODUCT_DIM");
    let basic = &sets.iter().find(|(p, _)| p == "BasicMower").unwrap().1;
    // the module, its action with its steps, its state machine with its states
    for name in [
        "Sprayer",
        "Spray",
        "openValve",
        "closeValve",
        "SprayMode",
        "idle",
        "spraying",
    ] {
        assert!(
            basic.contains(&name.to_string()),
            "BasicMower keeps {name}: {basic:?}"
        );
    }
    // the shared blade's behaviour stays
    for name in ["Blade", "Cut", "spinUp"] {
        assert!(
            !basic.contains(&name.to_string()),
            "BasicMower greys out {name}"
        );
    }
    let pro = &sets.iter().find(|(p, _)| p == "ProMower").unwrap().1;
    assert_eq!(pro, &["BasicMower".to_string()]);
}

#[test]
fn cli_lint_reports_metrics_and_smells() {
    // 1. Built-in embedded-flight-controller exits 0 and emits valid JSON with summary.total_parts > 0
    let fc_out = Command::new(bin_path())
        .args(["lint", "--model", "embedded-flight-controller"])
        .output()
        .expect("run rsysdsl lint on embedded-flight-controller");
    assert_eq!(
        fc_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&fc_out.stderr)
    );
    let fc_json: serde_json::Value =
        serde_json::from_slice(&fc_out.stdout).expect("stdout must be valid JSON");
    assert!(
        fc_json["summary"]["total_parts"].as_u64().unwrap_or(0) > 0,
        "expected summary.total_parts > 0, got {}",
        fc_json["summary"]["total_parts"]
    );

    // 2. Duplicate unspecialized parts sharing 3 features trigger duplicate_part_shape and exit 1 under --strict
    let dir = tempfile::tempdir().unwrap();
    let smell_path = dir.path().join("smells.sysml");
    std::fs::write(
        &smell_path,
        r#"package LintSmellDemo {
    port def PowerPort;
    part def TempSensor {
        attribute sampleRate : Real = 100.0;
        attribute mass : Real = 0.05;
        port powerIn : PowerPort;
    }
    part def PressSensor {
        attribute sampleRate : Real = 50.0;
        attribute mass : Real = 0.06;
        port powerIn : PowerPort;
    }
}
"#,
    )
    .unwrap();

    let strict_out = Command::new(bin_path())
        .arg("lint")
        .arg("--files")
        .arg(&smell_path)
        .arg("--strict")
        .output()
        .expect("run rsysdsl lint --files --strict");
    assert_eq!(
        strict_out.status.code(),
        Some(1),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&strict_out.stdout),
        String::from_utf8_lossy(&strict_out.stderr)
    );
    let stdout_str = String::from_utf8(strict_out.stdout).unwrap();
    assert!(
        stdout_str.contains("duplicate_part_shape"),
        "expected duplicate_part_shape in stdout, got: {stdout_str}"
    );
    let smell_json: serde_json::Value =
        serde_json::from_str(&stdout_str).expect("stdout must be valid JSON");
    assert_eq!(smell_json["clean"], false);
}

fn run_new(dir: &Path, name: &str) -> std::process::Output {
    Command::new(bin_path())
        .args(["new", name, "--dir"])
        .arg(dir)
        .output()
        .expect("run rsysdsl new")
}

#[test]
fn cli_new_defaults_out_of_source_and_refuses_in_repo_without_flag() {
    let fake_home = tempfile::tempdir().unwrap();
    let out = Command::new(bin_path())
        .args(["new", "SolarPump"])
        .env("HOME", fake_home.path())
        .output()
        .expect("run rsysdsl new with default dir");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected_dir = fake_home.path().join("my_sys/solar_pump");
    assert!(
        expected_dir.join("Cargo.toml").is_file(),
        "expected default out-of-source crate at {}",
        expected_dir.display()
    );
    let cargo = std::fs::read_to_string(expected_dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains("[workspace]"));
    assert!(cargo.contains("name = \"emit-solar-pump\""));

    // Refuses scaffolding inside the rsysdsl repo without --in-repo-example.
    let in_repo = workspace_root().join("examples/should_not_exist_user_model");
    let refused = run_new(&in_repo, "should_not_exist_user_model");
    assert_eq!(refused.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("out-of-source") && stderr.contains("--in-repo-example"),
        "expected out-of-source refusal message, got: {stderr}"
    );
    assert!(!in_repo.exists());
}

#[test]
fn cli_new_scaffolds_layered_crate_and_refuses_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("pump_station");
    let out = run_new(&dir, "PumpStation");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["package"], "pump-station");
    assert_eq!(val["crate_name"], "pump_station");
    assert!(val["workspace_member"].is_null());

    let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains("name = \"pump-station\""));
    assert!(
        cargo.contains("[workspace]"),
        "standalone crate must declare its own workspace"
    );
    assert!(cargo.contains("name = \"emit-pump-station\""));
    assert!(cargo.contains("sysml-dsl = { path = "));
    assert!(
        cargo.contains("sysml-std = { path = "),
        "standalone crate must depend on sysml-std"
    );

    let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    for needle in [
        "STEP 1 of 4",
        "STEP 2 of 4",
        "STEP 3 of 4",
        "STEP 4 of 4",
        "#[sysml::package(name = \"PumpStationTypes\")]",
        "#[sysml::package(name = \"PumpStationSubsystems\")]",
        "#[sysml::package(name = \"PumpStationRequirements\")]",
        "#[sysml::package(name = \"PumpStationContext\")]",
        "#[sysml::import(\"PumpStationSubsystems::*\")]",
        "pub struct PumpStationSystem",
        "#[sysml::connect(",
        "Source: TODO — replace with document reference",
        "audit_model_with_stdlib(\"pump_station\"",
        "sysml_std::std_packages()",
        "cargo test            # run inside this crate's directory",
    ] {
        assert!(lib.contains(needle), "lib.rs missing `{needle}`");
    }
    assert!(
        !lib.contains("{{"),
        "unrendered template placeholder in lib.rs"
    );
    // Layer order: Types -> Requirements -> Subsystems -> Context, so realizing subsystem
    // parts can `#[sysml::satisfy]` requirements from a layer above them.
    let pos = |pkg: &str| {
        lib.find(&format!("#[sysml::package(name = \"PumpStation{pkg}\")]"))
            .unwrap()
    };
    assert!(pos("Types") < pos("Requirements"));
    assert!(pos("Requirements") < pos("Subsystems"));
    assert!(pos("Subsystems") < pos("Context"));
    assert!(
        lib[pos("Subsystems")..pos("Context")].contains("#[sysml::satisfy("),
        "a subsystem part must satisfy the placeholder requirement"
    );

    assert!(
        !lib.contains("cargo test -p"),
        "standalone crate cannot use `-p`"
    );
    for step in val["next_steps"].as_array().unwrap() {
        assert!(
            !step.as_str().unwrap().contains(" -p "),
            "standalone next step uses `-p`: {step}"
        );
    }

    let emit = std::fs::read_to_string(dir.join("src/bin/emit.rs")).unwrap();
    assert!(emit.contains("pump_station::build_model()"));

    // A second run must refuse to overwrite the existing directory.
    let again = run_new(&dir, "PumpStation");
    assert_eq!(again.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&again.stderr).contains("refusing to overwrite"));

    // Invalid names are rejected before anything is written.
    let bad = run_new(&tmp.path().join("bad"), "9lives");
    assert_eq!(bad.status.code(), Some(2));
    assert!(!tmp.path().join("bad").exists());
}

/// Full gate on a scaffolded crate: `cargo test`, emit, strict stdlib audit and strict lint.
/// Ignored by default because it compiles the crate and its deps in a fresh target dir;
/// run with `cargo test -p sysml-cli --test cli_e2e -- --ignored`.
#[test]
#[ignore = "slow: compiles the scaffolded crate from scratch"]
fn cli_new_scaffold_builds_audits_and_lints_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("gate_demo");
    let out = run_new(&dir, "gate_demo");
    assert_eq!(out.status.code(), Some(0));
    std::fs::copy(workspace_root().join("Cargo.lock"), dir.join("Cargo.lock")).unwrap();

    let manifest = dir.join("Cargo.toml");
    let test = Command::new(env!("CARGO"))
        .args(["test", "-q", "--offline", "--manifest-path"])
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "cargo test failed: {}",
        String::from_utf8_lossy(&test.stderr)
    );

    let sysml = dir.join("gate_demo.sysml");
    let emit = Command::new(env!("CARGO"))
        .args([
            "run",
            "-q",
            "--offline",
            "--bin",
            "emit-gate-demo",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--")
        .arg("-o")
        .arg(&sysml)
        .output()
        .unwrap();
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );

    let audit = Command::new(bin_path())
        .args(["audit", "--stdlib", "--strict", "--files"])
        .arg(&sysml)
        .output()
        .unwrap();
    assert_eq!(
        audit.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&audit.stdout)
    );
    let val: serde_json::Value = serde_json::from_slice(&audit.stdout).unwrap();
    assert_eq!(val["validation_errors"], 0);
    assert_eq!(val["validation_warnings"], 0);
    assert_eq!(val["orphan_requirements"].as_array().unwrap().len(), 0);

    let lint = Command::new(bin_path())
        .args(["lint", "--strict", "--files"])
        .arg(&sysml)
        .output()
        .unwrap();
    assert_eq!(
        lint.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );
}

#[test]
fn cli_audit_and_lint_load_sysml_std_for_files_emitted_with_omit_std() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("microwave_no_std.sysml");
    let (own, _std) = sysml_emit::emit_model_split_std(&microwave::build_model());
    assert!(!own.contains("package SysmlStd"));
    std::fs::write(&path, own).unwrap();

    let audit_out = Command::new(bin_path())
        .arg("audit")
        .arg("--files")
        .arg(&path)
        .args(["--stdlib", "--strict"])
        .output()
        .expect("run rsysdsl audit");
    assert_eq!(
        audit_out.status.code(),
        Some(0),
        "stdout: {}",
        String::from_utf8_lossy(&audit_out.stdout)
    );
    let val: serde_json::Value = serde_json::from_slice(&audit_out.stdout).unwrap();
    assert_eq!(val["validation_errors"], 0);
    assert_eq!(val["validation_warnings"], 0);

    let lint_out = Command::new(bin_path())
        .arg("lint")
        .arg("--files")
        .arg(&path)
        .args(["--strict", "--format", "json"])
        .output()
        .expect("run rsysdsl lint");
    assert_eq!(lint_out.status.code(), Some(0));
    let lint: serde_json::Value = serde_json::from_slice(&lint_out.stdout).unwrap();
    assert!(
        lint["summary"]["total_packages"].as_u64().unwrap_or(0) >= 9,
        "bundled sysml-std packages must be auto-loaded: {lint}"
    );
    assert_eq!(
        lint["summary"]["inherited_std_default_count"], 0,
        "microwave redefines every concrete std default it inherits: {lint}"
    );

    // Concrete sysml-std defaults (e.g. AcMainsSupply 230 V / 16 A / 50 Hz) must still be
    // reported as `inherited_std_default` once sysml-std is auto-loaded.
    let mains_path = dir.path().join("mains_no_std.sysml");
    std::fs::write(
        &mains_path,
        "package MainsDemo {\n    private import SysmlStdPower::*;\n    part def WallInput :> AcMainsSupply;\n}\n",
    )
    .unwrap();
    let mains_lint_out = Command::new(bin_path())
        .arg("lint")
        .arg("--files")
        .arg(&mains_path)
        .args(["--strict", "--format", "json"])
        .output()
        .expect("run rsysdsl lint on mains");
    assert_eq!(mains_lint_out.status.code(), Some(0));
    let mains_lint: serde_json::Value = serde_json::from_slice(&mains_lint_out.stdout).unwrap();
    let findings = mains_lint["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["code"] == "inherited_std_default"),
        "concrete std defaults must be reported once std is auto-loaded: {mains_lint}"
    );
}

/// S7.5 fixture: three TBDs due at `preliminary`, `detailed` (default) and `release`.
const TBD_FIXTURE: &str = r#"package TbdCli {
    private import ScalarValues::*;
    private import SI::*;
    part def Pump {
        @TbdMetadata::TBD {
            category = "element";
            reason = "supplier not selected";
            owner = "systems";
            resolveBy = "preliminary";
        }
        attribute ratedPower : Real {
            @TbdMetadata::TBD {
                category = "value";
                reason = "datasheet pending";
                resolveBy = "detailed";
            }
        }
        attribute lossCoefficient : Real = 0.8 {
            @TbdMetadata::TBD {
                category = "unit";
                reason = "table gives no unit";
                resolveBy = "release";
            }
        }
    }
}

library package TbdMetadata {
    private import ScalarValues::*;
    metadata def TBD {
        attribute category : String;
        attribute reason : String;
        attribute owner : String;
        attribute resolveBy : String;
    }
}
"#;

fn audit_exit(file: &Path, maturity: &str) -> (Option<i32>, serde_json::Value) {
    let out = Command::new(bin_path())
        .args(["audit", "--files"])
        .arg(file)
        .args(["--stdlib", "--strict", "--maturity", maturity])
        .output()
        .expect("run rsysdsl audit");
    (
        out.status.code(),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}

#[test]
fn cli_tbd_ledger_and_audit_maturity_gate() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("tbd.sysml");
    std::fs::write(&file, TBD_FIXTURE).unwrap();

    // Ledger: JSON and Markdown.
    let out = Command::new(bin_path())
        .args(["tbd", "--files"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["tbd_count"], 3);
    assert_eq!(val["by_kind"]["value"], 1);
    assert_eq!(val["by_kind"]["channel"], 0);
    let e0 = &val["entries"][0];
    assert_eq!(e0["element"], "TbdCli::Pump");
    assert_eq!(e0["kind"], "element");
    assert_eq!(e0["owner"], "systems");
    assert_eq!(e0["resolve_by"], "preliminary");
    let md = Command::new(bin_path())
        .args(["tbd", "--format", "markdown", "--files"])
        .arg(&file)
        .output()
        .unwrap();
    let md = String::from_utf8_lossy(&md.stdout);
    assert!(
        md.contains("| `TbdCli::Pump::ratedPower` | value | detailed | — | datasheet pending |"),
        "{md}"
    );

    // Maturity: TBDs due at or before the phase fail the strict audit.
    let (code, val) = audit_exit(&file, "concept");
    assert_eq!(code, Some(0), "{val:#}");
    assert_eq!(val["tbd_count"], 3);
    assert_eq!(val["tbd_ledger"].as_array().unwrap().len(), 3);
    assert_eq!(val["overdue_tbds"].as_array().unwrap().len(), 0);
    let (code, val) = audit_exit(&file, "preliminary");
    assert_eq!(code, Some(1));
    assert_eq!(val["overdue_tbds"].as_array().unwrap().len(), 1);
    let (code, val) = audit_exit(&file, "detailed");
    assert_eq!(code, Some(1));
    assert_eq!(val["overdue_tbds"].as_array().unwrap().len(), 2);
    let (code, val) = audit_exit(&file, "release");
    assert_eq!(code, Some(1));
    assert_eq!(
        val["overdue_tbds"].as_array().unwrap().len(),
        3,
        "release allows no TBDs"
    );
    assert!(val["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule"] == "tbd-overdue" && f["severity"] == "error"));

    // Lint reports the count as info only; trace-matrix carries the TBD summary.
    let out = Command::new(bin_path())
        .args(["lint", "--strict", "--files"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["summary"]["tbd_count"], 3);
    let out = Command::new(bin_path())
        .args(["trace-matrix", "--files"])
        .arg(&file)
        .output()
        .unwrap();
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["summary"]["tbd_count"], 3);
}

#[test]
fn cli_tbd_ratchet_catches_added_tbds() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("tbd.sysml");
    let baseline = tmp.path().join("tbd-baseline.json");
    std::fs::write(&file, TBD_FIXTURE).unwrap();
    let run = |args: &[&str]| {
        Command::new(bin_path())
            .args(["tbd", "--files"])
            .arg(&file)
            .arg("--baseline")
            .arg(&baseline)
            .args(args)
            .output()
            .unwrap()
    };
    // Missing baseline: IO error.
    assert_eq!(run(&["--check"]).status.code(), Some(2));
    assert_eq!(run(&["--write-baseline"]).status.code(), Some(0));
    assert_eq!(run(&["--check"]).status.code(), Some(0));

    // One more TBD (a value TBD): the ratchet fails and names the new entry.
    let more = TBD_FIXTURE.replace(
        "    part def Pump {",
        "    part def Valve {\n        attribute cv : Real {\n            @TbdMetadata::TBD {\n                category = \"value\";\n                reason = \"valve sizing open\";\n                resolveBy = \"detailed\";\n            }\n        }\n    }\n    part def Pump {",
    );
    std::fs::write(&file, &more).unwrap();
    let out = run(&["--check"]);
    assert_eq!(out.status.code(), Some(1));
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], false);
    assert_eq!(val["current_count"], 4);
    assert_eq!(val["new_entries"][0]["element"], "TbdCli::Valve::cv");
    let rose: Vec<String> = serde_json::from_value(val["rose"].clone()).unwrap();
    assert_eq!(
        rose,
        vec!["total: 3 -> 4".to_string(), "value: 1 -> 2".to_string()]
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("+ TbdCli::Valve::cv [value"));

    // Fewer TBDs than the baseline: passes (resolved entries are reported).
    let fewer = TBD_FIXTURE.replace(
        "        @TbdMetadata::TBD {\n            category = \"element\";\n            reason = \"supplier not selected\";\n            owner = \"systems\";\n            resolveBy = \"preliminary\";\n        }\n",
        "",
    );
    assert_ne!(fewer, TBD_FIXTURE);
    std::fs::write(&file, &fewer).unwrap();
    let out = run(&["--check"]);
    assert_eq!(out.status.code(), Some(0));
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["resolved_entries"].as_array().unwrap().len(), 1);
}

#[test]
fn cli_elevate_slice_and_view_aspect_work_end_to_end() {
    // 1. rsysdsl elevate on dishwasher detects shared shapes (e.g. SensorBase)
    let out = Command::new(bin_path())
        .args(["elevate", "--model", "dishwasher", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let elev: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(elev["proposal_count"].as_u64().unwrap() >= 1);

    // 2. rsysdsl slice --aspect thermal emits valid trimmed SysML
    let out = Command::new(bin_path())
        .args(["slice", "--model", "dishwasher", "--aspect", "thermal"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sliced_sysml = String::from_utf8_lossy(&out.stdout);
    assert!(sliced_sysml.contains("WashHeater"));

    // 3. rsysdsl view --aspect safety reduces relationship count vs full dishwasher view
    let dir = std::env::temp_dir().join(format!("rsysdsl_aspect_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let full_html = dir.join("full.html");
    let safe_html = dir.join("safety.html");

    let o_full = Command::new(bin_path())
        .args([
            "view",
            "--model",
            "dishwasher",
            "-o",
            full_html.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(o_full.status.success());
    let v_full: serde_json::Value = serde_json::from_slice(&o_full.stdout).unwrap();

    let o_safe = Command::new(bin_path())
        .args([
            "view",
            "--model",
            "dishwasher",
            "--aspect",
            "safety",
            "-o",
            safe_html.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(o_safe.status.success());
    let v_safe: serde_json::Value = serde_json::from_slice(&o_safe.stdout).unwrap();
    assert!(
        v_safe["relationships"].as_u64().unwrap() < v_full["relationships"].as_u64().unwrap(),
        "safety slice should have fewer relationships than full model"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_refute_trade_study_what_if_and_budget_end_to_end() {
    // 1. rsysdsl refute: impossible mass <= 2.20 kg + TOOL-001 runtime >= 300s -> UNSAT (exit 1 under --strict)
    let out = Command::new(bin_path())
        .args([
            "refute",
            "--model",
            "power-tools-family",
            "--max-mass-kg",
            "2.20",
            "--format",
            "json",
            "--strict",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let ref_unsat: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(ref_unsat["feasible"], false);
    assert_eq!(ref_unsat["status"], "refuted");
    assert_eq!(ref_unsat["minimal_unsat_core"].as_array().unwrap().len(), 2);
    assert!(!ref_unsat["relaxations"].as_array().unwrap().is_empty());

    // Relaxing mass to 2.50 kg -> SAT (exit 0 under --strict)
    let out = Command::new(bin_path())
        .args([
            "refute",
            "--model",
            "power-tools-family",
            "--max-mass-kg",
            "2.50",
            "--format",
            "json",
            "--strict",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let ref_sat: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(ref_sat["feasible"], true);

    // 2. rsysdsl trade-study: 2 variations -> 6 combinations, 2 feasible, 2 Pareto
    let out = Command::new(bin_path())
        .args([
            "trade-study",
            "--model",
            "power-tools-family",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let ts: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(ts["status"], "ok");
    assert_eq!(ts["total_combinations"], 6);
    assert_eq!(ts["feasible_count"], 2);
    assert_eq!(ts["pareto_count"], 2);

    // 3. rsysdsl what-if: Tornado sensitivity sweep
    let out = Command::new(bin_path())
        .args([
            "what-if",
            "--model",
            "power-tools-family",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let wi: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(wi["parameters_evaluated"].as_u64().unwrap() > 10);
    assert!(!wi["top_drivers"].as_array().unwrap().is_empty());

    // 4. rsysdsl budget: cross-domain rollups & --strict limit enforcement
    let out = Command::new(bin_path())
        .args([
            "budget",
            "--model",
            "dishwasher",
            "--max-power-w",
            "1000",
            "--format",
            "json",
            "--strict",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let bud: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(bud["ok"], false);
    assert!(bud["power"]["total"].as_f64().unwrap() > 1000.0);
    assert_eq!(bud["power"]["status"], "fail");
    assert!(bud["power"]["untracked"].as_array().unwrap().is_empty());
    assert!(bud["waste_heat"]["total"].as_f64().unwrap() > 0.0);
}

#[test]
fn cli_reconcile_and_sim_trace_playback_end_to_end() {
    let dir = std::env::temp_dir().join(format!("rsysdsl_rec_sim_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    // 1. rsysdsl reconcile against a synthetic KG export
    let kg_path = dir.join("kg.json");
    let kg_json = serde_json::json!({
        "engine": "docmem-test",
        "entities": {
            "WashHeater": {
                "docs_covered": ["spec.md"],
                "doc_count": 1,
                "aliases_observed": {"HeaterElement": 2},
                "total_passage_hits": 2
            },
            "MissingTelemetryGateway": {
                "docs_covered": ["icd.md"],
                "doc_count": 1,
                "aliases_observed": {},
                "total_passage_hits": 1
            }
        },
        "conflicts_and_gaps": [{
            "id": "CONFLICT-99",
            "kind": "value_conflict",
            "summary": "Spec A says 1800 W, Spec B says 2000 W",
            "source": "spec.md"
        }]
    });
    std::fs::write(&kg_path, serde_json::to_string_pretty(&kg_json).unwrap()).unwrap();

    // Only 1 of 2 KG entities matches, below the default 80% coverage (`incomplete`, exit 1).
    // This test exercises the playback pipeline, so it lowers the minimum to 0.
    let out = Command::new(bin_path())
        .args([
            "reconcile",
            "--kg",
            kg_path.to_str().unwrap(),
            "--model",
            "dishwasher",
            "--format",
            "json",
            "--min-entity-coverage",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rec: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(rec["status"], "pass");
    assert_eq!(rec["summary"]["matched_entities"], 1);
    assert_eq!(rec["summary"]["missing_entities"], 1);
    assert_eq!(rec["summary"]["unresolved_conflicts"], 1);

    // 2. rsysdsl verify --scenario dw-nominal --trace -> rsysdsl view --trace
    let trace_path = dir.join("dw_trace.json");
    let html_path = dir.join("dw_sim.html");
    let v_out = Command::new(bin_path())
        .args([
            "verify",
            "--scenario",
            "dw-nominal",
            "--trace",
            trace_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        v_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&v_out.stderr)
    );

    let view_out = Command::new(bin_path())
        .args([
            "view",
            "--model",
            "dishwasher",
            "--trace",
            trace_path.to_str().unwrap(),
            "-o",
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(view_out.status.success());
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("window.__RSYSDSL_TRACE__"));
    assert!(html.contains("rsysdsl-trace-drawer"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// C3.4: a continuous `--range` is sampled on a grid and each feasibility boundary bisected:
/// TOOL-001 (runtime >= 300 s, runtime = pack energy / tool power) flips at 300 s x P.
#[test]
fn cli_refute_range_locates_feasibility_boundaries() {
    let out = Command::new(bin_path())
        .args([
            "refute",
            "--model",
            "power-tools-family",
            "--range",
            "Battery18V5Ah.energyCapacity=150000[J]..350000[J]",
            "--grid",
            "5",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "feasible");
    assert_eq!(v["total_variants_searched"], 30);
    let b = v["boundaries"].as_array().unwrap();
    let at = |tool: &str| {
        b.iter()
            .find(|x| {
                x["at"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("pro5Ah + {tool}"))
            })
            .unwrap_or_else(|| panic!("no boundary for {tool}: {b:?}"))["value"]
            .as_f64()
            .unwrap()
    };
    for (tool, watts) in [("drill", 550.0), ("impact", 650.0), ("saw", 1100.0)] {
        assert!(
            (at(tool) - 300.0 * watts).abs() < 1.0,
            "{tool}: {}",
            at(tool)
        );
    }
    // A unit of another dimension is rejected (exit 2), never converted.
    let out = Command::new(bin_path())
        .args([
            "refute",
            "--model",
            "power-tools-family",
            "--range",
            "Battery18V5Ah.energyCapacity=1[kg]..2[kg]",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_check_passes_starter_model_and_rejects_missing_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = Command::new(bin_path())
        .args(["check"])
        .arg(tmp.path())
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("no Cargo.toml"));

    let out = Command::new(bin_path())
        .args(["check"])
        .arg(workspace_root().join("examples/starter_model"))
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["stage_reached"], "lint");
}

#[test]
fn cli_review_reports_verdict_atlas_hints_and_ignore() {
    let out = Command::new(bin_path())
        .args(["review", "--model", "dishwasher", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["summary"]["verdict"], "PASS");
    assert_eq!(v["stdlib_loaded"], true);
    assert!(!v["atlas"].as_array().unwrap().is_empty());
    assert!(v["findings"].as_array().unwrap().iter().all(|f| f["id"]
        .as_str()
        .unwrap()
        .starts_with('F')
        && !f["fix"].as_str().unwrap().is_empty()));

    // --ignore filters out specific rule codes
    let ign = Command::new(bin_path())
        .args([
            "review",
            "--model",
            "dishwasher",
            "--format",
            "json",
            "--ignore",
            "unverified_requirement,overlapping_guards",
        ])
        .output()
        .unwrap();
    assert_eq!(ign.status.code(), Some(0));
    let vi: serde_json::Value = serde_json::from_slice(&ign.stdout).unwrap();
    assert!(!vi["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["code"] == "unverified_requirement" || f["code"] == "overlapping_guards"));

    // Markdown output includes Model Atlas and fix hints
    let md = Command::new(bin_path())
        .args(["review", "--model", "dishwasher", "--format", "markdown"])
        .output()
        .unwrap();
    assert_eq!(md.status.code(), Some(0));
    let text = String::from_utf8_lossy(&md.stdout);
    assert!(
        text.contains("# Model Review: `dishwasher` — **PASS**"),
        "{text}"
    );
    assert!(text.contains("## Model Atlas"), "{text}");
    assert!(text.contains("`fix:`"), "{text}");
}

#[test]
fn cli_review_files_preserves_locations_handles_untyped_ports_and_ignore_never_hides_errors() {
    let dir = std::env::temp_dir().join(format!("rsysdsl_rev_fixes_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    // 1. Untyped port + nested part port + flow payload: must PASS with 0 unused_definition and 0 .sysml.sysml
    let clean_path = dir.join("rig.sysml");
    std::fs::write(
        &clean_path,
        r#"
package RigPkg {
    item def Fuel;
    port def DeepPort;
    part def Rig {
        port rawPort;
        part outer {
            part inner {
                port p : DeepPort;
            }
        }
        part a {
            out item fuel : Fuel;
        }
        part b {
            in item fuel : Fuel;
        }
        flow of Fuel from a.fuel to b.fuel;
    }
}
"#,
    )
    .unwrap();
    let out = Command::new(bin_path())
        .args([
            "review",
            "--files",
            clean_path.to_str().unwrap(),
            "--no-stdlib",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["summary"]["verdict"], "PASS", "{v}");
    let findings = v["findings"].as_array().unwrap();
    assert!(
        !findings.iter().any(|f| f["code"] == "unused_definition"),
        "nested port and flow payload must not trigger unused_definition: {findings:#?}"
    );
    assert!(
        !findings
            .iter()
            .any(|f| f["element"].as_str().unwrap_or("").contains(".sysml.sysml")),
        "review --files must not double .sysml extension: {findings:#?}"
    );

    // 2. Broken file with Error-severity finding: --ignore must NOT turn FAIL into PASS
    let broken_path = dir.join("broken.sysml");
    std::fs::write(
        &broken_path,
        r#"
package BrokenPkg {
    requirement def <'ERR-1'> BadUnits {
        attribute limit = 100.0 [W];
        attribute time = 2.0 [s];
        require constraint { time <= limit }
    }
}
"#,
    )
    .unwrap();
    let out_err = Command::new(bin_path())
        .args([
            "review",
            "--files",
            broken_path.to_str().unwrap(),
            "--no-stdlib",
            "--format",
            "json",
            "--ignore",
            "requirement-evaluation-error,orphan-requirement",
        ])
        .output()
        .unwrap();
    assert_ne!(
        out_err.status.code(),
        Some(0),
        "--ignore must never turn FAIL into exit 0"
    );
    let ve: serde_json::Value = serde_json::from_slice(&out_err.stdout).unwrap();
    assert_eq!(ve["summary"]["verdict"], "FAIL", "{ve}");
    assert!(ve["summary"]["errors"].as_u64().unwrap() > 0, "{ve}");
    assert!(ve["summary"]["suppressed"].as_u64().unwrap() >= 1, "{ve}");
    assert!(
        !ve["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["element"].as_str().unwrap_or("").contains(".sysml.sysml")),
        "broken file locations must not double .sysml: {ve}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn net_sim_run_directory_and_net_query() {
    let dir = std::env::temp_dir().join(format!("rsysdsl_net_run_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let model = workspace_root().join("crates/sysml-net/sysml/NetSensorsRef.sysml");
    let sim = |out: &Path, extra: &[&str]| {
        Command::new(bin_path())
            .arg("net-sim")
            .arg(&model)
            .args(["--set", "sim.duration=0.2", "--set", "sim.traceLevel=full"])
            .arg("--out")
            .arg(out)
            .args(extra)
            .output()
            .expect("run rsysdsl net-sim")
    };
    let jsonl = dir.join("run.jsonl");
    let rundir = dir.join("dir");
    let a = sim(&jsonl, &[]);
    assert_eq!(
        a.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&a.stderr)
    );
    let b = sim(&rundir, &["--format", "arrows"]);
    assert_eq!(
        b.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&b.stderr)
    );
    assert!(rundir.join("run.json").is_file());

    let query = |run: &Path| {
        Command::new(bin_path())
            .arg("net-query")
            .arg(run)
            .args(["*.clock.servo.servoState", "--at", "0.1"])
            .output()
            .expect("run rsysdsl net-query")
    };
    let qa = query(&jsonl);
    let qb = query(&rundir);
    assert_eq!(
        qa.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&qa.stderr)
    );
    assert_eq!(
        qb.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&qb.stderr)
    );
    assert!(!qa.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&qa.stdout),
        String::from_utf8_lossy(&qb.stdout)
    );

    let bad = sim(&dir.join("bad"), &["--format", "bogus"]);
    assert_ne!(bad.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "slow: compiles the scaffolded crate from scratch"]
fn cli_new_product_line_scaffold_builds_and_has_a_matrix() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("pl_demo");
    let out = Command::new(bin_path())
        .args(["new", "pl_demo", "--product-line", "--dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["sysml_packages"],
        serde_json::json!([
            "PlDemoModules",
            "PlDemoCore",
            "PlDemoFeatures",
            "PlDemoProducts"
        ])
    );
    std::fs::copy(workspace_root().join("Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    let manifest = dir.join("Cargo.toml");
    let test = Command::new(env!("CARGO"))
        .args(["test", "-q", "--offline", "--manifest-path"])
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(
        test.status.success(),
        "cargo test failed: {}",
        String::from_utf8_lossy(&test.stderr)
    );

    let sysml = dir.join("pl_demo.sysml");
    let emit = Command::new(env!("CARGO"))
        .args([
            "run",
            "-q",
            "--offline",
            "--bin",
            "emit-pl-demo",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--")
        .arg("-o")
        .arg(&sysml)
        .output()
        .unwrap();
    assert!(
        emit.status.success(),
        "{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let matrix = Command::new(bin_path())
        .args(["product-matrix", "--format", "json", "--files"])
        .arg(&sysml)
        .output()
        .unwrap();
    assert_eq!(
        matrix.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&matrix.stderr)
    );
    let m: serde_json::Value = serde_json::from_slice(&matrix.stdout).unwrap();
    assert_eq!(
        m["products"],
        serde_json::json!(["PlDemoBasic", "PlDemoPlus"])
    );
}

/// `rsysdsl new --split --product-line`: one file per layer package, each with `require_source`,
/// and `lib.rs` keeps the product-line tests (the modeling loop scaffolds this way).
#[test]
fn cli_new_split_product_line_writes_one_file_per_layer() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("pl_split");
    let out = Command::new(bin_path())
        .args(["new", "pl_split", "--split", "--product-line", "--dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    for (module, pkg) in [
        ("modules", "PlSplitModules"),
        ("core", "PlSplitCore"),
        ("features", "PlSplitFeatures"),
        ("products", "PlSplitProducts"),
    ] {
        assert!(
            lib.contains(&format!("include!(\"{module}.rs\");")),
            "{lib}"
        );
        let body = std::fs::read_to_string(dir.join(format!("src/{module}.rs"))).unwrap();
        assert!(
            body.contains(&format!(
                "#[sysml::package(name = \"{pkg}\", require_source, layer = "
            )),
            "{module}.rs: {body}"
        );
    }
    assert!(
        lib.contains("fn every_product_slice_audits_on_its_own"),
        "{lib}"
    );
    assert!(lib.contains("`src/modules.rs`, `src/core.rs`"), "{lib}");
}

/// `rsysdsl layer` on a mixed `.sysml` model with no `variation`: products from `--products`; a
/// usage every product has is core, and where one product swaps its type it is a module variant.
#[test]
fn cli_layer_proposes_core_variants_and_features_from_listed_products() {
    let dir = std::env::temp_dir().join(format!("rsysdsl-layer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("pumps.sysml");
    std::fs::write(
        &f,
        "package Pumps {\n  part def Ctrl;\n  part def CtrlFast :> Ctrl;\n  part def Body;\n  part def Heater;\n\
         abstract part def PumpBase { part ctrl : Ctrl; part body : Body; }\n\
         part def PumpA :> PumpBase;\n\
         part def PumpB :> PumpBase { part :>> ctrl : CtrlFast; part heater : Heater; }\n\
         part def PumpC :> PumpBase { part heater : Heater; }\n}\n",
    )
    .unwrap();
    let run = |extra: &[&str]| {
        let mut args = vec![
            "--pretty",
            "layer",
            "--files",
            f.to_str().unwrap(),
            "--format",
            "json",
        ];
        args.extend_from_slice(extra);
        Command::new(bin_path()).args(&args).output().unwrap()
    };
    let out = run(&["--products", "PumpA,PumpB,PumpC"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["source"], "--products");
    let core: Vec<String> = v["core"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            format!(
                "{}: {}",
                c["usage"].as_str().unwrap(),
                c["module"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(core, ["body: Body", "ctrl: Ctrl"]);
    assert_eq!(v["module_variants"][0]["usage"], "ctrl");
    assert_eq!(v["module_variants"][0]["by_product"]["PumpB"], "CtrlFast");
    assert_eq!(
        v["features"][0]["products"],
        serde_json::json!(["PumpB", "PumpC"])
    );
    assert_eq!(
        v["features"][0]["parts"],
        serde_json::json!(["heater: Heater"])
    );
    assert_eq!(v["features"][0]["name"], "FeatHeater");
    // Without --products there is no variation to take them from: a clear error, exit 2.
    let none = run(&[]);
    assert_eq!(none.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&none.stderr).contains("pass them with --products"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_verify_by_req_filters_scenarios_and_reports_missing() {
    // 1. Single requirement ID: MW-001
    let mw = Command::new(bin_path())
        .args(["verify", "--req", "MW-001"])
        .output()
        .expect("run rsysdsl verify --req MW-001");
    assert_eq!(
        mw.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&mw.stderr)
    );
    let mw_json: serde_json::Value = serde_json::from_slice(&mw.stdout).unwrap();
    assert_eq!(mw_json["ok"], true);
    assert!(mw_json["missing_requirements"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(mw_json["matched_scenarios"].as_u64().unwrap() >= 1);
    let mw_verdicts = mw_json["verdicts"].as_array().unwrap();
    assert!(!mw_verdicts.is_empty());
    assert!(mw_verdicts
        .iter()
        .all(|v| v["verdict"]["req_id"] == "MW-001"));

    // 2. Multiple requirements across models: MW-001 and PTP-001
    let both = Command::new(bin_path())
        .args(["verify", "--req", "MW-001", "--req", "PTP-001"])
        .output()
        .expect("run rsysdsl verify --req MW-001 --req PTP-001");
    assert_eq!(
        both.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&both.stderr)
    );
    let both_json: serde_json::Value = serde_json::from_slice(&both.stdout).unwrap();
    assert_eq!(both_json["ok"], true);
    assert!(both_json["missing_requirements"]
        .as_array()
        .unwrap()
        .is_empty());
    let both_ids: Vec<&str> = both_json["verdicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["verdict"]["req_id"].as_str().unwrap())
        .collect();
    assert!(both_ids.contains(&"MW-001"));
    assert!(both_ids.contains(&"PTP-001"));

    // 3. Unknown requirement ID: DOES-NOT-EXIST
    let missing = Command::new(bin_path())
        .args(["verify", "--req", "DOES-NOT-EXIST"])
        .output()
        .expect("run rsysdsl verify --req DOES-NOT-EXIST");
    assert_ne!(missing.status.code(), Some(0));
    let missing_json: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing_json["ok"], false);
    assert_eq!(
        missing_json["missing_requirements"],
        serde_json::json!(["DOES-NOT-EXIST"])
    );
}

#[test]
fn cli_blast_radius_reports_impact_coupling_and_missing() {
    // 1. Microwave MW-004 (JSON + markdown): satisfied_by & affected_safety non-empty
    let mw = Command::new(bin_path())
        .args(["blast-radius", "--model", "microwave", "--req", "MW-004"])
        .output()
        .expect("run rsysdsl blast-radius microwave MW-004");
    assert_eq!(
        mw.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&mw.stderr)
    );
    let mw_json: serde_json::Value = serde_json::from_slice(&mw.stdout).unwrap();
    assert_eq!(mw_json["found"], true);
    assert_eq!(mw_json["req_id"], "MW-004");
    assert!(!mw_json["satisfied_by"].as_array().unwrap().is_empty());
    assert!(!mw_json["affected_safety"].as_array().unwrap().is_empty());
    assert!(!mw_json["connected_neighbors"]
        .as_array()
        .unwrap()
        .is_empty());

    let mw_md = Command::new(bin_path())
        .args([
            "blast-radius",
            "--model",
            "microwave",
            "--req",
            "MW-004",
            "--format",
            "markdown",
        ])
        .output()
        .expect("run rsysdsl blast-radius microwave MW-004 markdown");
    assert_eq!(mw_md.status.code(), Some(0));
    let md_text = String::from_utf8(mw_md.stdout).unwrap();
    assert!(md_text.contains("MW-004"), "{md_text}");
    assert!(md_text.contains("SafetyGoal"), "{md_text}");

    // 2. Power-tools-family TOOL-001: bound design attribute => design_coupled == true, strict passes
    let pt = Command::new(bin_path())
        .args([
            "blast-radius",
            "--model",
            "power-tools-family",
            "--req",
            "TOOL-001",
            "--strict",
        ])
        .output()
        .expect("run rsysdsl blast-radius power-tools-family TOOL-001");
    assert_eq!(
        pt.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&pt.stderr)
    );
    let pt_json: serde_json::Value = serde_json::from_slice(&pt.stdout).unwrap();
    assert_eq!(pt_json["found"], true);
    assert_eq!(pt_json["design_coupled"], true);
    assert!(!pt_json["bound_attributes"].as_array().unwrap().is_empty());

    // 3. Unknown requirement: exits 2, found == false
    let missing = Command::new(bin_path())
        .args([
            "blast-radius",
            "--model",
            "microwave",
            "--req",
            "NO-SUCH-REQ",
        ])
        .output()
        .expect("run rsysdsl blast-radius NO-SUCH-REQ");
    assert_eq!(missing.status.code(), Some(2));
    let missing_json: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing_json["found"], false);
}

#[test]
fn cli_codependence_reports_matrix_pairwise_and_missing() {
    // 1. Full matrix on power-tools-family (JSON + Markdown): TOOL-002 and TOOL-003 share CordlessToolBase
    let full = Command::new(bin_path())
        .args(["codependence", "--model", "power-tools-family"])
        .output()
        .expect("run rsysdsl codependence power-tools-family");
    assert_eq!(
        full.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&full.stderr)
    );
    let full_json: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(full_json["model"], "power-tools-family");
    assert_eq!(full_json["total_requirements"], 3);
    assert!(full_json["coupled_pairs"].as_u64().unwrap() >= 1);
    let pairs = full_json["pairs"].as_array().unwrap();
    assert!(pairs.iter().any(|p| {
        let a = p["req_a"].as_str().unwrap_or("");
        let b = p["req_b"].as_str().unwrap_or("");
        ((a.contains("TOOL-002") && b.contains("TOOL-003"))
            || (a.contains("TOOL-003") && b.contains("TOOL-002")))
            && p["shared_parts"]
                .as_array()
                .is_some_and(|sp| sp.iter().any(|x| x == "CordlessToolBase"))
    }));

    let full_md = Command::new(bin_path())
        .args([
            "codependence",
            "--model",
            "power-tools-family",
            "--format",
            "markdown",
        ])
        .output()
        .expect("run rsysdsl codependence power-tools-family markdown");
    assert_eq!(full_md.status.code(), Some(0));
    let md_text = String::from_utf8(full_md.stdout).unwrap();
    assert!(md_text.contains("Requirement Co-Dependence"), "{md_text}");
    assert!(md_text.contains("CordlessToolBase"), "{md_text}");

    // 2. Pairwise query TOOL-001 vs TOOL-002 -> explicitly returned (independent)
    let pair = Command::new(bin_path())
        .args([
            "codependence",
            "--model",
            "power-tools-family",
            "--req",
            "TOOL-001",
            "--req",
            "TOOL-002",
        ])
        .output()
        .expect("run rsysdsl codependence pairwise");
    assert_eq!(
        pair.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&pair.stderr)
    );
    let pair_json: serde_json::Value = serde_json::from_slice(&pair.stdout).unwrap();
    let pair_arr = pair_json["pairs"].as_array().unwrap();
    assert_eq!(pair_arr.len(), 1);
    assert_eq!(pair_arr[0]["relationship"], "independent");

    // 3. Missing requirement -> exit 2, missing_requirements populated
    let missing = Command::new(bin_path())
        .args([
            "codependence",
            "--model",
            "power-tools-family",
            "--req",
            "NO-SUCH-REQ",
        ])
        .output()
        .expect("run rsysdsl codependence NO-SUCH-REQ");
    assert_eq!(missing.status.code(), Some(2));
    let missing_json: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(
        missing_json["missing_requirements"],
        serde_json::json!(["NO-SUCH-REQ"])
    );
}

/// `rsysdsl --help` ends with the commands by task. Every command is in exactly one group, so a
/// new command must be placed, and an agent reading the help finds where to start.
#[test]
fn cli_help_groups_every_command_once() {
    let out = Command::new(bin_path()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let help = String::from_utf8(out.stdout).unwrap();
    let (list, guide) = help
        .split_once("Commands by task")
        .expect("the help ends with the commands by task");
    let commands: Vec<&str> = list
        .lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .collect();
    assert!(commands.len() > 20, "{commands:?}");
    let grouped: Vec<&str> = guide
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(group, _)| {
            let g = group.trim();
            group.starts_with("  ")
                && !g.is_empty()
                && g.chars().all(|c| c.is_ascii_alphabetic())
                && g.starts_with(|c: char| c.is_ascii_uppercase())
        })
        .flat_map(|(_, names)| names.split(','))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    for c in &commands {
        let n = grouped.iter().filter(|g| *g == c).count();
        assert_eq!(n, 1, "`{c}` is in {n} groups of the command guide");
    }
    for g in &grouped {
        assert!(
            commands.contains(g),
            "the guide names `{g}`, which is not a command"
        );
    }
}

/// Every failed verdict of every scenario says which element, when, and which command shows
/// more; and that command works.
#[test]
fn a_failed_verdict_says_where_when_and_what_next() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let tool = env!("CARGO_BIN_EXE_rsysdsl");
        let out = Command::new(tool)
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (text(out.stdout), text(out.stderr), out.status.success())
    };
    let mut failures = 0;
    for s in showcase::registry().iter().filter(|s| !s.expect_pass) {
        let (json, err, _) = run(&["verify", "--scenario", s.name]);
        let report: serde_json::Value = serde_json::from_str(&json).unwrap();
        for v in report["verdicts"].as_array().unwrap() {
            if v["status"] != "fail" {
                continue;
            }
            let id = v["req_id"].as_str().unwrap();
            let start = format!("fail: {id} ");
            let line = err
                .lines()
                .find(|l| l.starts_with(&start))
                .unwrap_or_else(|| panic!("{}: {id} is not explained in\n{err}", s.name));
            let part = v["satisfied_by"].as_str().unwrap();
            assert!(!part.is_empty() && line.contains(part), "{line}");
            assert!(line.contains(" at ") && line.contains(" s"), "{line}");
            failures += 1;
        }
        let more = err
            .lines()
            .find_map(|l| l.strip_prefix("more: "))
            .expect(s.name);
        for command in more.split(" && ") {
            let args: Vec<_> = command.split(' ').skip(1).collect();
            let (_, err, ok) = run(&args);
            assert!(ok || args[0] == "verify", "{command}: {err}");
        }
        let page = std::fs::read_to_string(dir.path().join("run.html")).unwrap();
        assert!(page.contains(s.name), "{more}");
    }
    assert!(failures > 5);
}
