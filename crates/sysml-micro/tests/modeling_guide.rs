//! The model in `docs/MSYSML.md` passes OMG audit and executes in `wasmi`.

use sysml_micro::{validate_wasm_bytes, MicroSession, WasmRunner};

#[test]
fn docs_msysml_guide_example_audits_and_runs() {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```msysml\n").unwrap();
    let (model, _) = after.split_once("```").unwrap();
    let mut session = MicroSession::new();
    let report = session.apply_patch(model, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    assert!(report.stdlib_audited);

    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    let mut vm = WasmRunner::new(&compiled.bytes, 50_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();
    let start_id = compiled.layout.events["Start"];
    let state_off = compiled.layout.states["FanMode"];
    for step in 0..100 {
        if step == 10 {
            for s in compiled.layout.states.keys() {
                vm.call_i32_i32(&format!("step_state_{s}"), start_id)
                    .unwrap();
            }
        }
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    assert_eq!(vm.read_i32(state_off).unwrap(), 0);
    let temp = vm.read_f64(compiled.layout.attrs["Plate::temp"]).unwrap();
    assert!(
        (temp - (300.0 + 50.0 / std::f64::consts::E)).abs() < 1e-3,
        "{temp}"
    );
}
