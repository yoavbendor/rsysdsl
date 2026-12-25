//! Regression tests for the budget / refute / trade-study operators against the
//! Haiku trial-3 fixtures in `tests/fixtures/haiku_t3/`.
//!
//! These tests are written against this JSON contract:
//! - `budget`: each domain has `status` (`pass | fail | incomplete | not_applicable`) and
//!   `untracked` (`[{element, attribute, unit, value}]`); top-level `ok` is false
//!   unless every limited domain is `pass`, and false when every domain is `not_applicable`;
//!   `--strict` exits 1 when `ok` is false.
//! - `refute`: top-level `status` (`feasible | refuted | not_applicable`);
//!   `feasible` is `null` when `not_applicable`.
//! - `trade-study`: top-level `status` (`ok | not_applicable`).
//!
//! Many of these fail on the current code by design (no-false-pass regressions).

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

fn fixture_path(name: &str) -> PathBuf {
    workspace_root()
        .join("tests")
        .join("fixtures")
        .join("haiku_t3")
        .join(name)
}

/// Run `rsysdsl` with `args`, return (exit code, parsed stdout JSON, stderr text).
fn run_json(args: &[&str]) -> (Option<i32>, serde_json::Value, String) {
    let out = Command::new(bin_path())
        .args(args)
        .output()
        .expect("run rsysdsl");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout must be valid JSON for args {:?}: {e}\nstdout: {}\nstderr: {stderr}",
            args,
            String::from_utf8_lossy(&out.stdout)
        )
    });
    (out.status.code(), val, stderr)
}

fn pretty(v: &serde_json::Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

fn has_untracked_attribute(domain: &serde_json::Value, attribute: &str) -> bool {
    domain["untracked"]
        .as_array()
        .map(|entries| entries.iter().any(|e| e["attribute"] == attribute))
        .unwrap_or(false)
}

const TRIAL3_FIXTURES: [&str; 12] = [
    "greenhouse_r1.sysml",
    "greenhouse_r2.sysml",
    "greenhouse_r3.sysml",
    "ebike_r1.sysml",
    "ebike_r2.sysml",
    "ebike_r3.sysml",
    "water_heater_r1.sysml",
    "water_heater_r2.sysml",
    "water_heater_r3.sysml",
    "ventilation_r1.sysml",
    "ventilation_r2.sysml",
    "ventilation_r3.sysml",
];

// (a) P2: an unrecognised `ratedPowerW [W]` must not produce a false PASS.
#[test]
fn budget_does_not_pass_unrecognised_watts_water_heater() {
    let fixture = fixture_path("water_heater_r1.sysml");
    let (_code, val, _stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "100",
    ]);
    let power = &val["power"];
    assert_ne!(
        power["status"],
        "pass",
        "false PASS: power.status must not be \"pass\" for an untracked 2000 W element\n{}",
        pretty(&val)
    );
    assert_eq!(
        power["status"],
        "incomplete",
        "power.status must be \"incomplete\"\n{}",
        pretty(&val)
    );
    assert!(
        has_untracked_attribute(power, "ratedPowerW"),
        "power.untracked must contain an entry with attribute \"ratedPowerW\"\n{}",
        pretty(power)
    );
    assert_eq!(
        val["ok"],
        false,
        "top-level ok must be false\n{}",
        pretty(&val)
    );
}

// (b) Same as (a) with --strict: exit code must be 1.
#[test]
fn budget_strict_exits_nonzero_water_heater() {
    let fixture = fixture_path("water_heater_r1.sysml");
    let (code, val, stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "100",
        "--strict",
    ]);
    assert_eq!(
        code,
        Some(1),
        "budget --strict must exit 1 when ok is false\nstdout:\n{}\nstderr: {stderr}",
        pretty(&val)
    );
}

// (c) Same as (a) on ventilation: two 170 W fans with `ratedPowerW`.
#[test]
fn budget_does_not_pass_unrecognised_watts_ventilation() {
    let fixture = fixture_path("ventilation_r1.sysml");
    let (_code, val, _stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "100",
    ]);
    let power = &val["power"];
    assert_ne!(
        power["status"],
        "pass",
        "false PASS: power.status must not be \"pass\" for untracked fan watts\n{}",
        pretty(&val)
    );
    assert_eq!(
        power["status"],
        "incomplete",
        "power.status must be \"incomplete\"\n{}",
        pretty(&val)
    );
    assert!(
        has_untracked_attribute(power, "ratedPowerW"),
        "power.untracked must contain an entry with attribute \"ratedPowerW\"\n{}",
        pretty(power)
    );
    assert_eq!(
        val["ok"],
        false,
        "top-level ok must be false\n{}",
        pretty(&val)
    );
}

