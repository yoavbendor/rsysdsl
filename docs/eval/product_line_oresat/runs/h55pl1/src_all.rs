/// The product core.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The cards every OreSat product has, wired once. Provenance: cards.csv of oresat0, oresat0_5, oresat1.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub c3: C3Card,
        #[sysml::part]
        pub battery_1: BatteryCard,
        /// Four solar modules (OreSat0 has 4; OreSat0.5 and OreSat1 add two more in a feature).
        #[sysml::part]
        pub solar_modules: [SolarModule; 4],
        #[sysml::part]
        pub star_tracker_1: StarTracker,
        #[sysml::part]
        pub gps: GpsReceiver,
        #[sysml::part]
        pub adcs: AdcsCard,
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

    /// Two more solar modules on the 2U satellites (the core has four). Provenance: cards.csv oresat0_5 and oresat1 (solar_5, solar_6).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarModule {
        #[sysml::part]
        pub extra_solar_modules: [SolarModule; 2],
    }

    /// Four reaction wheels. Provenance: cards.csv oresat0_5 and oresat1 (rw_1..rw_4).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheelKit {
        #[sysml::part]
        pub reaction_wheels: [ReactionWheel; 4],
    }

    /// Cirrus Flux Camera payload: CFC processor (with its CFC sensor). Provenance: cards.csv oresat0_5 and oresat1.
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcPayload {
        #[sysml::part]
        pub cfc_processor: CfcProcessor,
    }

    /// Diode test card (OreSat0.5 only). Provenance: cards.csv oresat0_5 (diode_test).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTest {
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

    /// CAN bus port between cards. Provenance: OreSat bus subsystems › Microcontrollers (line 281): "communicate using the CAN bus".
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CanBusPort {}

    /// Radio link port (UHF downlink, L band uplink).
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct RadioLinkPort {}

    /// Abstract processor: the microcontroller family a card runs on (cards.csv processor column).
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct ProcessorBase {}

    /// MCXN processor (cards.csv processor mcxn, OreSat1 only).
    #[sysml::module]
    #[sysml::specializes(ProcessorBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct McxnProcessor {}

    /// Abstract card: every OreSat card talks on the CAN bus. Provenance: OreSat bus subsystems (line 281).
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct CardBase {
        #[sysml::port]
        pub can: CanBusPort,
    }

    /// Abstract card with a radio link (C3 and DxWiFi).
    #[sysml::module(abstract)]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct RadioCard {
        #[sysml::port]
        pub radio: RadioLinkPort,
    }

    /// C3 onboard computer card (processor octavo in cards.csv). Provenance: OreSat bus subsystems (line 67); cards.csv oresat0, oresat0_5, oresat1.
    #[sysml::module]
    #[sysml::specializes(RadioCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3Card {
        #[sysml::attr(unit = "Hz", tbd_value = "no UHF downlink frequency is stated in the sources")]
        pub uhf_downlink_frequency: Quantity<f64>,
        #[sysml::attr(unit = "Hz", tbd_value = "no L band uplink frequency is stated in the sources")]
        pub l_band_frequency: Quantity<f64>,
    }

    /// Battery card (processor stm32 on oresat0 and oresat0_5). Provenance: OreSat bus subsystems (line 67); cards.csv battery_1.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 67): "a card gives us a capacity of 7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 67): "at 5.2 Ah = 37 Wh"
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub capacity: Quantity<f64>,
        #[sysml::part]
        pub processor: ProcessorBase,
    }

    /// Battery card on the mcxn processor (OreSat1). Provenance: cards.csv oresat1 (battery_1, processor mcxn).
    #[sysml::module(variant_of = BatteryCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCardMcxn {
        #[sysml::part(redefines = "processor")]
        pub processor: McxnProcessor,
    }

    /// Solar module, one per 1U face (processor stm32 on oresat0 and oresat0_5, mcxn on oresat1). Provenance: OreSat bus subsystems (line 67); cards.csv solar_N.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 67): "We get about 2 watts/module in full sun."
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power: Quantity<f64>,
    }

    /// Star tracker card (processor octavo). Provenance: cards.csv star_tracker_1.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTracker {}

    /// GPS receiver card (processor octavo). Provenance: cards.csv gps.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsReceiver {}

    /// ADCS card (processor stm32 on oresat0 and oresat0_5). Provenance: cards.csv adcs.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {
        #[sysml::part]
        pub processor: ProcessorBase,
    }

    /// ADCS card on the mcxn processor (OreSat1). Provenance: cards.csv oresat1 (adcs, processor mcxn).
    #[sysml::module(variant_of = AdcsCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCardMcxn {
        #[sysml::part(redefines = "processor")]
        pub processor: McxnProcessor,
    }

    /// Reaction wheel with its motor control board (processor stm32). Provenance: cards.csv rw_1..rw_4; OreSat bus subsystems › Attitude Control System (line 189): "We use 4 reaction wheels".
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheel {}

    /// DxWiFi long distance WiFi card (processor octavo). Provenance: cards.csv dxwifi; OreSat Live mission (line 211).
    #[sysml::module]
    #[sysml::specializes(RadioCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiRadio {}

    /// CFC sensor, child of the CFC processor (no processor of its own). Provenance: cards.csv cfc_sensor (oresat0_5, oresat1).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensor {}

    /// CFC processor card (processor octavo) with its CFC sensor as child. Provenance: cards.csv cfc_processor, child cfc_sensor (oresat0_5, oresat1).
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessor {
        #[sysml::part]
        pub cfc_sensor: CfcSensor,
    }

    /// Diode test card (processor stm32). Provenance: cards.csv diode_test (oresat0_5 only).
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestCard {}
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

    /// OreSat0 (1U): the core only. Provenance: cards.csv oresat0.
    #[sysml::product(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {}

    /// OreSat0.5 (2U): core, extra solar modules, reaction wheels, CFC payload, diode test. Provenance: cards.csv oresat0_5.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModule, ReactionWheelKit, CfcPayload, DiodeTest))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {}

    /// OreSat1 (2U): core, extra solar modules, reaction wheels, CFC payload, with the mcxn battery and ADCS cards. Provenance: cards.csv oresat1.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModule, ReactionWheelKit, CfcPayload), adapt(battery_1 = BatteryCardMcxn, adcs = AdcsCardMcxn))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {}
}
