//! C4.3: the AEB example's stage expectations and seeded faults, migrated from the builder
//! example's tests (`crates/sysml-emit/tests/automotive_progressive_tests.rs`, removed).
//!
//! | Seeded fault (builder test)            | Macro path                         | Lifted / IR path                     |
//! | -------------------------------------- | ---------------------------------- | ------------------------------------ |
//! | E001 payload mismatch / missing port   | `rustc` error (doctests in lib)    | strict audit: unresolved reference   |
//! | E002 dangling satisfy                  | `rustc` error (doctest in lib)     | `validate_model_ir` E002 + audit     |
//! | E003 wcet > deadline, node overload    | `lint` E003 (same rule)            | `lint` E003 on lifted `.sysml`       |
//! | E004 AI -> ASIL D without guardrail    | `lint` E004 on a macro model below | (same rule on any IR)                |
//! | W001 unallocated ASIL partitions       | `lint` W001 on Stage 1             |                                      |

use automotive_aeb::{
    aeb_requirements, aeb_shallow, aeb_types, build_stage1_model, build_stage2_model,
};
use sysml_dsl::prelude::*;
use sysml_emit::{
    audit_model_with_stdlib, emit_model, lint_model, validate_model_ir, LintFinding, LintReport,
    LintSeverity,
};

fn rule_findings(r: &LintReport) -> Vec<&LintFinding> {
    r.findings
        .iter()
        .filter(|f| matches!(f.code.as_str(), "E003" | "E004" | "W001"))
        .collect()
}

