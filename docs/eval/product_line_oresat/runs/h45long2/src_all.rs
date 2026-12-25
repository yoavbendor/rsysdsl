// ===== core.rs
/// The product core: base modules every OreSat satellite has.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The core OreSat bus: structure, power, computer, and basic sensors.
    /// Every product (OreSat0, OreSat0.5, OreSat) includes this core.
    #[sysml::product_core]
    pub struct OresatBusCore {
        /// Source: OreSat bus subsystems (line 89): "The OreSat bus system uses 4 anodized Aluminum frames bolted together"
        #[sysml::part]
        pub structure: CubeSatStructure,

        /// Source: OreSat bus subsystems (line 89): "Each 1U face of the OreSat structure can have a single solar module. That's 4 boards for a 1U"
        #[sysml::part]
        pub solar_modules: [SolarModule; 4],

        /// Source: OreSat bus subsystems (line 119): "Each battery card has two independent battery packs"
        #[sysml::part]
        pub battery: BatteryCard,

        /// Source: OreSat bus subsystems (line 119): "ARM Cortex M4 on board computer"
        #[sysml::part]
        pub computer: C3Computer,

        /// Source: OreSat bus subsystems (line 119): "The backplane connects all of the OreSat cards together"
        #[sysml::part]
        pub backplane: Backplane,

        /// Source: OreSat bus subsystems (line 119): "The End Cards are the top and bottom most card slots"
        #[sysml::part]
        pub end_cards: [EndCard; 2],

        /// Source: OreSat bus subsystems (line 119): "The End Caps are boards that fit on the very outer surface"
        #[sysml::part]
        pub end_caps: [EndCap; 2],

        /// Source: OreSat bus subsystems (line 119): "The tri-band, four element, deployable turnstile antenna"
        #[sysml::part]
        pub antenna: DeployableAntenna,

        /// Source: Attitude Determination System (ADS) (line 147): "This card has a ON Semi AR0134 camera"
        #[sysml::part]
        pub star_tracker: StarTracker,

        /// Source: Attitude Determination System (ADS) (line 147): "Our software defined radio GPS receiver"
        #[sysml::part]
        pub gps: GPSReceiver,
    }
}
// ===== features.rs
/// Product features: optional subsystems added to the core.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Extra solar modules for 2U satellites (core has 4 for 1U; 2U adds 4 more).
    #[sysml::feature(core = OresatBusCore)]
    pub struct ExtraSolarModules {
        /// Source: OreSat bus subsystems (line 89): "Each 1U face of the OreSat structure can have a single solar module."
        #[sysml::part]
        pub extra_solar: [SolarModule; 4],
    }

    /// Reaction wheels and magnetometers for attitude control.
    #[sysml::feature(core = OresatBusCore)]
    pub struct ReactionWheelsOption {
        /// Source: Attitude Control System (ACS) (line 189): "We use 4 reaction wheels to precisely control which way OreSat is pointed."
        #[sysml::part]
        pub reaction_wheels: [ReactionWheel; 4],

        /// Source: Attitude Determination System (ADS) (line 147): "2x Memsic HMC3883A magnetometers are on each End Cap"
        #[sysml::part]
        pub magnetometers: [Magnetometer; 2],
    }

    /// Cirrus Flux Camera (CFC) mission: processor and sensor cards for cloud imaging.
    #[sysml::feature(core = OresatBusCore)]
    pub struct CFCMission {
        /// Source: Cirrus Flux Cam mission (line 247): "These two card controls the CFC camera and cooler."
        #[sysml::part]
        pub cfc_processor: CFCProcessorCard,

        #[sysml::part]
        pub cfc_sensor: CFCSensorCard,
    }

    /// OreSat Live mission: WiFi transmitter, antenna, and camera for live video.
    #[sysml::feature(core = OresatBusCore)]
    pub struct OreSatLiveMission {
        /// Source: OreSat Live mission (line 211): "This is our long distance WiFi system"
        #[sysml::part]
        pub dxwifi: DxWiFiCard,

        /// Source: OreSat Live mission (line 211): "The helical or high gain antenna is the spiral, single-pronged antenna on the +Z face"
        #[sysml::part]
        pub helical_antenna: HelicalAntenna,

        /// Source: OreSat Live mission (line 211): "high resolution USB camera"
        #[sysml::part]
        pub live_camera: OreSatLiveCamera,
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
/// The module library for OreSat CubeSat cards and subsystems.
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

    /// CAN port for card interconnection.
    #[sysml::port]
    pub struct CANPort {}

    /// Power distribution port.
    #[sysml::port]
    pub struct PowerPort {}

    /// Radio frequency port.
    #[sysml::port]
    pub struct RFPort {}

    /// Requirement: solar module power output in full sun.
    #[sysml::requirement(id = "REQ-SOLAR-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 89): 'We get about 2 watts/module in full sun.'")]
    pub struct SolarPowerReq {
        #[sysml::attr(default = 2.0, unit = "W")]
        pub min_power_per_module: Quantity<f64>,
    }

    /// Requirement: battery energy storage capacity.
    #[sysml::requirement(id = "REQ-BATTERY-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 119): 'a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh.'")]
    pub struct BatteryCapacityReq {
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub nominal_capacity: Quantity<f64>,
    }

    /// Requirement: C3 computer storage capacity.
    #[sysml::requirement(id = "REQ-C3-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 119): '16 GB eMMC memory'")]
    pub struct C3StorageReq {
        #[sysml::attr(default = 16.0, unit = "GB", custom_unit = "gigabytes")]
        pub emmc_storage: Quantity<f64>,
    }

    /// Abstract base for CubeSat cards: common power, data, and mass attributes.
    #[sysml::module(abstract)]
    pub struct CardBase {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port]
        pub can_bus: CANPort,
    }

    /// Abstract base for cards with RF transmission capability.
    #[sysml::module(abstract)]
    #[sysml::specializes(CardBase)]
    pub struct CardWithRadio {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port]
        pub rf_port: RFPort,
    }

    /// Abstract base for passive structures (non-card components).
    #[sysml::module(abstract)]
    pub struct PassiveStructure {
        #[sysml::attr(budget = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }

    /// Abstract base for antennas: RF ports and mass only.
    #[sysml::module(abstract)]
    #[sysml::specializes(PassiveStructure)]
    pub struct AntennaBase {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub rf_port: RFPort,
    }

    /// Solar module: generates power from sunlight.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[sysml::satisfy(req = SolarPowerReq, id = "REQ-SOLAR-001")]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 89): "We get about 2 watts/module in full sun."
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power_output: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port]
        pub power_out: PowerPort,
    }

    /// Battery card: stores energy and manages power distribution.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    #[sysml::satisfy(req = BatteryCapacityReq, id = "REQ-BATTERY-001")]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 119): "a card gives us a capacity of 7.2 V (nominal) at 5.2 Ah = 37 Wh."
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 119): "7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port]
        pub power_out: PowerPort,
    }

    /// C3 onboard computer: main flight computer and radio.
    #[sysml::module]
    #[sysml::specializes(CardWithRadio)]
    #[sysml::satisfy(req = C3StorageReq, id = "REQ-C3-001")]
    pub struct C3Computer {
        /// Source: OreSat bus subsystems (line 119): "16 GB eMMC memory"
        #[sysml::attr(default = 16.0, unit = "GB", custom_unit = "gigabytes")]
        pub storage: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub rf_port: RFPort,
    }

    /// Backplane: interconnects all cards with power, data, and RF signals.
    #[sysml::module]
    #[sysml::specializes(PassiveStructure)]
    pub struct Backplane {
        /// Source: OreSat bus subsystems (line 119): "The backplane connects all of the OreSat cards together"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }

    /// End card: top/bottom card slot holding deployable antennas.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct EndCard {
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// End cap: protective board on top/bottom of satellite.
    #[sysml::module]
    #[sysml::specializes(PassiveStructure)]
    pub struct EndCap {
        /// Source: OreSat bus subsystems (line 119): "The End Caps are boards that fit on the very outer surface"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }

    /// Deployable tri-band turnstile antenna.
    #[sysml::module]
    #[sysml::specializes(AntennaBase)]
    pub struct DeployableAntenna {
        /// Source: OreSat bus subsystems (line 119): "The tri-band, four element, deployable turnstile antenna"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub rf_port: RFPort,
        #[sysml::port]
        pub l_band_port: RFPort,
        #[sysml::port]
        pub gps_port: RFPort,
    }

    /// Star tracker: determines satellite attitude from star images.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct StarTracker {
        /// Source: Attitude Determination System (ADS) (line 147): "This card has a ON Semi AR0134 camera that takes images of stars."
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// GPS receiver: software-defined radio GPS.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct GPSReceiver {
        /// Source: Attitude Determination System (ADS) (line 147): "Our software defined radio GPS receiver is a space-based GPS receiver"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port]
        pub gps_antenna: Conjugated<RFPort>,
    }

    /// Reaction wheel: for precise attitude control.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct ReactionWheel {
        /// Source: Attitude Control System (ACS) (line 189): "We use 4 reaction wheels to precisely control which way OreSat is pointed."
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// Magnetometer: measures Earth's magnetic field.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct Magnetometer {
        /// Source: Attitude Determination System (ADS) (line 147): "2x Memsic HMC3883A magnetometers are on each End Cap"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// CFC processor card: controls Cirrus Flux Camera.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct CFCProcessorCard {
        /// Source: Cirrus Flux Cam mission (line 247): "These two card controls the CFC camera and cooler."
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// CFC sensor card: SWIR camera for cirrus cloud imaging.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct CFCSensorCard {
        /// Source: Cirrus Flux Cam mission (line 247): "We use multi-angle shots from a short wave infrared camera to map cirrus clouds."
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// DxWiFi card: long-distance WiFi transmitter.
    #[sysml::module]
    #[sysml::specializes(CardWithRadio)]
    pub struct DxWiFiCard {
        /// Source: OreSat Live mission (line 211): "This is our long distance WiFi system"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
        #[sysml::port(redefines)]
        pub rf_port: RFPort,
    }

    /// Helical antenna: high-gain antenna for video transmission.
    #[sysml::module]
    #[sysml::specializes(AntennaBase)]
    pub struct HelicalAntenna {
        /// Source: OreSat Live mission (line 211): "The helical or high gain antenna is the spiral, single-pronged antenna on the +Z face"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub rf_port: RFPort,
    }

    /// OreSat Live camera: high-resolution imaging system.
    #[sysml::module]
    #[sysml::specializes(CardBase)]
    pub struct OreSatLiveCamera {
        /// Source: OreSat Live mission (line 211): "high resolution USB camera"
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<PowerPort>,
        #[sysml::port(redefines)]
        pub can_bus: CANPort,
    }

    /// CubeSat structure frame: 1U or 2U aluminum frame.
    #[sysml::module]
    #[sysml::specializes(PassiveStructure)]
    pub struct CubeSatStructure {
        /// Source: OreSat bus subsystems (line 89): "The OreSat bus system uses 4 anodized Aluminum frames bolted together"
        #[sysml::attr(dimensionless, tbd_value = "size in CubeSat units (1U or 2U)")]
        pub size_units: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }

    /// 1U CubeSat structure variant.
    #[sysml::module(variant_of = CubeSatStructure)]
    pub struct CubeSatStructure1U {
        /// Source: OreSat0 (line 1): "a 1U CubeSat"
        #[sysml::attr(redefines = "size_units", default = 1.0, dimensionless)]
        pub size_units: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }

    /// 2U CubeSat structure variant.
    #[sysml::module(variant_of = CubeSatStructure)]
    pub struct CubeSatStructure2U {
        /// Source: OreSat0.5 (line 1): "OreSat0.5 is a 2U CubeSat"
        #[sysml::attr(redefines = "size_units", default = 2.0, dimensionless)]
        pub size_units: Quantity<f64>,
        #[sysml::attr(redefines = "mass", unit = "kg", tbd_value = "no mass specification in sources")]
        pub mass: Quantity<f64>,
    }
}
// ===== products.rs
/// The OreSat product line: three satellites built from the shared bus.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0: 1U CubeSat for flight heritage testing.
    /// Launched March 15, 2022 to 525 km sun-synchronous orbit.
    /// 1U form factor lacks room for reaction wheels; uses passive attitude determination only.
    #[sysml::product(core = OresatBusCore, adapt(structure = CubeSatStructure1U))]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "a 1U CubeSat"
        #[sysml::attr(default = 1.0, dimensionless)]
        pub size: Quantity<f64>,

        /// Source: 2022-03-15: Launch on ASTRA LV009 (line 163): "OreSat0 was successfully deployed"
        #[sysml::attr(default = 525.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat0.5: 2U CubeSat for ADCS and CFC technology demonstration.
    /// Launched August 16, 2024 to 510 km sun-synchronous orbit.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheelsOption, CFCMission), adapt(structure = CubeSatStructure2U))]
    pub struct OreSat05 {
        /// Source: OreSat0.5 (line 1): "OreSat0.5 is a 2U CubeSat"
        #[sysml::attr(default = 2.0, dimensionless)]
        pub size: Quantity<f64>,

        /// Source: 2024-08-16: Launch (line 71): "It was deployed into a 510 km sun synchronous low earth orbit (SSO)"
        #[sysml::attr(default = 510.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat (OreSat1): 2U CubeSat flagship with OreSat Live and ADCS missions.
    /// Planned for deployment from ISS in early spring 2025.
    #[sysml::product(core = OresatBusCore, features(ExtraSolarModules, ReactionWheelsOption, OreSatLiveMission), adapt(structure = CubeSatStructure2U))]
    pub struct OreSat {
        /// Source: OreSat (line 1): "OreSat is a 2U CubeSat"
        #[sysml::attr(default = 2.0, dimensionless)]
        pub size: Quantity<f64>,

        /// Source: OreSat (line 1): "will be deployed into low earth orbit (LEO)"
        #[sysml::attr(unit = "m", tbd_value = "planned orbit altitude from ISS deployment not specified in sources")]
        pub orbit_altitude: Quantity<f64>,
    }
}
