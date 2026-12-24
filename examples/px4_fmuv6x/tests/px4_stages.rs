//! C4.4: the PX4 example's cycle expectations and seeded fault, migrated from the builder
//! example's tests (`crates/sysml-emit/tests/px4_fmuv6x_brownfield_tests.rs`, removed).
//!
//! | Builder test (before)                              | Macro path (after)                                  |
//! | -------------------------------------------------- | --------------------------------------------------- |
//! | Cycle 1 `validate_ir`: W001 x2, 0 errors           | `lint_model`: W001 on FmuFlightStack + Px4IoFailsafeMixer, 0 errors |
//! | Cycle 1 audit: 0 validation errors                 | strict audit: 0 errors / 0 warnings                 |
//! | Cycle 4 `validate_ir`: clean, 3 nodes, 6 parts    | `lint_model`: clean; 6 allocations, 6 parts emitted |
//! | Cycle 4 emitted allocations and `latency = 0.2 s`  | emitted `allocation ...` lines and `latency default 0.2 [s]` |
//! | Cycle 4 strict audit: 0 errors / 0 warnings        | strict audit: 0 errors / 0 warnings, no orphan requirements |
//! | Negative: AI bypasses commander -> ASIL D, `E004`  | `lint_model` E004 on a macro-authored unguarded path |

use px4_fmuv6x::{build_cycle1_model, build_cycle4_model, px4_requirements, px4_types};
use sysml_dsl::prelude::*;
use sysml_emit::{
    audit_model_with_stdlib, emit_model, lint_model, LintFinding, LintReport, LintSeverity,
};

fn rule_findings(r: &LintReport) -> Vec<&LintFinding> {
    r.findings
        .iter()
        .filter(|f| matches!(f.code.as_str(), "E003" | "E004" | "W001"))
        .collect()
}

#[test]
fn cycle1_shallow_lints_w001_only_and_audits_clean() {
    let model = build_cycle1_model();
    let lint = lint_model("px4-cycle1", &model);
    let rules = rule_findings(&lint);
    let mut w001: Vec<&str> = rules
        .iter()
        .filter(|f| f.code == "W001" && f.severity == LintSeverity::Warning)
        .map(|f| f.element.as_str())
        .collect();
    w001.sort();
    assert_eq!(w001, ["FmuFlightStack", "Px4IoFailsafeMixer"], "{lint:#?}");
    assert_eq!(rules.len(), 2, "{lint:#?}");
    assert_eq!(lint.summary.error_count, 0);
    assert_eq!(lint.summary.warning_count, 2, "only W001: {lint:#?}");

    let sysml = emit_model(&model);
    assert!(sysml.contains("part def FmuFlightStack :> SwPartition"), "{sysml}");
    assert!(sysml.contains("requirement def FmuFlightStackIntegrity"), "{sysml}");
    let audit = audit_model_with_stdlib("px4-cycle1", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
}

#[test]
fn cycle4_full_brownfield_lints_clean_and_audits_clean() {
    let model = build_cycle4_model();
    let lint = lint_model("px4-cycle4", &model);
    assert!(rule_findings(&lint).is_empty(), "{lint:#?}");
    assert_eq!(lint.summary.error_count, 0, "{lint:#?}");
    assert_eq!(lint.summary.warning_count, 0, "{lint:#?}");
    assert!(lint.clean, "{lint:#?}");

    let sysml = emit_model(&model);
    assert_eq!(sysml.matches("\n        allocation ").count(), 6, "{sysml}");
    assert!(
        sysml.contains("allocation allocAiOnCompanion allocate obstacleAvoidanceAi to companionSoc;"),
        "{sysml}"
    );
    assert!(
        sysml.contains("allocation allocMixerOnIo allocate px4IoFailsafeMixer to ioMcu;"),
        "{sysml}"
    );
    assert!(sysml.contains("attribute :>> latency default 0.2 [s];"), "{sysml}");

    let audit = audit_model_with_stdlib("px4-cycle4", &model, None, None, true);
    assert!(
        audit.ok
            && audit.validation_errors == 0
            && audit.validation_warnings == 0
            && audit.orphan_requirements.is_empty(),
        "{audit:#?}\n{sysml}"
    );
}

/// Seeded E004 fault, authored with macros: the companion AI drives the ASIL D IO actuator
/// directly, bypassing the commander safety monitor (no guardrail, no fallback state).
#[sysml::package(name = "Px4Unsafe")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
#[sysml::import("Px4Types::*")]
#[sysml::import("Px4Requirements::*")]
pub mod px4_unsafe {
    use px4_fmuv6x::px4_requirements::*;
    use px4_fmuv6x::px4_types::*;
    use sysml_dsl::prelude::*;
    use sysml_std::prelude::{AiComponent, SwPartition};

    /// Companion AI on the companion computer (QM).
    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct ObstacleAvoidanceAI {
        #[sysml::port]
        pub motor_out: ActuatorMotorsPort,
    }

    /// ASIL D integrity level of the unprotected actuator (no FTTI given, no fallback).
    #[sysml::requirement]
    #[sysml::safety_goal(asil = AsilD, safe_state = "")]
    #[sysml::tbd(reason = "FTTI not given (seeded negative test)", owner = "safety")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct UnprotectedIoActuatorIntegrity {}

    /// IO actuator with no guardrail and no fallback state.
    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    #[sysml::satisfy(req = PwmLimitDisarmOverrideReq, id = "PX4-SAFE-03")]
    #[sysml::satisfy(req = UnprotectedIoActuatorIntegrity)]
    #[derive(Debug, Clone, Copy)]
    pub struct UnprotectedIoActuator {
        #[sysml::port]
        pub motor_in: Conjugated<ActuatorMotorsPort>,
    }

    /// The seeded bypass: AI output wired straight into the ASIL D actuator.
    #[sysml::part]
    #[sysml::connect(interface = ActuatorMotorsLink, name = "unsafeAiToIo", from = ai.motor_out, to = io.motor_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Px4UnsafeBypass {
        #[sysml::part]
        pub ai: ObstacleAvoidanceAI,
        #[sysml::part]
        pub io: UnprotectedIoActuator,
    }
}

