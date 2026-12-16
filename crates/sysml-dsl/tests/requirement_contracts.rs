//! Compile-time and runtime requirement contracts:
//! - `#[sysml::assume_constraint(...)]` compiles into `EvaluableRequirement::assumptions_met()`
//! - `#[sysml::subject(ty = Part)]` allows satisfaction by `Part` and direct specializations of `Part`

use sysml_dsl::prelude::*;

#[sysml::package(name = "RequirementContracts")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod requirement_contracts {
    use super::*;

    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct BasePump {
        #[sysml::attr(default = 100.0, unit = "W")]
        pub rated_power_w: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(BasePump)]
    #[sysml::satisfy(req = PumpFlowReq, id = "REQ-PUMP")]
    #[derive(Debug, Clone, Copy)]
    pub struct HighFlowPump {
        #[sysml::attr(default = 50.0, unit = "W")]
        pub standby_power_w: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = BasePumpPowerReq, id = "REQ-BASE")]
    #[derive(Debug, Clone, Copy)]
    pub struct ExactBasePump {
        #[sysml::attr(default = 80.0, unit = "W")]
        pub rated_power_w: Quantity<f64>,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct OtherSubsystem;

    #[sysml::part]
    #[sysml::satisfy(req = BasePumpPowerReq, id = "REQ-BASE", by = "pump")]
    #[derive(Debug, Clone, Copy)]
    pub struct SystemWithPump {
        #[sysml::part]
        pub pump: ExactBasePump,
        #[sysml::part]
        pub other: OtherSubsystem,
    }

    #[sysml::requirement(id = "REQ-PUMP")]
    #[sysml::subject(ty = BasePump)]
    #[sysml::assume_constraint(ambient_temp_k >= min_ambient_k && active)]
    #[sysml::require_constraint(actual_flow_m3s >= min_flow_m3s)]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpFlowReq {
        #[sysml::attr(default = 273.15, unit = "K")]
        pub min_ambient_k: Quantity<f64>,
        #[sysml::attr(default = 293.15, unit = "K")]
        pub ambient_temp_k: Quantity<f64>,
        #[sysml::attr(default = true)]
        pub active: bool,
        #[sysml::attr(default = 0.005, unit = "m^3/s")]
        pub min_flow_m3s: Quantity<f64>,
        #[sysml::attr(default = 0.006, unit = "m^3/s")]
        pub actual_flow_m3s: Quantity<f64>,
    }

    #[sysml::requirement(id = "REQ-BASE")]
    #[sysml::subject(ty = ExactBasePump)]
    #[sysml::require_constraint(actual_power_w <= max_power_w)]
    #[derive(Debug, Clone, Copy)]
    pub struct BasePumpPowerReq {
        #[sysml::attr(default = 100.0, unit = "W")]
        pub max_power_w: Quantity<f64>,
        #[sysml::attr(default = 80.0, unit = "W")]
        pub actual_power_w: Quantity<f64>,
    }
}

use requirement_contracts::*;

#[test]
fn assume_constraint_compiles_into_assumptions_met() {
    let met = PumpFlowReq::default();
    assert!(met.assumptions_met());
    assert!(met.evaluate());

    let cold = PumpFlowReq {
        ambient_temp_k: Quantity::new(250.0, "K"),
        ..Default::default()
    };
    assert!(!cold.assumptions_met());
    assert!(cold.evaluate());

    let inactive = PumpFlowReq {
        active: false,
        ..Default::default()
    };
    assert!(!inactive.assumptions_met());
}

#[test]
fn subject_enforcement_accepts_exact_part_and_direct_specialization() {
    fn assert_sat<P: Satisfies<R>, R: SysmlRequirementCore>() {}
    assert_sat::<HighFlowPump, PumpFlowReq>();
    assert_sat::<ExactBasePump, BasePumpPowerReq>();
    assert_sat::<SystemWithPump, BasePumpPowerReq>();
}
