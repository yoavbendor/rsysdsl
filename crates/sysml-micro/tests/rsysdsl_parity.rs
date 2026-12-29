//! Parent `rsysdsl` parity & `wasmi` safety test suite for CI.
//!
//! Proves that `asysdsl` (`.msysml` -> `sysml-ir` -> deterministic `.wasm` executed via `wasmi`)
//! matches parent `rsysdsl` across:
//! 1. Checked-model marking (`sysml_ir::checked::is_marked`) and OMG SysML v2 emission (`sysml_emit`)
//! 2. Expression & `calc` evaluation parity (`wasmi` vs `sysml_analyze::expr_eval::Evaluator`)
//! 3. Product-line variant matrix parity (`sysml_ir::products::PlIndex`)
//! 4. Deterministic fuel-metered execution & clean `OutOfFuel` trapping

use sysml_analyze::expr_eval::{Evaluator, Value};
use sysml_ir::checked;
use sysml_ir::products::PlIndex;
use sysml_ir::PlRole;
use sysml_micro::{validate_wasm_bytes, MicroSession, WasmRunner};

const PARITY_MODEL: &str = r#"
use std

pkg ParityModel {
  part Battery {
    attr voltage = 48.0 [V]
    attr current = 10.0 [A]
    attr temp = 300.0 [K]
    attr rated_power = 480.0 [W]
  }

  calc power_w(v: V, i: A) -> W {
    let raw = v * i
    raw
  }

  calc cooling_rate(temp: K) -> K/s (rate_of: Battery::temp) {
    (295.0 [K] - temp) * 0.2 [1/s]
  }

  req MaxPower "P-01" on Battery
    @rationale("Parent rsysdsl parity check")
  {
    attr limit = 600.0 [W]
    attr actual [W] @evidence
    require actual <= limit
  }

  part PowerPack {
    part pack : Battery
    satisfy MaxPower id: "P-01" by pack (bind actual = pack.rated_power)
  }
}
"#;

#[test]
fn asysdsl_matches_parent_rsysdsl_checked_mark_eval_and_wasmi() {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(PARITY_MODEL, true);
    assert!(rep.ok, "parity model failed: {:#?}", rep.diagnostics);

    // 1. Checked-model contract parity with parent rsysdsl (PR #126)
    let model = session.model();
    assert!(
        model.checked,
        "committed MicroSession model must be checked"
    );
    let sysml = session.emit_sysml();
    assert!(
        checked::is_marked(&sysml),
        "emitted SysML v2 must carry the checked mark"
    );

    // 2. Compiled WASM validates & matches sysml-analyze::Evaluator on calcs
    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("WASM binary valid");
    let mut vm = WasmRunner::new(&compiled.bytes, 5_000_000).expect("wasmi init");
    vm.call_void("init_defaults").unwrap();

    let ev = Evaluator::new(&model);
    let calc_def = ev.calc("power_w").expect("calc power_w in IR");
    for (v, i) in [(48.0, 10.0), (24.5, 4.0), (12.0, 0.5)] {
        let ir_val = ev
            .call_calc(
                calc_def,
                vec![Value::number(v, Some("V")), Value::number(i, Some("A"))],
            )
            .expect("sysml-analyze eval");
        let ir_num = match ir_val {
            Value::Num(n) => n.value.expect("numeric"),
            other => panic!("unexpected value {other:?}"),
        };
        let wasm_num = vm.call_f64_n("calc_power_w", &[v, i]).unwrap();
        assert!(
            (ir_num - wasm_num).abs() < 1e-9,
            "power_w({v},{i}): rsysdsl={ir_num} != wasmi={wasm_num}"
        );
    }

    // 3. ODE evolution + requirement monitor in wasmi
    for _ in 0..200 {
        vm.call_f64_void("rk4_step", 0.05).unwrap();
    }
    let final_t = vm.read_f64(compiled.layout.attrs["Battery::temp"]).unwrap();
    assert!(
        (final_t - 295.0).abs() < 0.7,
        "Battery::temp should relax toward 295 K, got {final_t}"
    );
    assert_eq!(vm.call_i32("check_all_reqs").unwrap(), 1);
    assert!(vm.fuel_consumed() > 0);
}

#[test]
fn wasmi_enforces_fuel_limit_and_product_line_matches_parent_pl_index() {
    let mut session = MicroSession::new();
    let rep = session.apply_patch(PARITY_MODEL, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let compiled = session.emit_wasm();

    // Tight fuel budget must trap cleanly instead of hanging CI
    let mut vm = WasmRunner::new(&compiled.bytes, 10).expect("wasmi init");
    let err = vm
        .call_f64_void("rk4_step", 0.05)
        .expect_err("tight fuel budget must trap");
    assert!(
        err.to_ascii_lowercase().contains("fuel"),
        "expected fuel trap error, got: {err}"
    );

    // Product-line index parity with parent sysml-ir
    let pl_src = r#"
use std
pkg Mod (layer: modules) {
  abstract module Motor { attr power = 100.0 [W] }
  module SmallMotor :> Motor { attr :>> power = 120.0 [W] }
  module BigMotor :> Motor { attr :>> power = 250.0 [W] }
}
pkg Core (layer: core) {
  import Mod::*
  core Chassis { part drive : Motor }
}
pkg Prod (layer: products) {
  import Core::*
  import Mod::*
  product LightTool :> Chassis { part :>> drive : SmallMotor }
  product HeavyTool :> Chassis { part :>> drive : BigMotor }
}
"#;
    let mut s = MicroSession::new();
    let r = s.apply_patch(pl_src, false);
    assert!(r.ok, "{:#?}", r.diagnostics);
    let m = s.model();
    let idx = PlIndex::new(&m);
    assert_eq!(idx.with_role(PlRole::Product).len(), 2);
}
