//! C4.4: the "SW partition, task & allocation" snippet of PATTERNS.md (Pattern 10) compiles,
//! passes the strict audit, lints clean, and the SW/HW lint rules fire when it is broken.

use sysml_dsl::prelude::*;

#[sysml::package(name = "SwExecution")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod sw_execution {
    use super::*;
    use sysml_std::prelude::*;

    /// Payload, port and typed link (specialize the SysmlStdSoftware bases per payload).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TorqueRequest {}

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TorqueRequestPort {
        #[sysml::out_item]
        pub request: TorqueRequest,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct TorqueRequestLink {
        #[sysml::end]
        pub tx: TorqueRequestPort,
        #[sysml::end]
        pub rx: Conjugated<TorqueRequestPort>,
    }

    /// SG-01: no unintended torque. ASIL comes from here, not from a partition attribute.
    #[sysml::requirement(id = "SG-01")]
    #[sysml::safety_goal(asil = AsilC, safe_state = "ZeroTorque", ftti_ms = 200)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct NoUnintendedTorque {}

    /// Timing in seconds; E003 checks wcet <= deadline <= period and node utilization.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct PlanTask {
        #[sysml::attr(redefines = "period", default = 0.02, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.02, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.006, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// AI partition (QM): may only feed ASIL C/D through a guardrail (E004).
    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct TorquePlanner {
        #[sysml::part]
        pub plan: PlanTask,
        #[sysml::port]
        pub request_out: TorqueRequestPort,
    }

    /// Guardrail partition, ASIL C through the goal it satisfies.
    #[sysml::part]
    #[sysml::specializes(SafetyGuardrail)]
    #[sysml::satisfy(req = NoUnintendedTorque, id = "SG-01")]
    #[derive(Debug, Clone, Copy)]
    pub struct TorqueMonitor {
        #[sysml::port]
        pub request_in: Conjugated<TorqueRequestPort>,
    }

    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleEcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", default = 0.69, dimensionless)]
        pub max_utilization: f64,
    }

    /// Allocation with the existing `#[sysml::allocate]`; an unallocated ASIL partition is W001.
    #[sysml::part]
    #[sysml::connect(interface = TorqueRequestLink, name = "plannerToMonitor", from = planner.request_out, to = monitor.request_in)]
    #[sysml::allocate(name = "allocPlanner", from = planner, to = ecu)]
    #[sysml::allocate(name = "allocMonitor", from = monitor, to = ecu)]
    #[derive(Debug, Clone, Copy)]
    pub struct DriveSoftware {
        #[sysml::part]
        pub planner: TorquePlanner,
        #[sysml::part]
        pub monitor: TorqueMonitor,
        #[sysml::part]
        pub ecu: VehicleEcu,
    }
}

fn model() -> Model {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(sysml_emit::iso26262_metadata_package());
    pkgs.push(sw_execution::sysml_package());
    Model::new(pkgs)
}

#[test]
fn pattern9_snippet_is_in_patterns_md() {
    let md = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    let src = include_str!("patterns_c4.rs");
    let start = src
        .find("#[sysml::package(name = \"SwExecution\")]")
        .unwrap();
    let end = src.find("\nfn model()").unwrap();
    let snippet = src[start..end].trim();
    assert!(
        md.contains(snippet),
        "PATTERNS.md Pattern 10 drifted from patterns_c4.rs"
    );
}

#[test]
fn pattern9_audits_and_lints_clean() {
    let model = model();
    let audit = sysml_analyze::audit_model_with_stdlib("patterns_c4", &model, None, None, true);
    let sysml = sysml_emit::emit_model(&model);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
    let lint = sysml_analyze::lint_model("patterns_c4", &model);
    assert!(lint.clean, "{lint:#?}");
}

#[test]
fn pattern9_rules_fire_when_broken() {
    let mut model = model();
    for pkg in &mut model.packages {
        for m in &mut pkg.members {
            if let sysml_dsl::ir::PackageMember::PartDef(p) = m {
                if p.name == "PlanTask" {
                    // wcet 0.03 s > deadline 0.02 s, and 1.5 > 0.69 utilization on VehicleEcu.
                    for a in &mut p.attributes {
                        if a.redefines.iter().any(|r| r == "wcet") {
                            a.value = Some("0.03".into());
                        }
                    }
                }
                if p.name == "DriveSoftware" {
                    p.allocations
                        .retain(|a| a.name.as_deref() != Some("allocMonitor"));
                }
            }
        }
    }
    let lint = sysml_analyze::lint_model("patterns_c4", &model);
    let codes: Vec<(&str, &str)> = lint
        .findings
        .iter()
        .filter(|f| f.code.starts_with('E') || f.code == "W001")
        .map(|f| (f.code.as_str(), f.element.as_str()))
        .collect();
    assert!(codes.contains(&("E003", "PlanTask")), "{codes:?}");
    assert!(codes.contains(&("E003", "VehicleEcu")), "{codes:?}");
    assert!(codes.contains(&("W001", "TorqueMonitor")), "{codes:?}");
}