// (d) Over all 12 trial-3 models: a model with `[W]` quantities must never
// silently pass a power budget with zero counted power.
#[test]
fn budget_never_silently_passes_on_any_trial_model() {
    let mut violating: Vec<&str> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    for name in TRIAL3_FIXTURES {
        let path = fixture_path(name);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read fixture {}: {e}", path.display()));
        if !text.contains("[W]") {
            continue;
        }
        let (_code, val, _stderr) = run_json(&[
            "budget",
            "--files",
            path.to_str().unwrap(),
            "--max-power-w",
            "1000000000",
        ]);
        let power = &val["power"];
        let total = power["total"].as_f64();
        // The contract requires a string `status` on every domain. A missing
        // status, or "pass", on a zero-total [W] model is a silent pass.
        let status_is_not_pass = power["status"].as_str().is_some_and(|s| s != "pass");
        if total == Some(0.0) && !status_is_not_pass {
            violating.push(name);
            details.push(format!(
                "{name}: power.total = 0 with [W] present, but power.status = {} (expected a string other than \"pass\")\n{}",
                power["status"],
                pretty(power)
            ));
        } else if total.is_none() {
            violating.push(name);
            details.push(format!(
                "{name}: power.total missing or not a number\n{}",
                pretty(power)
            ));
        }
    }
    assert!(
        violating.is_empty(),
        "silent false PASS on {} trial-3 fixture(s): {}\n\n{}",
        violating.len(),
        violating.join(", "),
        details.join("\n---\n")
    );
}

// (e) P3: a model with no variations and no recognised requirements is
// not_applicable, never "feasible: false".
#[test]
fn refute_empty_problem_is_not_applicable() {
    let fixture = fixture_path("water_heater_r1.sysml");
    let (_code, val, _stderr) = run_json(&["refute", "--files", fixture.to_str().unwrap()]);
    assert_eq!(
        val["status"],
        "not_applicable",
        "refute status must be \"not_applicable\" for an empty problem\n{}",
        pretty(&val)
    );
    assert!(
        val["feasible"].is_null(),
        "refute.feasible must be JSON null when not_applicable (got {})\n{}",
        val["feasible"],
        pretty(&val)
    );
}

// (f) trade-study with no #[sysml::variation] is not_applicable.
#[test]
fn trade_study_without_variations_is_not_applicable() {
    let fixture = fixture_path("water_heater_r1.sysml");
    let (_code, val, _stderr) = run_json(&["trade-study", "--files", fixture.to_str().unwrap()]);
    assert_eq!(
        val["status"],
        "not_applicable",
        "trade-study status must be \"not_applicable\" when there are no variations\n{}",
        pretty(&val)
    );
}

// (g) Guard against over-correction: the built-in dishwasher is within a
// very large power budget and must still pass.
#[test]
fn budget_on_builtin_dishwasher_still_passes() {
    let (_code, val, _stderr) = run_json(&[
        "budget",
        "--model",
        "dishwasher",
        "--max-power-w",
        "1000000",
    ]);
    assert_eq!(
        val["ok"],
        true,
        "built-in dishwasher must still pass a 1 MW budget (ok = true)\n{}",
        pretty(&val)
    );
}

// (h) C1.6: budget rolls up over part usages. One fan definition used twice plus a `[2]`
// heater bank totals 2 x 170 W + 2 x 50 W = 440 W (it used to count each definition once:
// 220 W, a silent under-count that passed a 400 W limit).
#[test]
fn budget_counts_each_usage_instance_and_multiplicity() {
    let fixture = workspace_root()
        .join("tests")
        .join("fixtures")
        .join("budget_multiplicity")
        .join("two_fans.sysml");
    let (code, val, _stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "400",
        "--strict",
    ]);
    assert_eq!(val["rollup"], "usage_tree", "{}", pretty(&val));
    assert_eq!(
        val["roots"],
        serde_json::json!(["VentilationUnit"]),
        "{}",
        pretty(&val)
    );
    assert_eq!(
        val["power"]["total"].as_f64(),
        Some(440.0),
        "{}",
        pretty(&val)
    );
    assert_eq!(val["power"]["contributors"], 4, "{}", pretty(&val));
    assert_eq!(val["power"]["status"], "fail", "{}", pretty(&val));
    assert_eq!(val["mass"]["total"].as_f64(), Some(5.0), "{}", pretty(&val));
    assert!(val["power"]["uninstantiated"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(code, Some(1), "--strict must exit 1 on fail");

    let (code, val, _stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "500",
        "--strict",
    ]);
    assert_eq!(val["power"]["status"], "pass", "{}", pretty(&val));
    assert_eq!(code, Some(0));
}

