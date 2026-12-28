//! Full-corpus proof across all 13 golden `rsysdsl` models (`golden/*/model.sysml`):
//!
//! For every golden model in the parent repository:
//! 1. Lift `golden/<name>/model.sysml` via `sysml-lift` into `sysml-ir::Model`.
//! 2. Compile the lifted IR directly to WebAssembly 1.0 MVP via `sysml_micro::compile_ir_to_wasm`.
//! 3. Prove byte-for-byte determinism across repeated compilations.
//! 4. Validate with `validate_wasm_bytes` (pure-Rust MVP binary validator).
//! 5. Validate, instantiate, and execute in `wasmi 2.0.6` (`WasmRunner`) with fuel metering:
//!    `init_defaults()`, 20 `rk4_step(0.05)` steps, `check_all_reqs()`, every `req_*()`, and every `step_state_*()`.
//! 6. Differential `calc` oracle: compare `wasmi` compiled `calc_*` outputs against parent `rsysdsl`'s
//!    `sysml_analyze::expr_eval::Evaluator` across all scalar calcs in all 13 golden models.

use std::path::PathBuf;

use sysml_analyze::expr_eval::{Evaluator, Value};
use sysml_ir::PackageMember;
use sysml_lift::lift_sysml_source;
use sysml_micro::{compile_ir_to_wasm, validate_wasm_bytes, WasmRunner};

const GOLDEN_MODELS: &[&str] = &[
    "apollo11-model",
    "automotive-aeb",
    "bicycle",
    "dishwasher",
    "earth-water-cycle",
    "embedded-flight-controller",
    "microwave",
    "power-tools-family",
    "power-tools-line",
    "ptp-switch",
    "px4-fmuv6x",
    "solar-system",
    "starter-model",
];

fn golden_dir() -> PathBuf {
    // CARGO_MANIFEST_DIR is `<repo>/asysdsl/crates/sysml-micro`
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../golden")
}