#[test]
fn e004_ai_bypassing_commander_guardrail_on_macro_model() {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(sysml_emit::iso26262_metadata_package());
    pkgs.push(px4_types::sysml_package());
    pkgs.push(px4_requirements::sysml_package());
    pkgs.push(px4_unsafe::sysml_package());
    let model = Model::new(pkgs);

    let lint = lint_model("px4-unsafe", &model);
    let e004: Vec<_> = lint.findings.iter().filter(|f| f.code == "E004").collect();
    assert_eq!(e004.len(), 1, "only the unguarded, fallback-less path: {e004:#?}");
    let d = e004[0];
    assert_eq!(d.element, "unsafeAiToIo");
    assert_eq!(d.package, "Px4Unsafe");
    assert_eq!(d.severity, LintSeverity::Error);
    assert!(
        d.message.contains("UnprotectedIoActuator") && d.message.contains("ObstacleAvoidanceAI"),
        "{d:#?}"
    );
    assert!(d.suggestion.contains("SafetyGuardrail"));
    assert!(!lint.clean);
}

#[test]
fn safe_states_act_on_their_parts() {
    use px4_fmuv6x::px4_brownfield::*;
    use sysml_dsl::prelude::Machine;

    let mut monitor = CommanderSafetyMonitor::default();
    let mut mode: Machine<CommanderSafetyMonitorMode> = Machine::start(0.0, &mut monitor);
    assert!(monitor.companion_setpoints_accepted);
    assert!(mode.dispatch(1.0, &ExternalModeCrash {}, &mut monitor).moved());
    assert!(!monitor.companion_setpoints_accepted);

    let mut mixer = Px4IoFailsafeMixer::default();
    let mut mode: Machine<Px4IoFailsafeMixerMode> = Machine::start(0.0, &mut mixer);
    assert!(mixer.outputs_armed);
    assert!(mode.dispatch(1.0, &SafetyDisarmInput {}, &mut mixer).moved());
    assert!(!mixer.outputs_armed);
}
