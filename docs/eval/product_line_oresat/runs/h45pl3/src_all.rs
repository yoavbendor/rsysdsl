/// The OreSat bus core - modules every product has.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// Battery capacity requirement - every OreSat must have at least 37 Wh.
    #[sysml::requirement(id = "REQ-BATT-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 89): 'a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh'")]
    pub struct BatteryCapacityReq {
        /// Minimum battery capacity per card.
        #[sysml::attr(default = 133200.0, unit = "J")]
        pub min_capacity: Quantity<f64>,
    }

    /// Solar power requirement - each module must generate at least 2W in full sun.
    #[sysml::requirement(id = "REQ-SOLAR-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 67): 'We get about 2 watts/module in full sun'")]
    pub struct SolarPowerReq {
        /// Minimum power output per solar module in full sun.
        #[sysml::attr(default = 2.0, unit = "W")]
        pub min_power: Quantity<f64>,
    }

    /// The base modules every OreSat product has, wired once.
    /// OreSat0 (1U) uses this core with 4 solar modules.
    /// OreSat0.5 and OreSat1 (2U) add 2 more solar modules via ExtraSolarModuleFeature.
    #[sysml::product_core]
    #[sysml::satisfy(req = BatteryCapacityReq, id = "REQ-BATT-001")]
    #[sysml::satisfy(req = SolarPowerReq, id = "REQ-SOLAR-001")]
    pub struct OresatBusCore {
        /// C3 onboard computer with ARM Cortex M4.
        #[sysml::part]
        pub c3: C3Computer,

        /// Battery card with 37 Wh capacity.
        #[sysml::part]
        pub battery: BatteryCard,

        /// Four solar modules (1U configuration; 2U adds 2 more via feature).
        /// Source: Rows of oresat0/cards.csv (line 3): solar_1 through solar_4
        #[sysml::part]
        pub solar: [SolarModule; 4],

        /// Star tracker for attitude determination.
        #[sysml::part]
        pub star_tracker: StarTracker,

        /// GPS receiver for position and timing.
        #[sysml::part]
        pub gps: GPSReceiver,

        /// ADCS card for attitude control.
        #[sysml::part]
        pub adcs: ADCSCard,

        /// DxWiFi radio for communication.
        #[sysml::part]
        pub dxwifi: DxWiFiRadio,

        /// End card for antenna connections.
        #[sysml::part]
        pub end_card: EndCard,

        /// Backplane interconnecting all cards.
        #[sysml::part]
        pub backplane: Backplane,

        /// Structure frame (1U for OreSat0; 2U for OreSat0.5 and OreSat1).
        #[sysml::part]
        pub frame: StructureFrame,
    }
}
/// OreSat product features - optional modules and subsystems.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Extra solar modules for 2U satellites (2 additional modules).
    /// OreSat0.5 and OreSat1 each have 6 total solar modules (4 in core + 2 in this feature).
    /// Source: Rows of oresat0_5/cards.csv (line 3): solar_1 through solar_6; Rows of oresat1/cards.csv (line 3): solar_1 through solar_6
    #[sysml::feature(core = OresatBusCore)]
    pub struct ExtraSolarModuleFeature {
        /// Two additional solar modules for 2U configuration.
        #[sysml::part]
        pub extra_solar: [SolarModule; 2],
    }

    /// Reaction wheel option for 3-axis attitude control.
    /// OreSat0.5 and OreSat1 each have 4 reaction wheels.
    /// Source: Rows of oresat0_5/cards.csv (line 13): rw_1 through rw_4; Rows of oresat1/cards.csv (line 13): rw_1 through rw_4
    #[sysml::feature(core = OresatBusCore)]
    pub struct ReactionWheelFeature {
        /// Four reaction wheels for momentum exchange.
        #[sysml::part]
        pub reaction_wheels: [ReactionWheel; 4],
    }

    /// Cirrus Flux Camera payload for OreSat0.5.
    /// Only OreSat0.5 includes this feature; OreSat1 does not fly CFC.
    /// Source: Rows of oresat0_5/cards.csv (line 18-19): cfc_processor, cfc_sensor
    #[sysml::feature(core = OresatBusCore)]
    pub struct CFCPayloadFeature {
        /// CFC processor card for image processing.
        #[sysml::part]
        pub cfc_processor: CFCProcessorCard,

        /// CFC sensor card with SWIR camera.
        #[sysml::part]
        pub cfc_sensor: CFCSensorCard,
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
/// The OreSat card bus module library.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN bus interface between cards.
    #[sysml::interface]
    pub struct CANBusLink {
        #[sysml::end] pub src: CANPort,
        #[sysml::end] pub dst: Conjugated<CANPort>,
    }

    /// CAN port for card communication.
    #[sysml::port]
    pub struct CANPort {}

    /// Power distribution interface.
    #[sysml::interface]
    pub struct PowerBusLink {
        #[sysml::end] pub src: PowerPort,
        #[sysml::end] pub dst: Conjugated<PowerPort>,
    }

    /// Power port for distribution.
    #[sysml::port]
    pub struct PowerPort {}

    /// Base card - abstract parent for all bus cards.
    #[sysml::module(abstract)]
    pub struct BusCard {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CANPort,
        #[sysml::port]
        pub power: PowerPort,
    }

    /// Power-generating card - abstract parent for cards that produce power.
    #[sysml::module(abstract)]
    #[sysml::specializes(BusCard)]
    pub struct PowerGeneratingCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: power-generating card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
        #[sysml::port]
        pub power_out: PowerPort,
    }

    /// C3 Onboard Computer - ARM Cortex M4 with radio and power control.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct C3Computer {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: C3 card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// Battery Card - 37 Wh capacity with fuel gauging and monitoring.
    #[sysml::module]
    #[sysml::specializes(PowerGeneratingCard)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 89): "a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh"
        #[sysml::attr(default = 133200.0, unit = "J")]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "a card gives us a capacity of 7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: battery card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power_out: PowerPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// Solar Module - 2W power generation with MPPT.
    #[sysml::module]
    #[sysml::specializes(PowerGeneratingCard)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 67): "We get about 2 watts/module in full sun"
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power_output: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: solar module mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power_out: PowerPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// Star Tracker - attitude determination sensor.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct StarTracker {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: star tracker mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// GPS Receiver - position and timing.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct GPSReceiver {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: GPS receiver mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// ADCS Card - attitude control system.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct ADCSCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: ADCS card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// Reaction Wheel - momentum exchange for attitude control.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct ReactionWheel {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: reaction wheel mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// DxWiFi Radio - communication payload.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct DxWiFiRadio {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: DxWiFi radio mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// CFC Processor Card - Cirrus Flux Camera image processing.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct CFCProcessorCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: CFC processor card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// CFC Sensor Card - SWIR camera sensor and cooler control.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct CFCSensorCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: CFC sensor card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// End Card - top/bottom card with antenna connections.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    pub struct EndCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "skeleton: end card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub power: PowerPort,
    }

    /// Backplane - interconnects all cards with power, data, and RF.
    /// Passive interconnect module with no active ports; cards connect through it.
    #[sysml::module]
    pub struct Backplane {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: backplane mass")]
        pub mass: Quantity<f64>,
    }

    /// Structure Frame - aluminum frame for 1U or 2U CubeSat.
    /// Passive structural module; cards mount to it.
    #[sysml::module]
    pub struct StructureFrame {
        #[sysml::attr(unit = "m", tbd_value = "skeleton: frame height (1U=0.1m, 2U=0.2m)")]
        pub height: Quantity<f64>,
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: frame mass")]
        pub mass: Quantity<f64>,
    }
}
/// The OreSat product line - three satellites built from the shared bus.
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
        /// Source: OreSat0 (line 1): "launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(default = 525000.0, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat0.5 - 2U CubeSat with ADCS and Cirrus Flux Camera.
    /// Launched August 16, 2024 to 510 km sun-synchronous orbit.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModuleFeature, ReactionWheelFeature, CFCPayloadFeature))]
    pub struct OreSat05 {
        /// Source: OreSat0.5 (line 1): "deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(default = 510000.0, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1 - 2U CubeSat with dual missions (OreSat Live and CFC).
    /// Flagship satellite with full ADCS and reaction wheels.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModuleFeature, ReactionWheelFeature))]
    pub struct OreSat1 {
        /// Source: OreSat (line 1): "deployed into low earth orbit (LEO) from the International Space Station (ISS)"
        #[sysml::attr(unit = "m", tbd_value = "no specific altitude stated for OreSat1 in sources")]
        pub orbit_altitude: Quantity<f64>,
    }
}
