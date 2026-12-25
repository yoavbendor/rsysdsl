/// The product core: modules every OreSat satellite has.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The OreSat Bus Core: base modules shared by all products.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub c3_onboard_computer: C3OnboardComputer,
        #[sysml::part]
        pub battery_card: BatteryCard,
        /// Source: Rows of oresat0/cards.csv (line 3): OreSat0 has solar_1 through solar_4 (4 total)
        #[sysml::part(mult = "4")]
        pub solar_module: SolarModule,
        #[sysml::part]
        pub star_tracker: StarTracker,
        #[sysml::part]
        pub gps_receiver: GPSReceiver,
        #[sysml::part]
        pub adcs_card: ADCSCard,
        #[sysml::part]
        pub dxwifi_radio: DxWiFiRadio,
        #[sysml::part]
        pub backplane: Backplane,
        #[sysml::part]
        pub end_cards: EndCards,
        #[sysml::part]
        pub end_caps: EndCaps,
        #[sysml::part]
        pub structure_frame: StructureFrame,
    }
}
/// Product features: optional modules and subsystems.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Extra Solar Modules: OreSat0.5 and OreSat1 have 6 total (core has 4, feature adds 2).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarModules {
        /// Source: Rows of oresat0_5/cards.csv (line 21): OreSat0.5 has solar_1 through solar_6 (6 total)
        #[sysml::part(mult = "2")]
        pub extra_solar: SolarModule,
    }

    /// Reaction Wheel Option: 4 reaction wheels for attitude control (OreSat0.5 and OreSat1).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheelOption {
        /// Source: Rows of oresat0_5/cards.csv (line 21): OreSat0.5 has rw_1 through rw_4 (4 total)
        #[sysml::part(mult = "4")]
        pub reaction_wheel: ReactionWheel,
    }

    /// CFC Payload: Cirrus Flux Camera processor and sensor (OreSat0.5 only).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct CFCPayload {
        #[sysml::part]
        pub cfc_processor: CFCProcessor,
        #[sysml::part]
        pub cfc_sensor: CFCSensor,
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
/// The module library for OreSat cards and subsystems.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN bus interface between cards.
    #[sysml::interface]
    pub struct CANBusLink {
        #[sysml::end]
        pub src: CANPort,
        #[sysml::end]
        pub dst: Conjugated<CANPort>,
    }

    /// CAN port for card communication.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CANPort {}

    /// Power distribution port.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct PowerPort {}

    /// Requirement: Battery card shall provide 37 Wh capacity.
    #[sysml::requirement(id = "REQ-BATT-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 89): 'Each battery card has two independent battery packs on it. Each pack is 2 Lithium Ion 18650 cells in series, so a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh.'")]
    pub struct BatteryCapacityReq {
        #[sysml::attr(unit = "J", default = 133200.0)]
        pub min_capacity: Quantity<f64>,
    }

    /// Requirement: Solar module shall provide ~2 W in full sun.
    #[sysml::requirement(id = "REQ-SOLAR-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 89): 'Each module has two 30% efficient GaAs solar cells, a built-in custom maximum power point tracker, and full telemetry. We get about 2 watts/module in full sun.'")]
    pub struct SolarPowerReq {
        #[sysml::attr(unit = "W", default = 2.0)]
        pub power_output: Quantity<f64>,
    }

    /// Base card module: common interface for all cards with CAN and power.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct CardModule {
        #[sysml::attr(unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub can_bus: CANPort,
        #[sysml::port]
        pub power: PowerPort,
    }

    /// Base for OreSat1 card variants: redefines mass for mcxn processor versions.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct CardModuleVariant {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// C3 Onboard Computer: ARM Cortex M4, 16 GB eMMC, UHF transceiver, L band receiver.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3OnboardComputer {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// C3 variant for OreSat1 with octavo processor.
    #[sysml::module(variant_of = C3OnboardComputer)]
    #[sysml::specializes(CardModuleVariant)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3OnboardComputerOreSat1 {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Battery Card: 2 independent packs, 7.2 V nominal, 5.2 Ah, 37 Wh capacity.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[sysml::satisfy(req = BatteryCapacityReq, id = "REQ-BATT-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 89): "Each battery card has two independent battery packs on it. Each pack is 2 Lithium Ion 18650 cells in series, so a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh."
        #[sysml::attr(unit = "J", default = 133200.0)]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "7.2 V (nominal)"
        #[sysml::attr(unit = "V", default = 7.2)]
        pub nominal_voltage: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Battery Card variant for OreSat1 with mcxn processor.
    #[sysml::module(variant_of = BatteryCard)]
    #[sysml::specializes(CardModuleVariant)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCardOreSat1 {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Solar Module: 2 GaAs cells, 30% efficient, ~2 W in full sun.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[sysml::satisfy(req = SolarPowerReq, id = "REQ-SOLAR-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 89): "Each module has two 30% efficient GaAs solar cells, a built-in custom maximum power point tracker, and full telemetry. We get about 2 watts/module in full sun."
        #[sysml::attr(unit = "W", default = 2.0)]
        pub power_output: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Solar Module variant for OreSat1 with mcxn processor.
    #[sysml::module(variant_of = SolarModule)]
    #[sysml::specializes(CardModuleVariant)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModuleOreSat1 {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Star Tracker: ON Semi AR0134 camera for attitude determination.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTracker {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// GPS Receiver: Software-defined radio GPS with Maxim MAX2771 IC.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct GPSReceiver {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// ADCS Card: Attitude control with magnetometers, IMU, and control logic.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct ADCSCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// ADCS Card variant for OreSat1 with mcxn processor.
    #[sysml::module(variant_of = ADCSCard)]
    #[sysml::specializes(CardModuleVariant)]
    #[derive(Debug, Clone, Copy)]
    pub struct ADCSCardOreSat1 {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Reaction Wheel: Motor control for attitude adjustment.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheel {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// DxWiFi Radio: Communication module.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWiFiRadio {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// CFC Processor: Cirrus Flux Camera processor card.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct CFCProcessor {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// CFC Sensor: Cirrus Flux Camera SWIR sensor.
    #[sysml::module]
    #[sysml::specializes(CardModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct CFCSensor {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Base structural module: bus components without CAN/power ports.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct StructuralModule {
        #[sysml::attr(unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Backplane: Connects all cards with power, data, and RF signals.
    #[sysml::module]
    #[sysml::specializes(StructuralModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct Backplane {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// End Cards: Top and bottom card slots for antennas and solar integration.
    #[sysml::module]
    #[sysml::specializes(StructuralModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct EndCards {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// End Caps: Protective boards on +Z and -Z sides with magnetometers.
    #[sysml::module]
    #[sysml::specializes(StructuralModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct EndCaps {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Structure Frame: Aluminum frame, scalable 1U to 3U.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct StructureFrame {
        #[sysml::attr(unit = "m", tbd_value = "height varies by form factor; 1U = 0.1 m, 2U = 0.2 m")]
        pub height: Quantity<f64>,
        #[sysml::attr(unit = "kg", tbd_value = "no mass values in sources")]
        pub mass: Quantity<f64>,
    }

    /// Structure Frame variant for 1U CubeSats.
    #[sysml::module(variant_of = StructureFrame)]
    #[derive(Debug, Clone, Copy)]
    pub struct StructureFrame1U {
        /// Source: OreSat0 › Flight Heritage, we want it (line 57): "a 1U CubeSat"
        #[sysml::attr(redefines = "height", unit = "m", default = 0.1)]
        pub height: Quantity<f64>,
    }

    /// Structure Frame variant for 2U CubeSats.
    #[sysml::module(variant_of = StructureFrame)]
    #[derive(Debug, Clone, Copy)]
    pub struct StructureFrame2U {
        /// Source: Oregon's Second Satellite! (line 49): "OreSat0.5 is a 2U CubeSat"
        #[sysml::attr(redefines = "height", unit = "m", default = 0.2)]
        pub height: Quantity<f64>,
    }
}
/// The products: three OreSat satellites.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0: 1U CubeSat, flight heritage mission with core subsystems only.
    #[sysml::product(core = OresatBusCore, adapt(structure_frame = StructureFrame1U))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 › Flight Heritage, we want it (line 57): "It was launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "m", default = 525000.0)]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat0.5: 2U CubeSat, ADCS and CFC technology demonstration.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheelOption, CFCPayload), adapt(structure_frame = StructureFrame2U))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {
        /// Source: 2024-08-16: Launch (line 71): "It was deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(unit = "m", default = 510000.0)]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1: 2U CubeSat, flagship mission with ADCS and reaction wheels.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheelOption), adapt(c3_onboard_computer = C3OnboardComputerOreSat1, battery_card = BatteryCardOreSat1, solar_module = SolarModuleOreSat1, adcs_card = ADCSCardOreSat1, structure_frame = StructureFrame2U))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {
        #[sysml::attr(unit = "m", tbd_value = "OreSat1 orbit altitude not yet launched; planned for ISS deployment")]
        pub orbit_altitude: Quantity<f64>,
    }
}
