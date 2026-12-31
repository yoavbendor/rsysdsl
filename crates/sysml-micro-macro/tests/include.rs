//! What `include_msysml!` makes of a file is Rust that compiles, and the same model.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;

use sysml_ir::Model;
use sysml_micro::{compile_ir_to_wasm, MicroSession, WasmLayout, WasmRunner};

mod cooler {
    sysml_micro_macro::include_msysml!("tests/models/cooler.msysml");
}

mod units {
    sysml_micro_macro::include_msysml!("tests/models/units.msysml");
}

mod heaters {
    sysml_micro_macro::include_msysml!("tests/models/heaters.msysml");
}

/// Larger ones: they compile, pass the checks that come with each, and run alike.
mod larger {
    pub mod pumps {
        sysml_micro_macro::include_msysml!("../sysml-micro/tests/fixtures/dual_pumps.msysml");
    }
    pub mod thermal {
        sysml_micro_macro::include_msysml!("../sysml-micro/tests/fixtures/thermal_safety.msysml");
    }
    pub mod tools {
        sysml_micro_macro::include_msysml!("../sysml-micro/tests/fixtures/power_tools_line.msysml");
    }
}

type Values = BTreeMap<String, f64>;

/// The values of the design, the modes and which requirements hold, after 8 s with
/// each event at 1 s.
fn after_a_run(model: &Model) -> (Values, BTreeMap<String, i32>, Values) {
    let program = compile_ir_to_wasm(model);
    let layout: &WasmLayout = &program.layout;
    assert!(layout.problems.is_empty(), "{:?}", layout.problems);
    let mut vm = WasmRunner::new(&program.bytes, 50_000_000).unwrap();
    vm.call_void("init_defaults").unwrap();
    for step in 0..80 {
        if step == 10 {
            for (machine, event) in layout
                .states
                .keys()
                .flat_map(|m| layout.events.values().map(move |e| (m, *e)))
            {
                vm.call_i32_i32(&format!("step_state_{machine}"), event)
                    .unwrap();
            }
        }
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    let attrs = layout.attrs.iter().chain(&layout.instances);
    let values = attrs.map(|(name, at)| (name.clone(), vm.read_f64(*at).unwrap()));
    let values = values.collect();
    let modes = layout.states.iter();
    let modes = modes.map(|(name, at)| (name.clone(), vm.read_i32(*at).unwrap()));
    let modes = modes.collect();
    let names = layout.exports.iter().filter(|e| e.starts_with("req_"));
    let holds = names.map(|name| (name.clone(), f64::from(vm.call_i32(name).unwrap())));
    let holds = holds.collect();
    (values, modes, holds)
}

fn read(text: &str) -> Model {
    let mut session = MicroSession::new();
    let report = session.apply_patch(text, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
    session.sysml_model()
}

#[test]
fn the_cooler_runs_alike_in_both_forms() {
    let own = after_a_run(&read(include_str!("models/cooler.msysml")));
    assert_eq!(after_a_run(&cooler::sysml_model()), own);
    // On at 1 s for 5 s, and 50 K less by a factor of e in 10 s.
    assert_eq!(own.1["FanMode"], 0);
    assert!((own.0["Plate::temp"] - (300.0 + 50.0 * (-0.8_f64).exp())).abs() < 1e-4);
}

#[test]
fn the_heaters_run_alike_in_both_forms() {
    let own = after_a_run(&read(include_str!("models/heaters.msysml")));
    assert_eq!(after_a_run(&heaters::sysml_model()), own);
    // 100 W and 200 W into 100 J/K for 7 s; 300 W are more than 250 W.
    assert!((own.0["Heater::temp"] - 307.0).abs() < 1e-6);
    assert!((own.0["Strong::temp"] - 314.0).abs() < 1e-6);
    assert_eq!((own.2["req_Cool"], own.2["req_Power"]), (0.0, 0.0));
}

/// The law wants W and J/K, and the tank has kW, kJ/K, g and a loss in another unit than its power.
#[test]
fn a_law_in_other_units_than_the_part_gives_the_same_in_both_forms() {
    let own = after_a_run(&read(include_str!("models/units.msysml")));
    let rust = after_a_run(&units::sysml_model());
    // (1 kW - 400 W + 2 * 100 W - 200 W) / (2 kJ/K) for 8 s.
    assert!((own.0["Tank::temp"] - 302.4).abs() < 1e-9, "{own:?}");
    // 0.25 kg in a second, of 500 g.
    assert!((own.0["Tank::mass"] - 2500.0).abs() < 1e-9, "{own:?}");
    for name in ["Tank::temp", "Tank::mass"] {
        assert!(
            (own.0[name] - rust.0[name]).abs() < 1e-9,
            "{name}: {rust:?}"
        );
    }
}

#[test]
fn the_larger_ones_run_alike_in_both_forms() {
    let pumps = include_str!("../../sysml-micro/tests/fixtures/dual_pumps.msysml");
    let thermal = include_str!("../../sysml-micro/tests/fixtures/thermal_safety.msysml");
    for (text, rust) in [
        (pumps, larger::pumps::sysml_model()),
        (thermal, larger::thermal::sysml_model()),
    ] {
        assert_eq!(after_a_run(&read(text)), after_a_run(&rust));
    }
}

/// The guide shows the same model: whoever changes it there changes it here.
#[test]
fn the_cooler_is_that_of_the_guide() {
    let guide = include_str!("../../../docs/MSYSML.md");
    let (_, after) = guide.split_once("```msysml\n").unwrap();
    let (model, _) = after.split_once("```").unwrap();
    assert_eq!(model, include_str!("models/cooler.msysml"));
}
