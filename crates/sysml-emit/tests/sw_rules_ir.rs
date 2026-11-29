//! C4.2: the SW/HW rules (`E003` / `E004` / `W001`) are one implementation on the generic IR.
//! `validate_ir` on a builder model and `lint_model` on the same model lowered onto
//! `SysmlStdSoftware` (with the library loaded, as `rsysdsl lint --files` does) report the same
//! rule diagnostics.

use sysml_emit::{check_software_rules, lint_model, validate_ir, LintSeverity};
use sysml_ir::swhw::Asil;
use sysml_ir::{
    ComputeNode, SwAllocation, SwConnection, SwHwSystem, SwPartition, SwPort, SwTask,
};

fn with_libs(lowered: &sysml_ir::Model) -> sysml_ir::Model {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(sysml_emit::iso26262_metadata_package());
    pkgs.extend(lowered.packages.iter().cloned());
    sysml_ir::Model::new(pkgs)
}

fn faulty_system() -> SwHwSystem {
    SwHwSystem::new("RuleDemo", "RuleDemoSystem")
        .partition(
            SwPartition::new("Vision")
                .ai_component(true)
                .task(SwTask::new("Detect").period_ms(10.0).deadline_ms(12.0).wcet_ms(9.0))
                .port(SwPort::output("cmdOut", "Cmd")),
        )
        .partition(
            SwPartition::new("Actuator")
                .asil(Asil::D)
                .task(SwTask::new("Drive").period_ms(10.0).deadline_ms(4.0).wcet_ms(5.0))
                .port(SwPort::input("cmdIn", "Cmd")),
        )
        .partition(SwPartition::new("Logger").asil(Asil::B))
        .compute_node(ComputeNode::new("Ecu").cores(1).max_utilization(0.5))
        .connection(SwConnection::new("visionToActuator", "Vision", "cmdOut", "Actuator", "cmdIn"))
        .allocation(SwAllocation::new("a1", "Vision", "Ecu"))
        .allocation(SwAllocation::new("a2", "Actuator", "Ecu"))
}

fn codes(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
    v.sort();
    v
}

#[test]
fn builder_validation_and_lint_share_one_rule_implementation() {
    let sys = faulty_system();
    let report = validate_ir(&sys);
    let from_builder = codes(
        report
            .diagnostics
            .iter()
            .map(|d| (d.code.clone(), d.element.clone()))
            .collect(),
    );
    assert_eq!(
        from_builder,
        codes(vec![
            ("E003".into(), "Actuator_Drive".into()), // wcet 5 ms > deadline 4 ms
            ("E003".into(), "Ecu".into()),            // 0.9 + 0.5 > 0.5 * 1
            ("E003".into(), "Vision_Detect".into()),  // deadline 12 ms > period 10 ms
            ("E004".into(), "visionToActuator".into()),
            ("W001".into(), "Logger".into()),
        ]),
        "{}",
        report.render_human()
    );

    // Same rules on the lowered IR, without and with the sysml-std library loaded.
    let lowered = sys.to_sysml_model();
    let bare: Vec<_> = check_software_rules(&lowered)
        .into_iter()
        .map(|d| (d.code, d.element))
        .collect();
    assert_eq!(codes(bare), from_builder);

    let lint = lint_model("rule-demo", &with_libs(&lowered));
    let from_lint: Vec<_> = lint
        .findings
        .iter()
        .filter(|f| matches!(f.code.as_str(), "E003" | "E004" | "W001"))
        .map(|f| (f.code.clone(), f.element.clone()))
        .collect();
    assert_eq!(codes(from_lint), from_builder);
    assert_eq!(lint.summary.error_count, 4);
    assert!(!lint.clean);
    assert!(lint
        .findings
        .iter()
        .any(|f| f.code == "E004" && f.severity == LintSeverity::Error && f.package == "RuleDemo"));
}

#[test]
fn guardrail_in_between_or_fallback_clears_e004() {
    let guarded = SwHwSystem::new("Guarded", "GuardedSystem")
        .partition(SwPartition::new("Vision").ai_component(true).port(SwPort::output("out", "Cmd")))
        .partition(
            SwPartition::new("Monitor")
                .asil(Asil::D)
                .safety_guardrail(true)
                .port(SwPort::input("inp", "Cmd"))
                .port(SwPort::output("out", "Cmd")),
        )
        .partition(SwPartition::new("Actuator").asil(Asil::D).port(SwPort::input("inp", "Cmd")))
        .connection(SwConnection::new("c1", "Vision", "out", "Monitor", "inp"))
        .connection(SwConnection::new("c2", "Monitor", "out", "Actuator", "inp"));
    assert!(validate_ir(&guarded).diagnostics.iter().all(|d| d.code != "E004"));

    let fallback = SwHwSystem::new("Fallback", "FallbackSystem")
        .partition(SwPartition::new("Vision").ai_component(true).port(SwPort::output("out", "Cmd")))
        .partition(
            SwPartition::new("Actuator")
                .asil(Asil::C)
                .fallback_state("SafeStop")
                .port(SwPort::input("inp", "Cmd")),
        )
        .connection(SwConnection::new("c1", "Vision", "out", "Actuator", "inp"));
    assert!(validate_ir(&fallback).diagnostics.iter().all(|d| d.code != "E004"));
}

#[test]
fn models_without_software_types_get_no_rule_findings() {
    let model = sysml_ir::Model::new(sysml_std::std_packages());
    assert!(check_software_rules(&model).is_empty());
}
