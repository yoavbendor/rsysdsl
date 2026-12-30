//! Tests for the 7-stage progressive E-Bike SysML v2 curriculum (`examples/ebike/`).

use sysml_analyze::design_space::{ConstraintSource, DesignSpace, SpaceOptions};
use sysml_analyze::trade_study::{run_trade_study_with, TradeOptions};
use sysml_ir::Verdict;
use sysml_micro::{validate_wasm_bytes, MicroSession, WasmRunner};

const STAGES: &[(&str, &str)] = &[
    (
        "01_parts",
        include_str!("../../../examples/ebike/01_parts.msysml"),
    ),
    (
        "02_ports",
        include_str!("../../../examples/ebike/02_ports.msysml"),
    ),
    (
        "03_requirements",
        include_str!("../../../examples/ebike/03_requirements.msysml"),
    ),
    (
        "04_functions",
        include_str!("../../../examples/ebike/04_functions.msysml"),
    ),
    (
        "05_states_physics",
        include_str!("../../../examples/ebike/05_states_physics.msysml"),
    ),
    (
        "06_trade_study",
        include_str!("../../../examples/ebike/06_trade_study.msysml"),
    ),
    (
        "07_change_impact",
        include_str!("../../../examples/ebike/07_change_impact.msysml"),
    ),
];

fn load_checked(name: &str, src: &str, audit: bool) -> MicroSession {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, audit);
    assert!(report.ok, "{name} failed: {:#?}", report.diagnostics);
    assert_eq!(
        report.warning_count, 0,
        "{name} emitted warnings: {:#?}",
        report.diagnostics
    );
    if audit {
        assert!(report.stdlib_audited, "{name} was not stdlib-audited");
    }
    session
}

#[test]
fn all_seven_ebike_stages_compile_without_warnings_and_audit_key_layers() {
    for &(name, src) in STAGES {
        let audit = matches!(name, "04_functions" | "06_trade_study" | "07_change_impact");
        let session = load_checked(name, src, audit);
        if name == "04_functions" {
            let sysml = session.emit_sysml();
            assert!(sysml.contains("first start;"), "{sysml}");
            assert!(sysml.contains("then action senseTorque;"), "{sysml}");
            assert!(sysml.contains("then action computeCurrent;"), "{sysml}");
            assert!(sysml.contains("then action supplyPower;"), "{sysml}");
            assert!(sysml.contains("then action driveMotor;"), "{sysml}");
            assert!(sysml.contains("then done;"), "{sysml}");
            assert!(
                sysml.contains("allocate ProvideAssist.senseTorque to controller;"),
                "{sysml}"
            );
        }
    }
}

#[test]
fn stage5_executes_state_machine_timer_and_energy_drain_in_wasm() {
    let session = load_checked("05_states_physics", STAGES[4].1, false);
    let compiled = session.emit_wasm();
    validate_wasm_bytes(&compiled.bytes).expect("valid wasm");

    let mut vm = WasmRunner::new(&compiled.bytes, 50_000_000).expect("load wasm");
    vm.call_void("init_defaults").unwrap();

    let modes = &compiled.layout.state_modes["DriveModes"];
    let state_off = compiled.layout.states["DriveModes"];
    let power_off = compiled.layout.attrs["Drive::assistPower"];
    let energy_off = compiled.layout.attrs["Drive::storedEnergy"];
    let press = compiled.layout.events["PedalPressed"];
    let release = compiled.layout.events["PedalReleased"];

    let standby = modes["Standby"];
    let assisting = modes["Assisting"];
    let coasting = modes["Coasting"];

    assert_eq!(vm.read_i32(state_off).unwrap(), standby);
    assert_eq!(vm.read_f64(power_off).unwrap(), 0.0);
    let e0 = vm.read_f64(energy_off).unwrap();
    assert!((e0 - 1_800_000.0).abs() < 1e-3, "initial energy {e0}");

    // Press pedal -> Assisting (200 W) for 10 s -> drains 2000 J.
    vm.call_i32_i32("step_state_DriveModes", press).unwrap();
    assert_eq!(vm.read_i32(state_off).unwrap(), assisting);
    assert_eq!(vm.read_f64(power_off).unwrap(), 200.0);
    for _ in 0..100 {
        vm.call_f64_void("rk4_step", 0.1).unwrap();
    }
    let e1 = vm.read_f64(energy_off).unwrap();
    assert!(
        (e1 - (e0 - 2_000.0)).abs() < 1.0,
        "expected energy drain of ~2000 J, got {e0} -> {e1}"
    );

    // Release pedal -> Coasting (0 W), then wait > 30 s -> Standby.
    vm.call_i32_i32("step_state_DriveModes", release).unwrap();
    assert_eq!(vm.read_i32(state_off).unwrap(), coasting);
    assert_eq!(vm.read_f64(power_off).unwrap(), 0.0);
    for _ in 0..310 {
        vm.call_f64_void("rk4_step", 0.1).unwrap();
        vm.call_i32_i32("step_state_DriveModes", 0).unwrap();
    }
    assert_eq!(vm.read_i32(state_off).unwrap(), standby);
}