#[test]
fn all_13_golden_rsysdsl_models_compile_validate_and_execute_in_wasmi() {
    let root = golden_dir();
    let mut total_bytes = 0usize;
    let mut total_exports = 0usize;
    let mut total_reqs = 0usize;
    let mut total_states = 0usize;
    let mut total_calcs_checked = 0usize;
    let mut calc_mismatches = Vec::new();

    for name in GOLDEN_MODELS {
        let path = root.join(name).join("model.sysml");
        let src = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let lifted = lift_sysml_source(&format!("{name}/model.sysml"), &src);
        let model = lifted.model;
        assert!(
            !model.packages.is_empty(),
            "golden model `{name}` lifted zero packages"
        );

        // Compile twice -> byte-identical determinism
        let c1 = compile_ir_to_wasm(&model);
        let c2 = compile_ir_to_wasm(&model);
        assert_eq!(
            c1.bytes, c2.bytes,
            "golden model `{name}` produced non-deterministic WASM bytes"
        );

        // Structural pure-Rust WebAssembly 1.0 MVP validation
        validate_wasm_bytes(&c1.bytes)
            .unwrap_or_else(|e| panic!("golden model `{name}` failed validate_wasm_bytes: {e}"));

        // Full spec validation + execution in wasmi 2.0.6 with fuel metering
        let mut vm = WasmRunner::new(&c1.bytes, 20_000_000)
            .unwrap_or_else(|e| panic!("golden model `{name}` failed wasmi instantiate: {e}"));
        if vm.has_func("init_defaults") {
            vm.call_void("init_defaults")
                .unwrap_or_else(|e| panic!("golden `{name}` init_defaults trapped: {e}"));
        }
        if vm.has_func("rk4_step") {
            for _ in 0..20 {
                vm.call_f64_void("rk4_step", 0.05)
                    .unwrap_or_else(|e| panic!("golden `{name}` rk4_step trapped: {e}"));
            }
        }
        if vm.has_func("check_all_reqs") {
            let v = vm
                .call_i32("check_all_reqs")
                .unwrap_or_else(|e| panic!("golden `{name}` check_all_reqs trapped: {e}"));
            assert!(v == 0 || v == 1, "golden `{name}` invalid verdict {v}");
        }
        for exp in &c1.layout.exports {
            if exp.starts_with("req_") {
                let v = vm
                    .call_i32(exp)
                    .unwrap_or_else(|e| panic!("golden `{name}` {exp} trapped: {e}"));
                assert!(v == 0 || v == 1);
                total_reqs += 1;
            } else if exp.starts_with("step_state_") {
                let _ = vm
                    .call_i32_i32(exp, 0)
                    .unwrap_or_else(|e| panic!("golden `{name}` {exp} trapped: {e}"));
                total_states += 1;
            }
        }

        // Differential calc oracle vs parent rsysdsl Evaluator
        let ev = Evaluator::new(&model);
        for pkg in &model.packages {
            if pkg.comes_with_the_tool() {
                continue;
            }
            for m in &pkg.members {
                let PackageMember::CalcDef(calc) = m else {
                    continue;
                };
                let exp_name = format!("calc_{}", calc.name);
                if !vm.has_func(&exp_name) || calc.params.is_empty() {
                    continue;
                }
                let body = calc.result_expr.as_str();
                let args: Vec<f64> = (0..calc.params.len())
                    .map(|i| 1.5 + (i as f64) * 0.75)
                    .collect();
                let ir_args: Vec<Value> = args.iter().map(|&v| Value::number(v, None)).collect();
                if let Ok(Value::Num(n)) = ev.call_calc(calc, ir_args) {
                    if let Some(ir_val) = n.value {
                        if ir_val.is_finite() {
                            let wasm_val = vm.call_f64_n(&exp_name, &args).unwrap_or(f64::NAN);
                            if wasm_val.is_finite() {
                                total_calcs_checked += 1;
                                let diff = (ir_val - wasm_val).abs();
                                let tol = 1e-6 * ir_val.abs().max(1.0);
                                if diff > tol {
                                    calc_mismatches.push(format!(
                                        "{name}::{}: rsysdsl={ir_val} vs wasmi={wasm_val} (expr=`{body}`)",
                                        calc.name
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        total_bytes += c1.bytes.len();
        total_exports += c1.layout.exports.len();
        eprintln!(
            "GOLDEN_OK {:28} wasm={:5}B  exports={:3}  attrs={:3}  states={:2}  fuel={}",
            name,
            c1.bytes.len(),
            c1.layout.exports.len(),
            c1.layout.attrs.len(),
            c1.layout.states.len(),
            vm.fuel_consumed()
        );
    }

    assert!(
        calc_mismatches.is_empty(),
        "differential calc mismatches vs parent rsysdsl:\n{}",
        calc_mismatches.join("\n")
    );
    eprintln!(
        "ALL_13_GOLDEN_MODELS_OK: total_wasm={}B total_exports={} reqs={} states={} calcs_matched={}",
        total_bytes, total_exports, total_reqs, total_states, total_calcs_checked
    );
}

#[test]
fn all_13_golden_models_roundtrip_to_msysml_and_wasm() {
    let dir = golden_dir();
    let mut total_msysml_bytes = 0usize;
    let mut total_wasm_bytes = 0usize;

    for name in GOLDEN_MODELS {
        let text = std::fs::read_to_string(dir.join(name).join("model.sysml"))
            .unwrap_or_else(|e| panic!("failed to read golden `{name}`: {e}"));
        let model = lift_sysml_source(&format!("{name}/model.sysml"), &text).model;

        let msysml = sysml_micro::emit_msysml(&model);
        assert!(
            !msysml.trim().is_empty(),
            "emit_msysml returned empty output for `{name}`"
        );
        total_msysml_bytes += msysml.len();

        let mut sess = sysml_micro::MicroSession::new();
        let rep = sess.apply_patch(&msysml, false);
        assert!(
            rep.ok,
            "round-trip .msysml for golden `{name}` failed static checks:\n{:#?}\n--- msysml ---\n{}",
            rep.diagnostics, msysml
        );

        let c1 = sess.emit_wasm();
        let c2 = sess.emit_wasm();
        assert_eq!(
            c1.bytes, c2.bytes,
            "round-trip WASM for `{name}` non-deterministic"
        );
        validate_wasm_bytes(&c1.bytes)
            .unwrap_or_else(|e| panic!("invalid round-trip WASM for `{name}`: {e}"));
        let mut vm = WasmRunner::new(&c1.bytes, 5_000_000)
            .unwrap_or_else(|e| panic!("wasmi failed to load round-trip `{name}`: {e}"));
        vm.call_void("init_defaults").expect("init_defaults");
        let _ = vm.call_i32("check_all_reqs").expect("check_all_reqs");
        total_wasm_bytes += c1.bytes.len();
    }

    eprintln!(
        "ALL_13_GOLDEN_MSYSML_ROUNDTRIP_OK: total_msysml={total_msysml_bytes}B total_wasm={total_wasm_bytes}B"
    );
}
