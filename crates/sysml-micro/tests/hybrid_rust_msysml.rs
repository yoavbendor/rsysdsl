//! Phase 3 tests: multi-instance state machines, parameterized event payloads, and
//! `.msysml -> Rust DSL` generation used by `sysml_micro_macro::include_msysml!`.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use sysml_micro::{validate_wasm_bytes, MicroSession, WasmRunner};

#[test]
fn multi_instance_parts_get_independent_state_machines_and_payload_guards() {
    let src = include_str!("fixtures/dual_pumps.msysml");
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);

    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    assert!(
        compiled.layout.states.len() == 2,
        "expected 2 independent PumpMode machines, got {:?}",
        compiled.layout.states
    );
    let mut vm = WasmRunner::new(&compiled.bytes, 5_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();

    let start_id = compiled.layout.events["Start"];
    let level_off = compiled.layout.attrs["Start::level"];
    let left_power = compiled.layout.instances["Station::left::power"];
    let right_power = compiled.layout.instances["Station::right::power"];

    // Low event payload keeps both pumps Off.
    vm.write_f64(level_off, 0.2).unwrap();
    for m in compiled.layout.states.keys() {
        vm.call_i32_i32(&format!("step_state_{m}"), start_id)
            .unwrap();
    }
    assert_eq!(vm.read_f64(left_power).unwrap(), 0.0);
    assert_eq!(vm.read_f64(right_power).unwrap(), 0.0);

    // Stepping ONLY the left machine with level=0.9 turns left On while right stays Off.
    vm.write_f64(level_off, 0.9).unwrap();
    let left_machine = compiled
        .layout
        .states
        .keys()
        .find(|k| k.contains("left"))
        .unwrap();
    vm.call_i32_i32(&format!("step_state_{left_machine}"), start_id)
        .unwrap();
    assert_eq!(vm.read_f64(left_power).unwrap(), 100.0);
    assert_eq!(vm.read_f64(right_power).unwrap(), 0.0);
}

#[test]
fn emit_rust_produces_nonempty_hybrid_bridge_source() {
    let src = include_str!("fixtures/dual_pumps.msysml");
    let mut session = MicroSession::new();
    assert!(session.apply_patch(src, false).ok);
    let (rust_src, dropped) = session.emit_rust();
    assert!(dropped.is_empty(), "{dropped:#?}");
    assert!(rust_src.contains("Pump"), "{rust_src}");
    assert!(rust_src.contains("Station"), "{rust_src}");
}

#[test]
fn part_parameter_rate_of_law_compiles_and_integrates_in_wasm() {
    let sysml = r#"
package ThermalLawTest {
    private import ScalarValues::*;
    private import SI::*;
    part def Tank {
        attribute temp : Real = 310.0 [K];
        attribute ambient : Real = 295.0 [K];
        attribute heatIn : Real = 800.0 [W];
        attribute coolingCoeff : Real = 20.0 [W/K];
        attribute capacity : Real = 500.0 [J/K];
    }
    calc def tankTempRate {
        @LawMetadata::RateOf { feature = "Tank::temp"; }
        in tank : Tank;
        return result : Real = (tank.heatIn - tank.coolingCoeff * (tank.temp - tank.ambient)) / tank.capacity;
    }
}
"#;
    let lifted = sysml_lift::lift_sysml_units(&[("thermal.sysml".into(), sysml.into())]);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let compiled = sysml_micro::compile_ir_to_wasm(&lifted.model);
    assert!(
        compiled.layout.problems.is_empty(),
        "unexpected not_simulated problems: {:?}",
        compiled.layout.problems
    );
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    let mut vm = WasmRunner::new(&compiled.bytes, 5_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();
    for _ in 0..200 {
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    let temp = vm.read_f64(compiled.layout.attrs["Tank::temp"]).unwrap();
    let exact = 335.0 - 25.0 * (-0.8_f64).exp();
    assert!(
        (temp - exact).abs() < 0.01,
        "expected {exact:.4} K at t=20s, got {temp:.4} K"
    );
}

#[test]
fn child_part_attribute_rate_of_law_compiles_and_integrates() {
    let sysml = r#"
package ChildLawTest {
    private import ScalarValues::*;
    private import SI::*;
    part def Heater {
        attribute power : Real = 100.0 [W];
    }
    part def Loop {
        part heater : Heater;
        attribute temp : Real = 300.0 [K];
        attribute capacity : Real = 200.0 [J/K];
    }
    calc def loopHeatRate {
        @LawMetadata::RateOf { feature = "Loop::temp"; }
        in l : Loop;
        return result : Real = l.heater.power / l.capacity;
    }
}
"#;
    let lifted = sysml_lift::lift_sysml_units(&[("child_law.sysml".into(), sysml.into())]);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let compiled = sysml_micro::compile_ir_to_wasm(&lifted.model);
    assert!(
        compiled.layout.problems.is_empty(),
        "unexpected not_simulated: {:?}",
        compiled.layout.problems
    );
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    let mut vm = WasmRunner::new(&compiled.bytes, 5_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();
    for _ in 0..10 {
        vm.call_f64_void("rk4_step", 0.5).unwrap();
    }
    let temp = vm.read_f64(compiled.layout.attrs["Loop::temp"]).unwrap();
    assert!((temp - 302.5).abs() < 1e-6, "expected 302.5 K, got {temp}");
}
