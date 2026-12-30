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
        "\nsysml_emit::sysml_checks!(build_model);\n",
        "sysml_std::std_packages()",
        "//! rsysdsl check    #",
        "//! cargo test    #",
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
    assert!(emit.contains("pump_station::emit_sysml()"));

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
/// the nightly CI run does, with `cargo test -p sysml-cli --test cli_e2e -- --ignored`.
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
/// and `lib.rs` keeps the line that checks the model (the modeling loop scaffolds this way).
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
        lib.ends_with("\nsysml_emit::sysml_checks!(build_model);\n"),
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
