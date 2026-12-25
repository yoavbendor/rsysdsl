/// The product core - modules every OreSat satellite has.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The base modules every OreSat product has, wired once.
    #[sysml::product_core]
    pub struct OresatBusCore {
        /// C3 Onboard Computer - ARM Cortex M4 with 16 GB eMMC memory.
        #[sysml::part]
        pub c3: C3Computer,

        /// Battery card for power storage.
        #[sysml::part]
        pub battery: BatteryCard,

        /// Solar modules for power generation (4 for 1U, 6 for 2U).
        #[sysml::part]
        pub solar: [SolarModule; 4],

        /// Star Tracker for attitude determination.
        #[sysml::part]
        pub star_tracker: StarTracker,

        /// GPS Receiver for position and timing.
        #[sysml::part]
        pub gps: GpsReceiver,

        /// ADCS Card for attitude control.
        #[sysml::part]
        pub adcs: AdcsCard,

        /// DxWiFi Radio for communication.
        #[sysml::part]
        pub dxwifi: DxWifiRadio,

        /// End Cards for antenna connections.
        #[sysml::part]
        pub end_cards: EndCards,

        /// Backplane for interconnection.
        #[sysml::part]
        pub backplane: Backplane,

        /// Antenna for RF communication.
        #[sysml::part]
        pub antenna: Antenna,

        /// Frame Structure.
        #[sysml::part]
        pub frame: FrameStructure,
    }
}
/// Product features - optional modules for specific satellites.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Extra Battery Card - OreSat0.5 and OreSat1 have 2 battery cards total.
    #[sysml::feature(core = OresatBusCore)]
    pub struct ExtraBatteryCardFeature {
        #[sysml::part]
        pub extra_battery: BatteryCard,
    }

    /// Extra Solar Modules - OreSat0.5 and OreSat1 have 6 solar modules total.
    #[sysml::feature(core = OresatBusCore)]
    pub struct ExtraSolarModulesFeature {
        #[sysml::part]
        pub extra_solar_1: SolarModule,
        #[sysml::part]
        pub extra_solar_2: SolarModule,
    }

    /// ADCS Feature - Reaction wheels for attitude control (OreSat0.5 and OreSat1).
    #[sysml::feature(core = OresatBusCore)]
    pub struct AdcsFeature {
        #[sysml::part]
        pub rw_1: ReactionWheel,
        #[sysml::part]
        pub rw_2: ReactionWheel,
        #[sysml::part]
        pub rw_3: ReactionWheel,
        #[sysml::part]
        pub rw_4: ReactionWheel,
    }

    /// Payload Feature - Cirrus Flux Camera (OreSat0.5 and OreSat1).
    #[sysml::feature(core = OresatBusCore)]
    pub struct PayloadFeature {
        #[sysml::part]
        pub cfc_proc: CfcProcessor,
        #[sysml::part]
        pub cfc_sens: CfcSensor,
    }
}
//! `OresatBus` product line, scaffolded by `rsysdsl new --product-line`.
//!
//! Four layer packages (keep it this way as the line grows; PATTERNS Pattern 11):
//! 1. `OresatBusModules`  - every module once (`#[sysml::module]`), and named module variants
//!    (`#[sysml::module(variant_of = M)]`, redefining what differs). Ports live here too.
//! 2. `OresatBusCore`     - the product core: the base modules every product has, wired once.
//! 3. `OresatBusFeatures` - product features: optional modules and their wiring to the core
//!    (`core.<usage>.<port>`); `requires(..)` / `excludes(..)`; feature variants with `adapt(..)`.
//! 4. `OresatBusProducts` - each product = core + `features(..)` + `adapt(usage = Variant)`
//!    (+ product-specific parts: a SW capability, an approval sticker).
//!
//! Never put every product in one package. Verify after every change:
//! ```text
//! cargo test            # run inside this crate's directory
//! cargo run -q --bin emit-oresat-bus -- -o target/oresat_bus.sysml --omit-std
//! rsysdsl audit --files target/oresat_bus.sysml --stdlib --strict --pretty
//! rsysdsl lint --files target/oresat_bus.sysml --strict --format markdown
//! rsysdsl product-matrix --files target/oresat_bus.sysml --format markdown
//! ```
//!
//! Gaps in the source are TBDs, never invented values (`tbd_value = "reason"`).

