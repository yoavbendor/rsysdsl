// ===== core.rs
/// The product core: modules every OreSat satellite has.
/// Source: OreSat bus subsystems (line 67): "card-cage design, so teams of students can work independently on different cards"
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The OreSat Bus Core: base modules shared by all products.
    /// Source: Rows of oresat0/cards.csv (line 13): C3, Battery, 4 Solar modules, Star Tracker, GPS, ADCS, DxWiFi
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub c3_onboard_computer: C3OnboardComputer,
        #[sysml::part]
        pub battery_card: BatteryCard,
        #[sysml::part]
        pub solar_module: [SolarModule; 4],
        #[sysml::part]
        pub star_tracker: StarTracker,
        #[sysml::part]
        pub gps_receiver: GpsReceiver,
        #[sysml::part]
        pub adcs_card: AdcsCard,
        #[sysml::part]
        pub dxwifi_radio: DxWifiRadio,
        #[sysml::part]
        pub backplane: Backplane,
        #[sysml::part]
        pub structure_frame: StructureFrame,
        #[sysml::part]
        pub end_cards: EndCards,
        #[sysml::part]
        pub end_caps: EndCaps,
        #[sysml::part]
        pub antenna: Antenna,
    }
}
// ===== features.rs
/// Product features: optional modules for some satellites.
/// Source: Rows of oresat0_5/cards.csv (line 21): OreSat0.5 and OreSat1 have 6 solar modules and 4 reaction wheels
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Extra Solar Modules feature (OreSat0.5 and OreSat1 have 6 total, core has 4).
    /// Source: Rows of oresat0_5/cards.csv (line 21): solar_5 and solar_6 in addition to core's 4
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarModules {
        #[sysml::part]
        pub extra_solar_module: [SolarModule; 2],
    }

    /// Reaction Wheel feature (attitude control actuators).
    /// Source: Rows of oresat0_5/cards.csv (line 21): 4 reaction wheels for OreSat0.5 and OreSat1
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheels {
        #[sysml::part]
        pub reaction_wheel: [ReactionWheel; 4],
    }

    /// CFC Payload feature (Cirrus Flux Camera for science).
    /// Source: Rows of oresat0_5/cards.csv (line 21): CFC processor and sensor for OreSat0.5 and OreSat1
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcPayload {
        #[sysml::part]
        pub cfc_processor: CfcProcessor,
        #[sysml::part]
        pub cfc_sensor: CfcSensor,
    }
}
// ===== lib.rs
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
// ===== modules.rs
/// The module library for OreSat CubeSat cards.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN bus interface between cards.
    #[sysml::interface]
    #[derive(Debug, Clone, Copy)]
    pub struct CanBusLink {
        #[sysml::end]
        pub src: CanPort,
        #[sysml::end]
        pub dst: Conjugated<CanPort>,
    }

    /// CAN port for card communication.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CanPort {}

    /// Power distribution port.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct PowerPort {}

    /// Battery capacity requirement.
    #[sysml::requirement(id = "REQ-BATTERY-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 89): \"a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh\"")]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCapacityReq {
        /// Source: OreSat bus subsystems (line 89): "37 Wh"
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub min_capacity: Quantity<f64>,
    }

    /// Solar power output requirement.
    #[sysml::requirement(id = "REQ-SOLAR-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 67): \"We get about 2 watts/module in full sun\"")]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarPowerReq {
        /// Source: OreSat bus subsystems (line 67): "2 watts/module in full sun"
        #[sysml::attr(default = 2.0, unit = "W")]
        pub nominal_power: Quantity<f64>,
    }

    /// Abstract base for CAN-connected cards.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct CanCard {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: card mass")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CanPort,
        #[sysml::port]
        pub power: PowerPort,
    }

    /// C3 Onboard Computer module (ARM Cortex M4).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3OnboardComputer {}

    /// Battery Card module (Lithium Ion 18650 cells).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[sysml::satisfy(req = BatteryCapacityReq, id = "REQ-BATTERY-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 89): "Each battery card has two independent battery packs on it. Each pack is 2 Lithium Ion 18650 cells in series, so a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh."
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
    }

    /// Battery Card variant with mcxn processor (OreSat1).
    #[sysml::module]
    #[sysml::specializes(BatteryCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCardMcxn {}

    /// Solar Module (GaAs cells with MPPT).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[sysml::satisfy(req = SolarPowerReq, id = "REQ-SOLAR-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 67): "Each module has two 30% efficient GaAs solar cells, a built-in custom maximum power point tracker, and full telemetry. We get about 2 watts/module in full sun."
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power_output: Quantity<f64>,
    }

    /// Solar Module variant with mcxn processor (OreSat1).
    #[sysml::module]
    #[sysml::specializes(SolarModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModuleMcxn {}

    /// Star Tracker module (attitude determination).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTracker {}

    /// GPS Receiver module.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsReceiver {}

    /// ADCS (Attitude Determination and Control System) Card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {}

    /// ADCS Card variant with mcxn processor (OreSat1).
    #[sysml::module]
    #[sysml::specializes(AdcsCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCardMcxn {}

    /// DxWiFi Radio module.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiRadio {}

    /// Reaction Wheel module (attitude control actuator).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheel {}

    /// CFC (Cirrus Flux Camera) Processor module.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessor {}

    /// CFC (Cirrus Flux Camera) Sensor module (power only, no CAN).
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensor {}

    /// Backplane (power, data, RF distribution).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Backplane {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: backplane mass")]
        pub mass: Quantity<f64>,
    }

    /// Structure Frame (aluminum, scalable 1U to 3U).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct StructureFrame {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: structure frame mass")]
        pub mass: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 67): "The OreSat bus system uses 4 anodized Aluminum frames bolted together to make a robust, lightweight, and vaguely inexpensive CubeSat structure that can be scaled from 1U to 3U."
        #[sysml::attr(unit = "m", tbd_value = "skeleton: frame height (1U = 0.1 m)")]
        pub height: Quantity<f64>,
    }

    /// End Cards (top and bottom card slots).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct EndCards {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: end cards mass")]
        pub mass: Quantity<f64>,
    }

    /// End Caps (protective covers for +/- Z faces).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct EndCaps {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: end caps mass")]
        pub mass: Quantity<f64>,
    }

    /// Deployable Antenna (tri-band turnstile).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Antenna {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "skeleton: antenna mass")]
        pub mass: Quantity<f64>,
    }
}
// ===== products.rs
/// The OreSat product line: three satellites.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0: 1U CubeSat, flight heritage mission.
    #[sysml::product(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "525 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "m", default = 525.0 * KM)]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat0.5: 2U CubeSat, ADCS and CFC technology demonstration.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheels, CfcPayload))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {
        /// Source: OreSat0.5 (line 1): "510 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "m", default = 510.0 * KM)]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1: 2U CubeSat, flagship mission with dual payloads.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheels, CfcPayload), adapt(battery_card = BatteryCardMcxn, solar_module = SolarModuleMcxn, adcs_card = AdcsCardMcxn))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {
        /// Source: OreSat (line 1): "2U CubeSat that will be deployed into low earth orbit (LEO)"
        #[sysml::attr(unit = "m", tbd_value = "skeleton: OreSat1 orbit altitude (not yet launched)")]
        pub orbit_altitude: Quantity<f64>,
    }
}
