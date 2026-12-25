//! Integration tests for Haiku-friendly DSL ergonomics:
//! - auto-injected Debug/Clone/Default derives
//! - unit-struct marker `#[sysml::item]`
//! - bare `redefines` flag and `snake_case` `redefines = "..."` normalization
//! - inferred `[T; N]` multiplicity without redundant `mult = "..."`
//! - compile-time SI unit conversion constants (`37.0 * WH`, `6.0 * BAR`, `7.5 * KW`)
//! - `require_source` accepting requirement rationale `Source:` for limit fields
//! - auto-inserted `ScalarValues::*`, `SI::*`, `ModelingMetadata::*` imports

use sysml_analyze::{audit_model_with_stdlib, lint_model};
use sysml_dsl::prelude::*;
use sysml_emit::emit_model;

#[sysml::package(name = "ErgoTypes", require_source)]
pub mod types {
    use super::*;

    /// Marker flow item with no dummy TBD attributes.
    #[sysml::item]
    pub struct HydraulicFlow;

    /// Directed hydraulic outlet port.
    #[sysml::port]
    pub struct HydraulicPort {
        #[sysml::out_item]
        pub flow: HydraulicFlow,
    }

    /// Typed hydraulic pipe interface.
    #[sysml::interface]
    pub struct HydraulicPipe {
        #[sysml::end]
        pub src: HydraulicPort,
        #[sysml::end]
        pub dst: Conjugated<HydraulicPort>,
    }
}

#[sysml::package(name = "ErgoRequirements", require_source)]
pub mod requirements {
    use super::*;

    /// Discharge pressure rating (no duplicate `/// Source:` needed on limit field).
    #[sysml::requirement(id = "PUMP-REQ-001")]
    #[sysml::rationale("Source: Pump datasheet › Ratings (line 4): \"rated to 6 bar\"")]
    #[sysml::require_constraint(actual_pressure <= max_pressure)]
    pub struct PressureReq {
        #[sysml::attr(default = 6.0 * BAR, unit = "Pa")]
        pub max_pressure: Quantity<f64>,
        #[sysml::attr(unit = "Pa", evidence)]
        pub actual_pressure: Quantity<f64>,
    }
}

#[sysml::package(name = "ErgoSubsystems", require_source)]
#[sysml::import("ErgoTypes::*")]
pub mod subsystems {
    use super::requirements::*;
    use super::types::*;
    use super::*;

    /// Single impeller blade.
    #[sysml::part]
    pub struct Impeller {}

    /// Abstract pump platform declaring shared attributes once.
    #[sysml::part(abstract)]
    #[sysml::satisfy(req = PressureReq, id = "PUMP-REQ-001")]
    pub struct PumpBase {
        #[sysml::attr(unit = "kg", tbd_value = "varies by variant")]
        pub dry_mass: Quantity<f64>,
        #[sysml::attr(unit = "W", tbd_value = "varies by variant")]
        pub rated_power: Quantity<f64>,
        #[sysml::attr(unit = "J", tbd_value = "varies by variant")]
        pub battery_energy: Quantity<f64>,
        /// Inferred multiplicity [4] from `[Impeller; 4]` without explicit `mult = "4"`.
        #[sysml::part]
        pub impellers: [Impeller; 4],
        #[sysml::port]
        pub out: HydraulicPort,
    }

    /// Variant P40 using bare `redefines`, snake_case `redefines`, and compile-time SI conversions.
    #[sysml::part]
    #[sysml::specializes(PumpBase)]
    pub struct PumpP40 {
        /// Source: Pump datasheet › P40 (line 9): "dry mass 19.3 kg"
        #[sysml::attr(redefines, default = 19.3, unit = "kg")]
        pub dry_mass: Quantity<f64>,
        /// Source: Pump datasheet › P40 (line 10): "motor rated 7.5 kW"
        #[sysml::attr(redefines = "rated_power", default = 7.5 * KW, unit = "W")]
        pub rated_power: Quantity<f64>,
        /// Source: Pump datasheet › P40 (line 11): "backup pack 37 Wh"
        #[sysml::attr(redefines, default = 37.0 * WH, unit = "J")]
        pub battery_energy: Quantity<f64>,
        /// Source: Pump datasheet › P40 (line 12): "service every 2 days"
        #[sysml::attr(default = 2.0 * DAY, unit = "s")]
        pub service_interval: Quantity<f64>,
        #[sysml::port(redefines)]
        pub out: HydraulicPort,
    }

    /// Downstream hydraulic manifold.
    #[sysml::part]
    pub struct Manifold {
        #[sysml::port]
        pub inlet: Conjugated<HydraulicPort>,
    }
}

#[sysml::package(name = "ErgoContext", require_source)]
#[sysml::import("ErgoTypes::*")]
#[sysml::import("ErgoSubsystems::*")]
pub mod context {
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    /// Top-level pump test bench wiring P40 to the manifold.
    #[sysml::part]
    #[sysml::connect(interface = HydraulicPipe, name = "discharge", from = pump.out, to = manifold.inlet)]
    pub struct PumpBench {
        #[sysml::part]
        pub pump: PumpP40,
        #[sysml::part]
        pub manifold: Manifold,
    }
}

#[test]
fn ergonomics_model_compiles_emits_audits_and_lints_clean() {
    let model = Model::new(vec![
        types::sysml_package(),
        requirements::sysml_package(),
        subsystems::sysml_package(),
        context::sysml_package(),
    ]);
    let sysml = emit_model(&model);

    // Compile-time unit conversions evaluated to exact SI in SysML and Rust Default
    assert!(
        sysml.contains("600000.0 [Pa]"),
        "6.0 * BAR -> 600000.0 [Pa]\n{sysml}"
    );
    assert!(
        sysml.contains("7500.0 [W]"),
        "7.5 * KW -> 7500.0 [W]\n{sysml}"
    );
    assert!(
        sysml.contains("133200.0 [J]"),
        "37.0 * WH -> 133200.0 [J]\n{sysml}"
    );
    assert!((subsystems::PumpP40::default().battery_energy.value - 133200.0).abs() < 1e-6);
    assert!(
        sysml.contains("172800.0 [s]"),
        "2.0 * DAY -> 172800.0 [s]\n{sysml}"
    );
    assert!((subsystems::PumpP40::default().service_interval.value - 2.0 * DAY).abs() < 1e-6);

    // Bare and snake_case redefines emitted as camelCase SysML redefinitions
    assert!(sysml.contains(":>> dryMass"), "{sysml}");
    assert!(sysml.contains(":>> ratedPower"), "{sysml}");
    assert!(sysml.contains(":>> batteryEnergy"), "{sysml}");

    // Array multiplicity inferred automatically
    assert!(sysml.contains("part impellers[4] : Impeller"), "{sysml}");

    // Auto-inserted standard SysML imports
    assert!(sysml.contains("private import SI::*;"), "{sysml}");
    assert!(
        sysml.contains("private import ModelingMetadata::*;"),
        "{sysml}"
    );

    // Strict OMG stdlib audit + lint clean
    let audit = audit_model_with_stdlib("ergonomics", &model, None, None, true);
    assert!(audit.stdlib_loaded);
    assert!(
        audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
        "audit failed: {audit:#?}\n{sysml}"
    );
    let lint = lint_model("ergonomics", &model);
    assert!(lint.clean, "lint findings: {:#?}", lint.findings);
}
