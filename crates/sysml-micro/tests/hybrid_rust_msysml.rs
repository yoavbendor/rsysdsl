//! Phase 3 tests: multi-instance state machines, parameterized event payloads, and
//! `.msysml -> Rust DSL` generation used by `sysml_micro_macro::include_msysml!`.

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
    let rust_src = session.emit_rust();
    assert!(rust_src.contains("Pump"), "{rust_src}");
    assert!(rust_src.contains("Station"), "{rust_src}");
}