#[test]
fn stage1_shallow_lints_w001_only_and_audits_clean() {
    let model = build_stage1_model();
    let lint = lint_model("aeb-stage1", &model);
    let rules = rule_findings(&lint);
    let mut w001: Vec<&str> = rules
        .iter()
        .filter(|f| f.code == "W001" && f.severity == LintSeverity::Warning)
        .map(|f| f.element.as_str())
        .collect();
    w001.sort();
    assert_eq!(w001, ["BrakeActuator", "BrakeSafetyMonitor"], "{lint:#?}");
    assert_eq!(rules.len(), 2, "{lint:#?}");
    assert_eq!(lint.summary.error_count, 0);
    assert_eq!(lint.summary.warning_count, 2, "only W001: {lint:#?}");

    let sysml = emit_model(&model);
    assert!(
        sysml.contains("part def PerceptionAi :> AiComponent"),
        "{sysml}"
    );
    assert!(
        sysml.contains("requirement def <'REQ-SAFE-01'> AebSafeBrakingGoal"),
        "{sysml}"
    );
    let audit = audit_model_with_stdlib("aeb-stage1", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
}

#[test]
fn stage2_enriched_lints_clean_and_audits_clean() {
    let model = build_stage2_model();
    let lint = lint_model("aeb-stage2", &model);
    assert!(rule_findings(&lint).is_empty(), "{lint:#?}");
    assert!(lint.clean, "{lint:#?}");

    let sysml = emit_model(&model);
    assert!(
        sysml.contains("allocation allocMonitor allocate brakeSafetyMonitor to safetyMcu;"),
        "{sysml}"
    );
    assert!(sysml.contains("part def CanFdBus :> BusChannel"), "{sysml}");
    let audit = audit_model_with_stdlib("aeb-stage2", &model, None, None, true);
    assert!(
        audit.ok
            && audit.validation_errors == 0
            && audit.validation_warnings == 0
            && audit.orphan_requirements.is_empty(),
        "{audit:#?}\n{sysml}"
    );
}

/// Lift emitted `.sysml` text (as `rsysdsl lint --files` does).
fn lift(text: &str) -> Model {
    let report = sysml_lift::lift_sysml_units(&[("aeb.sysml".to_string(), text.to_string())]);
    assert!(report.parse_errors.is_empty(), "{:?}", report.parse_errors);
    report.model
}

#[test]
fn e003_timing_and_node_overutilization_on_lifted_sysml() {
    // Same seeded fault as the builder test: monitor wcet 9 ms > deadline 5 ms and actuator
    // wcet 6 ms > deadline 4 ms; SafetyMcu then carries 0.9 + 0.6 = 150% > 2 x 70% = 140%.
    let text = emit_model(&build_stage2_model());
    let faulty = text
        .replacen(
            ":>> wcet default 0.0018 [s];",
            ":>> wcet default 0.009 [s];",
            1,
        )
        .replacen(
            ":>> wcet default 0.0012 [s];",
            ":>> wcet default 0.006 [s];",
            1,
        );
    assert_ne!(faulty, text, "seed must apply:\n{text}");
    let lint = lint_model("aeb-faulty", &lift(&faulty));
    let e003: Vec<_> = lint.findings.iter().filter(|f| f.code == "E003").collect();
    assert_eq!(
        e003.len(),
        3,
        "2 task timing errors + 1 node utilization error: {e003:#?}"
    );
    assert!(e003.iter().all(|f| f.severity == LintSeverity::Error));
    assert!(e003.iter().any(|f| f.element == "PlausibilityCheckTask"
        && f.message.contains("wcet (0.009 s) > deadline (0.005 s)")));
    assert!(e003.iter().any(|f| f.element == "SafetyMcu"
        && f.message
            .contains("utilization 150.0% exceeds limit 140.0%")));
    assert!(!lint.clean);

    // The unmodified text lifts to a model that is still clean.
    assert!(rule_findings(&lint_model("aeb", &lift(&text))).is_empty());
}

#[test]
fn e001_e002_on_lifted_ir_are_caught_by_audit_and_validate_model_ir() {
    let mut model = build_stage2_model();
    for pkg in &mut model.packages {
        for m in &mut pkg.members {
            if let sysml_dsl::ir::PackageMember::PartDef(p) = m {
                if p.name == "AebEnrichedSystem" {
                    p.connections[0].from = Some("perceptionAi.nonExistentPort".into());
                    p.connections[1].to = Some("missingPartition.brakeCmdIn".into());
                }
                if p.name == "BrakeSafetyMonitor" {
                    p.satisfies[0].requirement = "REQ-NONEXISTENT-99".into();
                }
            }
        }
    }
    let ir = validate_model_ir(&model);
    assert!(ir
        .diagnostics
        .iter()
        .any(|d| d.code == "E001" && d.message.contains("missingPartition.brakeCmdIn")));
    assert!(ir
        .diagnostics
        .iter()
        .any(|d| d.code == "E002" && d.message.contains("REQ-NONEXISTENT-99")));
    let audit = audit_model_with_stdlib("aeb-broken", &model, None, None, true);
    // Unresolved references are `model_ref` findings (strict warnings), so the strict audit fails.
    assert!(
        !audit.ok && audit.validation_errors + audit.validation_warnings > 0,
        "{audit:#?}"
    );
    for needle in ["nonExistentPort", "missingPartition", "REQ-NONEXISTENT-99"] {
        assert!(
            audit.findings.iter().any(|f| f.message.contains(needle)),
            "audit should report {needle}: {:#?}",
            audit.findings
        );
    }
}

/// Seeded E004 fault, authored with macros: the AI output drives the ASIL D actuator directly.
#[sysml::package(name = "AebUnsafe")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("AebTypes::*")]
#[sysml::import("AebRequirements::*")]
#[sysml::import("AebShallow::*")]
pub mod aeb_unsafe {
    use super::*;
    use aeb_requirements::AebSafeBrakingGoal;
    use aeb_shallow::BrakeActuator;
    use aeb_types::{BrakeCommandLink, BrakeCommandPort};
    use sysml_std::prelude::{AiComponent, SwPartition};

    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct UnsafePerceptionAi {
        #[sysml::port]
        pub brake_cmd_out: BrakeCommandPort,
    }

    #[sysml::part]
    #[sysml::connect(interface = BrakeCommandLink, name = "unsafeDirectAiToBrake", from = perception.brake_cmd_out, to = actuator.brake_cmd_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct UnsafeAebSystem {
        #[sysml::part]
        pub perception: UnsafePerceptionAi,
        #[sysml::part]
        pub actuator: BrakeActuator,
    }

    /// Fallback request raised by the actuator's own monitoring.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct FallbackRequest {}

    /// Actuator operating modes with the safety goal's safe state.
    #[sysml::state(subject = FallbackActuator)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ActuatorMode {
        #[sysml::initial]
        #[sysml::transition(on = FallbackRequest, to = SafeStop)]
        Nominal,
        SafeStop,
    }

    /// An ASIL D actuator with a fallback (`SafeStop`, the goal's safe state).
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = AebSafeBrakingGoal, id = "REQ-SAFE-01")]
    #[sysml::exhibit(name = "mode", state = ActuatorMode)]
    #[derive(Debug, Clone, Copy)]
    pub struct FallbackActuator {
        #[sysml::port]
        pub brake_cmd_in: Conjugated<BrakeCommandPort>,
    }

    #[sysml::part]
    #[sysml::connect(interface = BrakeCommandLink, name = "aiToFallbackActuator", from = perception.brake_cmd_out, to = actuator.brake_cmd_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct FallbackAebSystem {
        #[sysml::part]
        pub perception: UnsafePerceptionAi,
        #[sysml::part]
        pub actuator: FallbackActuator,
    }
}

#[test]
fn e004_ai_into_asil_d_without_guardrail_on_macro_model() {
    let mut model = build_stage1_model();
    model.packages.push(aeb_unsafe::sysml_package());
    let lint = lint_model("aeb-unsafe", &model);
    let e004: Vec<_> = lint.findings.iter().filter(|f| f.code == "E004").collect();
    assert_eq!(
        e004.len(),
        1,
        "only the unguarded, fallback-less path: {e004:#?}"
    );
    let d = e004[0];
    assert_eq!(d.element, "unsafeDirectAiToBrake");
    assert_eq!(d.package, "AebUnsafe");
    assert_eq!(d.severity, LintSeverity::Error);
    assert!(
        d.message.contains("BrakeActuator") && d.message.contains("UnsafePerceptionAi"),
        "{d:#?}"
    );
    assert!(d.suggestion.contains("SafetyGuardrail"));
    assert!(!lint.clean);
}
