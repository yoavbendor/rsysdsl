//! Two answers the docs give (ERRORS.md), checked: `requires(...)` may name one variant of a
//! feature (the product selects that variant), and a count is an `i64` with `dimensionless`, which
//! emits `Integer` and draws no `missing_physical_unit` (a `Real` count would). The failing side,
//! the base feature selected instead of the required variant, is `ui/pl_requires_variant_base_selected.rs`.

use sysml_dsl::prelude::*;

#[sysml::package(name = "PumpLine")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod pump_line {
    use super::*;

    /// A pump body.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpBody {
        #[sysml::attr(budget = "mass", default = 4.0, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// A heater.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Heater {
        #[sysml::attr(budget = "mass", default = 0.5, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// Shared core.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpCore {
        #[sysml::part]
        pub body: PumpBody,
    }

    /// A shaft seal.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Seal {
        #[sysml::attr(budget = "mass", default = 0.1, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// A seal rated for continuous duty.
    #[sysml::module(variant_of = Seal)]
    #[derive(Debug, Clone, Copy)]
    pub struct SealHeavy {
        #[sysml::attr(redefines = "mass", default = 0.2, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// Standard duty.
    #[sysml::feature(core = PumpCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatDuty {
        #[sysml::part]
        pub seal: Seal,
    }

    /// Continuous duty: a variant of the duty feature.
    #[sysml::feature(variant_of = FeatDuty, adapt(seal = SealHeavy))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatDutyContinuous {}

    /// The heater is only fitted on continuous duty.
    #[sysml::feature(core = PumpCore, requires(FeatDutyContinuous))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatHeater {
        #[sysml::part]
        pub heater: Heater,
    }

    /// Standard pump.
    #[sysml::product(core = PumpCore, features(FeatDuty))]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpStandard {
        #[sysml::attr(default = 2, dimensionless)]
        pub flights: i64,
    }

    /// Continuous-duty pump with a heater.
    #[sysml::product(core = PumpCore, features(FeatDutyContinuous, FeatHeater))]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpContinuous {
        #[sysml::attr(default = 5, dimensionless)]
        pub flights: i64,
    }
}

#[test]
fn requires_may_name_a_variant_and_counts_are_integers() {
    let model = Model::new(vec![pump_line::sysml_package()]);
    let sysml = sysml_emit::emit_model(&model);
    assert!(
        sysml.contains("attribute flights : Integer default 5"),
        "{sysml}"
    );
    let report = sysml_analyze::lint_model("pumps", &model);
    let unit: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.code == "missing_physical_unit")
        .collect();
    assert!(unit.is_empty(), "{unit:#?}");
    let pl: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.code.starts_with("PL"))
        .collect();
    assert!(pl.is_empty(), "{pl:#?}");
    let audit = sysml_analyze::audit_model_with_stdlib("pumps", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
}
