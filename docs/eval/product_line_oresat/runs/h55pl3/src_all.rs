/// The product core.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The cards every OreSat bus satellite has, wired once on the CAN bus.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = battery.can, to = c3.can)]
    #[sysml::connect(from = star_tracker.can, to = c3.can)]
    #[sysml::connect(from = gps.can, to = c3.can)]
    #[sysml::connect(from = adcs.can, to = c3.can)]
    #[sysml::connect(from = dxwifi.can, to = c3.can)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub c3: C3Card,
        #[sysml::part]
        pub battery: BatteryCard,
        #[sysml::part]
        pub solar: [SolarModule; 4],
        #[sysml::part]
        pub star_tracker: StarTrackerCard,
        #[sysml::part]
        pub gps: GpsCard,
        #[sysml::part]
        pub adcs: AdcsCard,
        #[sysml::part]
        pub dxwifi: DxWifiCard,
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

    /// Two more solar modules on the 6-module satellites.
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarExpansion {
        #[sysml::part]
        pub extra_solar: [SolarModule; 2],
    }

    /// Four reaction wheels with their control cards.
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheels {
        /// Source: Attitude Control System (ACS) (line 189): "We use 4 reaction wheels to precisely control which way OreSat is pointed."
        #[sysml::part]
        pub rw: [ReactionWheelCard; 4],
    }

    /// Cirrus Flux Camera payload: the CFC processor assembly (processor with its sensor).
    #[sysml::feature(core = OresatBusCore)]
    #[sysml::connect(from = cfc_processor.can, to = core.c3.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcPayload {
        #[sysml::part]
        pub cfc_processor: CfcProcessorCard,
    }

    /// Diode test card (flown on OreSat0.5 only).
    #[sysml::feature(core = OresatBusCore)]
    #[sysml::connect(from = diode_test.can, to = core.c3.can)]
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
/// The module library: each OreSat bus card is defined once here.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// CAN bus link between the cards (the microcontrollers communicate over the CAN bus).
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CanPort {}

    /// Abstract card on the CAN bus: every card except the CFC sensor has this port.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct CanCard {
        #[sysml::port]
        pub can: CanPort,
    }

    /// C3 onboard computer card: the hub that the other cards connect to on the CAN bus.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3Card {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// Battery card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// Solar module: one per 1U face of the structure.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 89): "We get about 2 watts/module in full sun."
        #[sysml::attr(unit = "W", default = 2.0)]
        pub output_power: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// Star tracker card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTrackerCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// GPS card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// ADCS card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// DxWiFi card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
    }

    /// Reaction wheel card: one per reaction wheel motor.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheelCard {}

    /// CFC sensor (the camera, a child of the CFC processor).
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensorCard {}

    /// CFC processor card, with its CFC sensor as a part.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessorCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        #[sysml::part]
        pub cfc_sensor: CfcSensorCard,
    }

    /// Diode test card.
    #[sysml::module]
    #[sysml::specializes(CanCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestCard {
        #[sysml::port(redefines)]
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

    /// OreSat0: 1U, the core only. Its battery card is v3.0 (38 Wh) and its UHF/L band/L1 band antenna frequencies are stated on the same page.
    #[sysml::product(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "a 1U CubeSat that provides"
        #[sysml::attr(dimensionless, default = 1.0)]
        pub size_u: f64,
        /// Source: OreSat0 (line 1): "It was launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(default = 525.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
        /// Source: THANK YOU (line 126): "UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz"
        #[sysml::attr(default = 436.5 * MHZ, unit = "Hz")]
        pub uhf_downlink: Quantity<f64>,
        /// Source: THANK YOU (line 126): "UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz"
        #[sysml::attr(default = 1.265 * GHZ, unit = "Hz")]
        pub l_band: Quantity<f64>,
        /// Source: THANK YOU (line 126): "UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz"
        #[sysml::attr(default = 1.575 * GHZ, unit = "Hz")]
        pub l1_band: Quantity<f64>,
        /// Source: THANK YOU (line 126): "2x 2S1P packs of 18650 Li Ion cells (2x 7.2Vnom @ 2.6 Ah = 38 Wh of storage)"
        #[sysml::attr(default = 38.0 * WH, unit = "J")]
        pub battery_capacity: Quantity<f64>,
    }

    /// OreSat0.5: 2U, with the solar expansion, reaction wheels, CFC payload and diode test.
    #[sysml::product(core = OresatBusCore, features(SolarExpansion, ReactionWheels, CfcPayload, DiodeTest))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {
        /// Source: OreSat0.5 (line 1): "OreSat0.5 is a 2U CubeSat that is a technology demonstration"
        #[sysml::attr(dimensionless, default = 2.0)]
        pub size_u: f64,
        /// Source: 2024-08-16: Launch (line 71): "deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(default = 510.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1 (called OreSat on its page): 2U, with the solar expansion, reaction wheels and CFC payload. Processor: MCXN on its battery, solar and ADCS cards (STM32 on OreSat0 and OreSat0.5).
    #[sysml::product(core = OresatBusCore, features(SolarExpansion, ReactionWheels, CfcPayload))]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {
        /// Source: Bringing Space to oregon (line 49): "OreSat is a 2U CubeSat that will be deployed"
        #[sysml::attr(dimensionless, default = 2.0)]
        pub size_u: f64,
        /// No source read gives an OreSat1 orbit altitude: the OreSat page (line 49) says only "deployed into low earth orbit (LEO) from the International Space Station".
        #[sysml::attr(unit = "m", tbd_value = "no orbit altitude is stated in the sources read")]
        pub orbit_altitude: Quantity<f64>,
    }
}
