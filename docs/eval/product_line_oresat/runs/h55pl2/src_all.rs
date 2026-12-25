/// The product core.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The cards every OreSat bus satellite has, wired once on the CAN bus to the C3.
    #[sysml::product_core]
    #[sysml::connect(from = battery_card.can, to = c3.can)]
    #[sysml::connect(from = star_tracker.can, to = c3.can)]
    #[sysml::connect(from = gps.can, to = c3.can)]
    #[sysml::connect(from = adcs_card.can, to = c3.can)]
    #[sysml::connect(from = dxwifi.can, to = c3.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub c3: C3Card,
        #[sysml::part]
        pub battery_card: BatteryCard,
        #[sysml::part]
        pub solar_module: [SolarModule; 4],
        #[sysml::part]
        pub star_tracker: StarTracker,
        #[sysml::part]
        pub gps: GpsReceiver,
        #[sysml::part]
        pub adcs_card: AdcsCard,
        #[sysml::part]
        pub dxwifi: DxWifiRadio,
    }
}
/// Product features.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Two more solar modules on OreSat0.5 (the core has four).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarModule {
        #[sysml::part]
        pub extra_solar_module: [SolarModule; 2],
    }

    /// Two more solar modules on OreSat1, the MCXN processor variant (the core has four).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarModuleOreSat1 {
        #[sysml::part]
        pub extra_solar_module: [SolarModuleOreSat1; 2],
    }

    /// Four reaction wheels of the 2U satellites with an attitude control system, each wired to the C3.
    #[sysml::feature(core = OresatBusCore)]
    #[sysml::connect(from = reaction_wheel[0].can, to = core.c3.can)]
    #[sysml::connect(from = reaction_wheel[1].can, to = core.c3.can)]
    #[sysml::connect(from = reaction_wheel[2].can, to = core.c3.can)]
    #[sysml::connect(from = reaction_wheel[3].can, to = core.c3.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct AttitudeControlSystemACS {
        #[sysml::part]
        pub reaction_wheel: [ReactionWheel; 4],
    }

    /// Cirrus Flux Camera payload: the CFC processor, with its sensor as a child part.
    #[sysml::feature(core = OresatBusCore)]
    #[sysml::connect(from = cfc_processor.can, to = core.c3.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct CirrusFluxCameraCFC {
        #[sysml::part]
        pub cfc_processor: CfcProcessor,
    }

    /// Diode test card, flown on OreSat0.5 only.
    #[sysml::feature(core = OresatBusCore)]
    #[sysml::connect(from = diode_test.can, to = core.c3.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestFeature {
        #[sysml::part]
        pub diode_test: DiodeTestCard,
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
/// The module library.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN bus link between the cards on the backplane.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CanPort {}

    /// RF link of the C3 radio (UHF downlink, L band uplink).
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct RfLinkPort {}

    /// Abstract base of every card on the bus: its CAN port.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatCard {
        #[sysml::port]
        pub can: CanPort,
    }

    /// STM32 microcontroller (the cards.csv processor value stm32).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Stm32Microcontroller {
        #[sysml::attr(tbd_value = "not stated in sources: STM32 processor core clock", unit = "Hz")]
        pub core_clock: Quantity<f64>,
    }

    /// MCXN microcontroller (the cards.csv processor value mcxn): the variant of the STM32 part.
    #[sysml::module(variant_of = Stm32Microcontroller)]
    #[derive(Debug, Clone, Copy)]
    pub struct McxnMicrocontroller {
        #[sysml::attr(redefines = "coreClock", tbd_value = "not stated in sources: MCXN processor core clock", unit = "Hz")]
        pub core_clock: Quantity<f64>,
    }

    /// The C3 onboard computer card; the CAN bus master.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3Card {
        #[sysml::attr(tbd_value = "not stated in sources: UHF downlink frequency", unit = "Hz")]
        pub uhf_frequency: Quantity<f64>,
        #[sysml::attr(tbd_value = "not stated in sources: L band uplink frequency", unit = "Hz")]
        pub l_band_frequency: Quantity<f64>,
        #[sysml::port(redefines = "can")]
        pub can: Conjugated<CanPort>,
        #[sysml::port]
        pub uhf_downlink: RfLinkPort,
        #[sysml::port]
        pub l_band_uplink: Conjugated<RfLinkPort>,
    }

    /// Battery card: two battery packs.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 67): "a card gives us a capacity of 7.2 V (nominal)  at 5.2 Ah = 37 Wh"
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 67): "a card gives us a capacity of 7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
        #[sysml::part]
        pub processor: Stm32Microcontroller,
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// OreSat1 battery card: the MCXN processor.
    #[sysml::module(variant_of = BatteryCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCardOreSat1 {
        #[sysml::part(redefines = "processor")]
        pub processor: McxnMicrocontroller,
    }

    /// Solar module on one 1U face of the structure.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 67): "We get about 2 watts/module in full sun."
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::part]
        pub processor: Stm32Microcontroller,
    }

    /// OreSat1 solar module: the MCXN processor.
    #[sysml::module(variant_of = SolarModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModuleOreSat1 {
        #[sysml::part(redefines = "processor")]
        pub processor: McxnMicrocontroller,
    }

    /// Star tracker card.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTracker {
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// SDR GPS receiver card.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsReceiver {
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// Attitude control (ADCS) card.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {
        #[sysml::part]
        pub processor: Stm32Microcontroller,
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// OreSat1 ADCS card: the MCXN processor.
    #[sysml::module(variant_of = AdcsCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCardOreSat1 {
        #[sysml::part(redefines = "processor")]
        pub processor: McxnMicrocontroller,
    }

    /// DxWiFi long distance WiFi radio card.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiRadio {
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// Reaction wheel with its motor control board.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheel {
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// CFC sensor (SWIR camera), a child of the CFC processor.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensor {}

    /// CFC processor card (camera and cooler control), with its sensor as a child part.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessor {
        #[sysml::part]
        pub cfc_sensor: CfcSensor,
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }

    /// Diode test card.
    #[sysml::module]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestCard {
        #[sysml::port(redefines = "can")]
        pub can: CanPort,
    }
}
/// The products.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0: 1U CubeSat with the core cards only.
    #[sysml::product(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "a 1U CubeSat that provides"
        #[sysml::attr(default = 1.0, dimensionless)]
        pub size_u: f64,
        /// Source: OreSat0 (line 1): "It was launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(default = 525.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat0.5: 2U CubeSat with the reaction wheels, CFC, diode test and the two extra solar modules.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModule, AttitudeControlSystemACS, CirrusFluxCameraCFC, DiodeTestFeature))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {
        /// Source: Oregon's Second Satellite! (line 49): "OreSat0.5 is a 2U CubeSat"
        #[sysml::attr(default = 2.0, dimensionless)]
        pub size_u: f64,
        /// Source: Oregon's Second Satellite! (line 49): "deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(default = 510.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1: 2U CubeSat with the reaction wheels and CFC, MCXN processors on the battery, solar and ADCS cards.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModuleOreSat1, AttitudeControlSystemACS, CirrusFluxCameraCFC), adapt(battery_card = BatteryCardOreSat1, solar_module = SolarModuleOreSat1, adcs_card = AdcsCardOreSat1))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {
        /// Source: OreSat (line 1): "OreSat is a 2U CubeSat"
        #[sysml::attr(default = 2.0, dimensionless)]
        pub size_u: f64,
        /// Source: not stated in sources: OreSat1 orbit altitude
        #[sysml::attr(tbd_value = "not stated in sources: OreSat1 orbit altitude", unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }
}