#[test]
fn stage6_trade_study_identifies_two_pareto_and_one_infeasible_battery() {
    let session = load_checked("06_trade_study", STAGES[5].1, false);
    let model = session.sysml_model();
    let report = run_trade_study_with(&model, &TradeOptions::default()).expect("trade study");
    assert_eq!(report.total_combinations, 3, "{report:#?}");
    assert_eq!(report.feasible_count, 2, "{report:#?}");
    assert_eq!(report.pareto_count, 2, "{report:#?}");

    let point_for = |variant: &str| {
        report
            .points
            .iter()
            .find(|p| p.choices.values().any(|v| v == variant))
            .unwrap_or_else(|| panic!("missing variant {variant}: {:#?}", report.points))
    };

    let compact = point_for("CompactBattery");
    assert!(compact.feasible && compact.pareto_optimal, "{compact:#?}");
    let everyday = point_for("EverydayBattery");
    assert!(
        everyday.feasible && everyday.pareto_optimal,
        "{everyday:#?}"
    );
    let long_range = point_for("LongRangeBattery");
    assert!(!long_range.feasible, "{long_range:#?}");
    assert!(
        long_range.failed_checks.iter().any(|c| c.contains("EB-R1")),
        "{long_range:#?}"
    );
    assert!(
        long_range.failed_checks.iter().any(|c| c.contains("EB-R2")),
        "{long_range:#?}"
    );
}

#[test]
fn stage7_display_squeezes_drive_mass_and_overweight_fails_two_requirements() {
    let src = STAGES[6].1;
    let session = load_checked("07_change_impact", src, false);
    let model = session.sysml_model();
    let space = DesignSpace::new(&model, &SpaceOptions::default()).expect("DesignSpace");
    let eval = space.evaluate(&space.base_point());

    let find_margin = |id: &str| {
        space
            .constraints
            .iter()
            .zip(eval.outcomes.iter())
            .find(|(c, _)| {
                matches!(&c.source, ConstraintSource::Requirement { .. })
                    && c.id.split('@').next() == Some(id)
            })
            .unwrap_or_else(|| panic!("missing constraint {id}"))
    };
    let (c1, o1) = find_margin("EB-R1");
    assert_eq!(o1.verdict, Verdict::Pass);
    assert!((c1.limit_value.unwrap() - 7.0).abs() < 1e-6);
    assert!((o1.margin.unwrap() - 0.05).abs() < 1e-6, "{o1:?}");

    let heavy = src.replace("attr mass = 0.25 [kg]", "attr mass = 0.35 [kg]");
    let session2 = load_checked("07_change_impact_heavy", &heavy, false);
    let model2 = session2.sysml_model();
    let space2 = DesignSpace::new(&model2, &SpaceOptions::default()).expect("DesignSpace");
    let eval2 = space2.evaluate(&space2.base_point());
    let verdict_for = |id: &str| {
        space2
            .constraints
            .iter()
            .zip(eval2.outcomes.iter())
            .find(|(c, _)| c.id.split('@').next() == Some(id))
            .map(|(_, o)| o.verdict)
    };
    assert_eq!(verdict_for("EB-R1"), Some(Verdict::Fail));
    assert_eq!(verdict_for("EB-R6"), Some(Verdict::Fail));
}