//! Split layout: each package lives in its own file (`src/modules.rs`, `src/core.rs`, `src/features.rs`, `src/products.rs`); edit those, not this
//! file. Every attribute with a value needs a `/// Source: <doc> › <section> (line N): "quote"` line.

use sysml_dsl::prelude::*;

include!("modules.rs");

include!("core.rs");

include!("features.rs");

include!("products.rs");

/// The product line: the four layer packages.
pub fn build_model() -> Model {
    Model::new(vec![
        modules::sysml_package(),
        core::sysml_package(),
        features::sysml_package(),
        products::sysml_package(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};
    use sysml_emit::emit_model;

    #[test]
    fn model_emits_and_audits_zero_errors_zero_warnings() {
        let model = build_model();
        let audit = audit_model_with_stdlib("oresat_bus", &model, None, None, true);
        assert!(
            audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
            "oresat_bus audit failed: {audit:#?}\n--- SYSML ---\n{}",
            emit_model(&model)
        );
    }

    #[test]
    fn model_is_lint_clean() {
        let report = lint_model("oresat_bus", &build_model());
        assert!(report.clean && report.summary.warning_count == 0, "lint findings: {:#?}", report.findings);
    }

    #[test]
    fn every_product_slice_audits_on_its_own() {
        let model = build_model();
        for p in sysml_analyze::product_line::product_matrix(&model).products {
            let slice = sysml_ir::products::product_slice(&model, &p).unwrap();
            let audit = audit_model_with_stdlib(&p, &slice, None, None, true);
            assert!(audit.ok && audit.validation_warnings == 0, "{p}: {audit:#?}");
        }
    }

    #[test]
    fn every_tbd_has_a_reason() {
        for t in sysml_analyze::collect_tbd_ledger(&build_model()) {
            assert!(!t.reason.trim().is_empty(), "TBD without a reason: {t:#?}");
        }
    }
}
/// The module library for OreSat card bus.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN port for card communication.
    #[sysml::port]
    pub struct CanPort {}

    /// Power port for distribution.
    #[sysml::port]
    pub struct PowerPort {}

    /// Abstract base for cards with CAN and power input.
    #[sysml::module(abstract)]
    pub struct CardWithPowerInput {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CanPort,
        #[sysml::port]
        pub power_in: Conjugated<PowerPort>,
    }

    /// Abstract base for cards with CAN and power output.
    #[sysml::module(abstract)]
    pub struct CardWithPowerOutput {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CanPort,
        #[sysml::port]
        pub power_out: PowerPort,
    }

    /// C3 Onboard Computer - ARM Cortex M4 with integrated radio and power control.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct C3Computer {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: C3 card mass")]
        pub mass: Quantity<f64>,
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 16 GB eMMC memory")]
        pub memory_gb: f64,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// Battery Card - Lithium Ion 18650 cells with fuel gauging.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerOutput)]
    pub struct BatteryCard {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: battery card mass")]
        pub mass: Quantity<f64>,
        #[sysml::attr(unit = "J", tbd_value = "skeleton: capacity 37 Wh")]
        pub capacity: Quantity<f64>,
        #[sysml::attr(unit = "V", tbd_value = "skeleton: nominal voltage 7.2 V")]
        pub voltage: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_out: PowerPort,
    }

    /// Solar Module - GaAs cells with maximum power point tracker.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerOutput)]
    pub struct SolarModule {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: solar module mass")]
        pub mass: Quantity<f64>,
        #[sysml::attr(unit = "W", tbd_value = "skeleton: power output 2 W in full sun")]
        pub power_output: Quantity<f64>,
        #[sysml::attr(dimensionless, tbd_value = "skeleton: GaAs cell efficiency 30%")]
        pub efficiency: f64,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_out: PowerPort,
    }

    /// Star Tracker - ON Semi AR0134 camera for attitude determination.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct StarTracker {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: star tracker mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// GPS Receiver - Software defined radio GPS with Maxim MAX2771 IC.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct GpsReceiver {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: GPS receiver mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// ADCS Card - Attitude Determination and Control System.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct AdcsCard {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: ADCS card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// Reaction Wheel - Motor control for attitude control.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct ReactionWheel {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: reaction wheel mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// DxWiFi Radio - Communication module.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct DxWifiRadio {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: DxWiFi mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// CFC Processor - Cirrus Flux Camera processor card.
    #[sysml::module]
    #[sysml::specializes(CardWithPowerInput)]
    pub struct CfcProcessor {
        #[sysml::attr(redefines = "mass", budget = "mass", unit = "kg", tbd_value = "skeleton: CFC processor mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CanPort,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
    }

    /// CFC Sensor - Cirrus Flux Camera SWIR sensor.
    #[sysml::module]
    pub struct CfcSensor {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: CFC sensor mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub power_in: Conjugated<PowerPort>,
    }

    /// End Cards - Top and bottom card slots with antenna connections.
    #[sysml::module]
    pub struct EndCards {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: end cards mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CanPort,
    }

    /// Backplane - Connects all cards with power, data, and RF signals.
    #[sysml::module]
    pub struct Backplane {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: backplane mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_hub: CanPort,
        #[sysml::port]
        pub power_hub: PowerPort,
    }

    /// Frame Structure - Aluminum frame for 1U or 2U CubeSat.
    #[sysml::module]
    pub struct FrameStructure {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: frame mass")]
        pub mass: Quantity<f64>,
        #[sysml::attr(unit = "m", tbd_value = "skeleton: frame height")]
        pub height: Quantity<f64>,
    }

    /// Antenna - Deployable tri-band turnstile antenna.
    #[sysml::module]
    pub struct Antenna {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: antenna mass")]
        pub mass: Quantity<f64>,
    }
}
/// The products - OreSat0, OreSat0.5, and OreSat1 satellites.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0 - 1U CubeSat for flight heritage testing.
    /// Launched March 15, 2022 to 525 km sun-synchronous orbit.
    #[sysml::product(core = OresatBusCore)]
    pub struct OreSat0 {
        /// Source: OreSat0 > Flight Heritage, we want it (line 57): "a 1U CubeSat"
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 1U form factor")]
        pub form_factor_u: f64,
        /// Source: OreSat0 > Flight Heritage, we want it (line 57): "launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "km", tbd_value = "skeleton: orbit altitude 525 km")]
        pub orbit_altitude: Quantity<f64>,
        /// Source: Rows of oresat0/cards.csv (line 3): 4 solar modules (solar_1 through solar_4)
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 4 solar modules")]
        pub solar_module_count: f64,
    }

    /// OreSat0.5 - 2U CubeSat for ADCS and CFC payload demonstration.
    /// Launched August 16, 2024 to 510 km sun-synchronous orbit.
    #[sysml::product(core = OresatBusCore, features(ExtraBatteryCardFeature, ExtraSolarModulesFeature, AdcsFeature, PayloadFeature))]
    pub struct OreSat05 {
        /// Source: OreSat0.5 > Oregon's Second Satellite! (line 49): "a 2U CubeSat"
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 2U form factor")]
        pub form_factor_u: f64,
        /// Source: OreSat0.5 > 2024-08-16: Launch (line 163): "deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "km", tbd_value = "skeleton: orbit altitude 510 km")]
        pub orbit_altitude: Quantity<f64>,
        /// Source: Rows of oresat0_5/cards.csv (line 21): 6 solar modules (solar_1 through solar_6)
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 6 solar modules")]
        pub solar_module_count: f64,
    }

    /// OreSat1 - 2U CubeSat with full ADCS and CFC payload.
    /// Original flagship mission with two independent missions.
    #[sysml::product(core = OresatBusCore, features(ExtraBatteryCardFeature, ExtraSolarModulesFeature, AdcsFeature, PayloadFeature))]
    pub struct OreSat1 {
        /// Source: OreSat > Bringing Space to oregon (line 49): "a 2U CubeSat"
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 2U form factor")]
        pub form_factor_u: f64,
        /// Source: Rows of oresat1/cards.csv (line 21): orbit altitude not specified
        #[sysml::attr(unit = "km", tbd_value = "skeleton: orbit altitude TBD")]
        pub orbit_altitude: Quantity<f64>,
        /// Source: Rows of oresat1/cards.csv (line 21): 6 solar modules (solar_1 through solar_6)
        #[sysml::attr(dimensionless, tbd_value = "skeleton: 6 solar modules")]
        pub solar_module_count: f64,
        /// Source: OreSat > Bringing Space to oregon (line 49): "two independent missions"
        #[sysml::attr(dimensionless, tbd_value = "skeleton: number of missions")]
        pub mission_count: f64,
    }
}