// (i) C1.6 on a trial-3 model: ventilation_r2 has supply and exhaust fans of one
// `EcFanMotor` definition (170 W each): 340 W, not 170 W.
#[test]
fn budget_ventilation_two_identical_fans_total_twice() {
    let fixture = fixture_path("ventilation_r2.sysml");
    let (_code, val, _stderr) = run_json(&[
        "budget",
        "--files",
        fixture.to_str().unwrap(),
        "--max-power-w",
        "300",
    ]);
    assert_eq!(
        val["power"]["total"].as_f64(),
        Some(340.0),
        "{}",
        pretty(&val)
    );
    assert_eq!(val["power"]["status"], "fail", "{}", pretty(&val));
}

// (j) C2.1: `audit` reports each requirement's constraint evaluated on the IR: trial-3
// requirements compare unmeasured evidence (or a TBD limit) -> `unknown` with the reason,
// never a guessed pass; the dishwasher's requirements all evaluate to `pass`.
#[test]
fn audit_reports_three_valued_requirement_evaluations() {
    let fixture = fixture_path("ventilation_r1.sysml");
    let (_code, val, _stderr) = run_json(&["audit", "--files", fixture.to_str().unwrap()]);
    let evals = val["requirement_evaluations"]
        .as_array()
        .expect("requirement_evaluations");
    assert_eq!(
        evals.len(),
        4,
        "{}",
        pretty(&val["requirement_evaluations"])
    );
    for e in evals {
        assert_eq!(e["verdict"], "unknown", "{}", pretty(e));
        let reasons = e["constraints"][0]["reasons"].to_string();
        assert!(
            reasons.contains("evidence without a value"),
            "{}",
            pretty(e)
        );
    }
    let hrv3 = evals
        .iter()
        .find(|e| e["requirement"].as_str().unwrap().starts_with("HRV-3"))
        .unwrap();
    assert!(hrv3["constraints"][0]["reasons"]
        .to_string()
        .contains("tbd_value"));

    let (_code, val, _stderr) = run_json(&["audit", "--model", "dishwasher"]);
    let evals = val["requirement_evaluations"].as_array().unwrap();
    assert_eq!(evals.len(), 4);
    assert!(
        evals.iter().all(|e| e["verdict"] == "pass"),
        "{}",
        pretty(&val["requirement_evaluations"])
    );
}

// C3.0b (owner decision): `audit --strict` fails on an `error` requirement evaluation only.
fn gating_fixture(name: &str) -> PathBuf {
    workspace_root()
        .join("tests")
        .join("fixtures")
        .join("audit_gating")
        .join(name)
}

#[test]
fn strict_audit_fails_on_requirement_evaluation_error() {
    let f = gating_fixture("eval_error.sysml");
    let (code, val, _) = run_json(&[
        "audit",
        "--files",
        f.to_str().unwrap(),
        "--stdlib",
        "--strict",
    ]);
    assert_eq!(code, Some(1), "{}", pretty(&val));
    assert_eq!(val["ok"], false);
    // The OMG validator alone accepts the file: only the evaluator gate fails it.
    assert_eq!(val["validation_warnings"], 0, "{}", pretty(&val));
    let findings = val["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["rule"] == "requirement-evaluation-error" && f["severity"] == "error"),
        "{}",
        pretty(&val)
    );
    let evals = val["requirement_evaluations"].as_array().unwrap();
    let verdict = |id: &str| {
        let of = |e: &&serde_json::Value| e["requirement"].as_str().unwrap().starts_with(id);
        evals.iter().find(of).unwrap()["verdict"].clone()
    };
    assert_eq!(verdict("GATE-002"), "pass");
    assert_eq!(verdict("GATE-003"), "error");
    // Without --strict the same finding is a warning and the audit passes.
    let (code, val, _) = run_json(&["audit", "--files", f.to_str().unwrap(), "--stdlib"]);
    assert_eq!(code, Some(0), "{}", pretty(&val));
    assert!(val["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["rule"] == "requirement-evaluation-error" && f["severity"] == "warning"));
}

#[test]
fn strict_audit_reports_fail_and_unknown_verdicts_without_failing() {
    let f = gating_fixture("eval_fail_unknown.sysml");
    let (code, val, _) = run_json(&[
        "audit",
        "--files",
        f.to_str().unwrap(),
        "--stdlib",
        "--strict",
    ]);
    assert_eq!(code, Some(0), "{}", pretty(&val));
    let verdicts: Vec<&str> = val["requirement_evaluations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["verdict"].as_str().unwrap())
        .collect();
    assert_eq!(verdicts, ["fail", "unknown"]);
}

#[test]
fn trial3_fixtures_have_no_requirement_evaluation_errors() {
    for name in TRIAL3_FIXTURES {
        let f = fixture_path(name);
        let (_, val, _) = run_json(&["audit", "--files", f.to_str().unwrap()]);
        let errs: Vec<_> = val["requirement_evaluations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["verdict"] == "error")
            .collect();
        assert!(errs.is_empty(), "{name}: {errs:?}");
    }
}
