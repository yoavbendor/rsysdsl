//! C4.1: the `SysmlStdSoftware` package (D5) validates with 0 errors / 0 warnings against the
//! OMG standard library, declares units with no numeric defaults on its abstract bases, and a
//! model specializing every base (partition, AI marker, guardrail, task, compute node, bus,
//! data port, link, allocation, ASIL via a safety goal) passes the strict audit.

use sysml_analyze::audit_model_with_stdlib;
use sysml_dsl::ir::{Model, PackageMember};
use sysml_dsl::prelude::*;
use sysml_emit::{emit_model, iso26262_metadata_package};

#[sysml::package(name = "SoftwareDemo")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod software_demo {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SpeedSample {}

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SpeedPort {
        #[sysml::out_item]
        pub speed: SpeedSample,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct SpeedLink {
        #[sysml::end]
        pub tx: SpeedPort,
        #[sysml::end]
        pub rx: Conjugated<SpeedPort>,
    }

    /// DEMO-SG-1: speed limiting shall not exceed the commanded limit.
    #[sysml::requirement(id = "DEMO-SG-1")]
    #[sysml::safety_goal(asil = AsilC, safe_state = "Limp", ftti_ms = 100)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct LimitSpeed {}

    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct EstimateTask {
        #[sysml::attr(redefines = "period", default = 0.01, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.008, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.002, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct SpeedEstimator {
        #[sysml::part]
        pub estimate: EstimateTask,
        #[sysml::port]
        pub speed_out: SpeedPort,
    }

    #[sysml::part]
    #[sysml::specializes(SafetyGuardrail)]
    #[sysml::satisfy(req = LimitSpeed, id = "DEMO-SG-1")]
    #[derive(Debug, Clone, Copy)]
    pub struct SpeedLimiter {
        #[sysml::port]
        pub speed_in: Conjugated<SpeedPort>,
    }

    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct Ecu {
        #[sysml::attr(redefines = "cores", default = 2, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", default = 0.7, dimensionless)]
        pub max_utilization: f64,
    }

    #[sysml::part]
    #[sysml::specializes(BusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleCan {
        #[sysml::attr(redefines = "latency", default = 0.002, unit = "s")]
        pub latency: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::connect(interface = SpeedLink, name = "estimateToLimiter", from = estimator.speed_out, to = limiter.speed_in)]
    #[sysml::allocate(name = "allocEstimator", from = estimator, to = ecu)]
    #[sysml::allocate(name = "allocLimiter", from = limiter, to = ecu)]
    #[derive(Debug, Clone, Copy)]
    pub struct DemoSystem {
        #[sysml::part]
        pub estimator: SpeedEstimator,
        #[sysml::part]
        pub limiter: SpeedLimiter,
        #[sysml::part]
        pub ecu: Ecu,
        #[sysml::part]
        pub can: VehicleCan,
    }
}

fn software_package() -> sysml_dsl::ir::Package {
    sysml_std::software::sysml_std_software::sysml_package()
}

#[test]
fn software_package_validates_zero_errors_zero_warnings() {
    let model = Model::new(sysml_std::std_packages());
    let text = emit_model(&model);
    assert!(text.contains("library package SysmlStdSoftware"), "{text}");
    let audit = audit_model_with_stdlib("sysml-std", &model, None, None, true);
    assert!(audit.stdlib_loaded, "OMG sysml.library must be loaded");
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}

#[test]
fn software_bases_are_abstract_with_units_and_no_numeric_defaults() {
    let pkg = software_package();
    let mut seen = Vec::new();
    for m in &pkg.members {
        if let PackageMember::PartDef(p) = m {
            assert!(p.is_abstract, "{} must be abstract", p.name);
            for a in &p.attributes {
                assert!(
                    a.value.is_none(),
                    "{}.{:?} carries a default",
                    p.name,
                    a.name
                );
            }
            seen.push(p.name.clone());
        }
    }
    for want in [
        "SwTask",
        "SwPartition",
        "AiComponent",
        "SafetyGuardrail",
        "ComputeNode",
        "BusChannel",
    ] {
        assert!(seen.iter().any(|s| s == want), "missing {want}: {seen:?}");
    }
    let task = pkg
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::PartDef(p) if p.name == "SwTask" => Some(p),
            _ => None,
        })
        .unwrap();
    for name in ["period", "deadline", "wcet"] {
        let a = task
            .attributes
            .iter()
            .find(|a| a.name.as_deref() == Some(name))
            .unwrap();
        assert_eq!(a.unit.as_deref(), Some("s"), "{name}");
    }
    let bus = pkg
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::PartDef(p) if p.name == "BusChannel" => Some(p),
            _ => None,
        })
        .unwrap();
    let latency = bus
        .attributes
        .iter()
        .find(|a| a.name.as_deref() == Some("latency"))
        .unwrap();
    assert_eq!(
        latency.budget_role,
        Some(sysml_dsl::ir::BudgetRole::Latency)
    );
}

#[test]
fn specializing_model_passes_strict_audit() {
    let mut pkgs = sysml_std::std_packages();
    pkgs.push(iso26262_metadata_package());
    pkgs.push(software_demo::sysml_package());
    let model = Model::new(pkgs);
    let text = emit_model(&model);
    assert!(
        text.contains("part def SpeedEstimator :> AiComponent"),
        "{text}"
    );
    assert!(
        text.contains("allocation allocEstimator allocate estimator to ecu;"),
        "{text}"
    );
    let audit = audit_model_with_stdlib("software-demo", &model, None, None, true);
    assert!(
        audit.ok
            && audit.validation_errors == 0
            && audit.validation_warnings == 0
            && audit.orphan_requirements.is_empty(),
        "{audit:#?}\n{text}"
    );
}

#[sysml::package(name = "FttiDemo")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod ftti_demo {
    use super::*;

    #[sysml::requirement(id = "FT-1")]
    #[sysml::safety_goal(asil = AsilB, safe_state = "Off")]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct NoFtti {}

    #[sysml::requirement(id = "FT-2")]
    #[sysml::safety_goal(asil = AsilB, safe_state = "Off", ftti_ms = 75)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct WithFtti {}

    #[sysml::part]
    #[sysml::satisfy(req = NoFtti, id = "FT-1")]
    #[sysml::satisfy(req = WithFtti, id = "FT-2")]
    #[derive(Debug, Clone, Copy)]
    pub struct Realizer {}
}

#[test]
fn safety_goal_without_ftti_emits_no_number_and_is_a_tbd() {
    use sysml_dsl::core_contracts::SafetyGoal;
    assert_eq!(<ftti_demo::NoFtti as SafetyGoal>::FTTI_MS, None);
    assert_eq!(<ftti_demo::WithFtti as SafetyGoal>::FTTI_MS, Some(75));

    let model = Model::new(vec![
        iso26262_metadata_package(),
        ftti_demo::sysml_package(),
    ]);
    let text = emit_model(&model);
    assert!(text.contains("fttiMs = 75;"), "{text}");
    assert_eq!(
        text.matches("fttiMs =").count(),
        1,
        "absent FTTI must emit no value:\n{text}"
    );
    assert!(!text.contains("fttiMs = 0"), "{text}");

    let ledger = sysml_analyze::collect_tbd_ledger(&model);
    assert_eq!(ledger.len(), 1, "{ledger:#?}");
    assert!(
        ledger[0].reason.contains("FTTI not given in the source"),
        "{ledger:#?}"
    );

    let audit = audit_model_with_stdlib("ftti-demo", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}
