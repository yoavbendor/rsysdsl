//! The commands of `rsysdsl` on the examples, started as a user starts them.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl-examples"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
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

fn rsysdsl(args: &[&str]) -> String {
    let out = Command::new(bin_path()).args(args).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}\n{err}");
    String::from_utf8(out.stdout).unwrap()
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
    assert_eq!(dps["status"], "fail");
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
    assert_eq!(ref_unsat["status"], "fail");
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
    assert_eq!(ref_sat["status"], "pass");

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
    assert_eq!(ts["status"], "pass");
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
    assert_eq!(v["status"], "pass");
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

/// Every failed verdict of every scenario says which element, when, and which command shows
/// more; and that command works.
#[test]
fn a_failed_verdict_says_where_when_and_what_next() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let tool = env!("CARGO_BIN_EXE_rsysdsl-examples");
        let out = Command::new(tool)
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (text(out.stdout), text(out.stderr), out.status.success())
    };
    let mut failures = 0;
    let scenarios = showcase::models().into_iter().flat_map(|m| m.scenarios);
    for s in scenarios.filter(|s| !s.expect_pass) {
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

#[test]
fn the_dishwasher_fits_a_wide_budget_and_meets_its_requirements() {
    let json =
        |args: &[&str]| -> serde_json::Value { serde_json::from_str(&rsysdsl(args)).unwrap() };
    let budget = json(&[
        "budget",
        "--model",
        "dishwasher",
        "--max-power-w",
        "1000000",
    ]);
    assert_eq!(budget["ok"], true, "{budget}");
    let val = json(&["audit", "--model", "dishwasher"]);
    let evals = val["requirement_evaluations"].as_array().unwrap();
    assert_eq!(evals.len(), 4);
    assert!(
        evals.iter().all(|e| e["verdict"] == "pass"),
        "{}",
        val["requirement_evaluations"]
    );
}

#[test]
fn a_simulation_page_shows_the_model_and_its_verdicts() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().to_str().unwrap();
    rsysdsl(&["sim-view", "--model", "dishwasher", "--out", out]);
    let html = std::fs::read_to_string(dir.path().join("dishwasher.html")).unwrap();
    for part in ["<html", "sprayArm", "DW-001"] {
        assert!(html.contains(part), "no `{part}` in the page");
    }
}

/// A correct model holds in every state; a wrong one gives the shortest way to the failure.
#[test]
fn the_model_check_tells_a_good_model_from_a_bad_one() {
    let list = rsysdsl(&["model-check", "--list"]);
    assert!(list.contains("ptp-bmca-nominal"), "{list}");
    let good = rsysdsl(&["model-check", "--check", "ptp-bmca-nominal"]);
    let good: serde_json::Value = serde_json::from_str(&good).unwrap();
    assert_eq!(
        (&good["status"], &good["exhaustive"]),
        (&"pass".into(), &true.into())
    );

    let mut bad = Command::new(env!("CARGO_BIN_EXE_rsysdsl-examples"));
    let bad = bad.args(["model-check", "--check", "ptp-bmca-split-brain"]);
    let bad = bad.output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    let bad: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad["violations"][0]["trace"][1]["action"], "FailoverToGm2");
}
