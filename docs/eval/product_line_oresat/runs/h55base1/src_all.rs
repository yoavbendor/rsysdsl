/// STEP 4 of 4 — Layer 4 (`OresatBusContext`): the single top-level context composing the satellites.
#[sysml::package(name = "OresatBusContext", require_source)]
#[sysml::import("OresatBusTypes::*")]
#[sysml::import("OresatBusSubsystems::*")]
pub mod context {
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    /// Top-level OreSat product line: the three satellites built from the OreSat card bus.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatBusSystem {
        #[sysml::part]
        pub oresat0: OreSat0,
        #[sysml::part]
        pub oresat05: OreSat05,
        #[sysml::part]
        pub oresat1: OreSat1,
    }
}
//! `OresatBus` system model, scaffolded by `rsysdsl new`.
//!
//! Layered structure (keep it this way as the model grows):
//! 1. `OresatBusTypes`        - payload items, ports, interfaces (the "arrows").
//! 2. `OresatBusRequirements` - requirements with document provenance.
//! 3. `OresatBusSubsystems`   - reusable part definitions (the "boxes"); each realizing part
//!    carries `#[sysml::satisfy(...)]` for the requirements it meets.
//! 4. `OresatBusContext`      - ONE top-level context part composing subsystems with `#[sysml::connect]`.
//!
//! A package may only use elements from packages listed above it. Using types (ports, items)
//! needs `#[sysml::import("<Package>::*")]` (SysML side) AND `use super::<module>::*;` (Rust side);
//! `#[sysml::satisfy]` of a requirement in another package needs only the Rust `use`.
//!
//! Verify after every change (`rsysdsl` = `cargo install --path crates/sysml-cli` in the rsysdsl
//! repo, or run it there as `cargo run -q -p sysml-cli -- ...`):
//! ```text
//! cargo test            # run inside this crate's directory
//! cargo run -q --bin emit-oresat-bus -- -o target/oresat_bus.sysml --omit-std
//! rsysdsl audit --files target/oresat_bus.sysml --stdlib --strict --pretty
//! rsysdsl lint --files target/oresat_bus.sysml --strict --format markdown
//! rsysdsl tbd --files target/oresat_bus.sysml --format markdown
//! ```
//!
//! Gaps in the source are TBDs, never invented values: `tbd_value = "reason"` (value not
//! given), `tbd_unit = "reason"` (unit not given), `#[sysml::tbd(reason = "...")]` (element
//! open), `#[sysml::connect(tbd = "reason", ...)]` (link whose protocol is open). Each is
//! emitted as `@TBD`, listed by `rsysdsl tbd`, and must be resolved by its `resolve_by` phase
//! (`rsysdsl audit --maturity <phase> --strict`).

//! Split layout: each package lives in its own file (`src/types.rs`, `src/requirements.rs`, `src/subsystems.rs`, `src/context.rs`); edit those, not this
//! file. Every attribute with a value needs a `/// Source: <doc> › <section> (line N): "quote"` line.

use sysml_dsl::prelude::*;

include!("types.rs");

include!("requirements.rs");

include!("subsystems.rs");

include!("context.rs");

/// Assemble the sysml-std library packages plus all `#[sysml::package]` modules (in layer
/// order) into one `sysml_ir::Model`. Specialize sysml-std bases (`use sysml_std::prelude::*;`
/// and `#[sysml::import("SysmlStdPower::*")]` etc.) instead of reinventing them; emit with
/// `--omit-std` to keep the library packages out of the `.sysml` file.
pub fn build_model() -> Model {
    let mut packages = sysml_std::std_packages();
    packages.extend([
        types::sysml_package(),
        requirements::sysml_package(),
        subsystems::sysml_package(),
        context::sysml_package(),
    ]);
    Model::new(packages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};
    use sysml_emit::emit_model;

    #[test]
    fn model_emits_and_audits_zero_errors_zero_warnings() {
        let model = build_model();
        let sysml = emit_model(&model);
        assert!(sysml.contains("package OresatBusContext"));

        let audit = audit_model_with_stdlib("oresat_bus", &model, None, None, true);
        assert!(audit.stdlib_loaded, "OMG sysml.library must be loaded");
        assert!(
            audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
            "oresat_bus audit failed: {audit:#?}\n--- SYSML ---\n{sysml}"
        );
    }

    #[test]
    fn model_is_lint_clean() {
        let report = lint_model("oresat_bus", &build_model());
        assert!(report.clean, "lint findings: {:#?}", report.findings);
    }

    #[test]
    fn every_tbd_has_a_reason() {
        for t in sysml_analyze::collect_tbd_ledger(&build_model()) {
            assert!(!t.reason.trim().is_empty(), "TBD without a reason: {t:#?}");
        }
    }
}
/// STEP 2 of 4 — Layer 2 (`OresatBusRequirements`): requirements with explicit document provenance.
#[sysml::package(name = "OresatBusRequirements", require_source)]
#[sysml::import("ModelingMetadata::*")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod requirements {
    use super::*;

    /// OreSat structure shall be compliant to the CubeSat Developer's Specification v13 and later.
    #[sysml::requirement(id = "OSAT-REQ-001")]
    #[sysml::rationale("Source: OreSat bus subsystems (line 67): OreSat structure is compliant to the CubeSat Developer's Specification v13 and later.")]
    #[sysml::require_constraint(actual_spec_revision >= min_spec_revision)]
    #[derive(Debug, Clone, Copy)]
    pub struct CubeSatSpecReq {
        /// Source: OreSat bus subsystems (line 67): "OreSat structure is compliant to the" CubeSat Developer's Specification "v13 and later"
        #[sysml::attr(dimensionless, default = 13.0)]
        pub min_spec_revision: Quantity<f64>,
        #[sysml::attr(dimensionless, evidence)]
        pub actual_spec_revision: Quantity<f64>,
    }
}
/// STEP 3 of 4 — Layer 3 (`OresatBusSubsystems`): reusable card, subsystem and satellite blueprints.
#[sysml::package(name = "OresatBusSubsystems", require_source)]
#[sysml::import("OresatBusTypes::*")]
#[sysml::import("SI::*")]
pub mod subsystems {
    use super::requirements::*;
    use super::types::*;
    use super::*;

    /// Common OreSat card: every card exposes a CAN bus port on the backplane.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatCard {
        #[sysml::port]
        pub can: Conjugated<CanPort>,
    }

    /// Anodized Aluminum frame of the OreSat structure.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatFrame {}

    /// C3 onboard computer card (UHF transceiver and L band receiver).
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3Card {
        #[sysml::port(redefines)]
        pub can: CanPort,
        #[sysml::port]
        pub rf: RfPort,
    }

    /// Battery card: two independent packs of 2 Li-ion 18650 cells in series each.
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        /// Source: OreSat bus subsystems (line 89): "at 5.2 Ah = 37 Wh"
        #[sysml::attr(unit = "J", default = 37.0 * WH)]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "a card gives us a capacity of 7.2 V (nominal)"
        #[sysml::attr(unit = "V", default = 7.2)]
        pub nominal_voltage: Quantity<f64>,
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// Solar module on one 1U structure face.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        /// Source: OreSat bus subsystems (line 89): "We get about 2 watts/module in full sun."
        #[sysml::attr(unit = "W", default = 2.0)]
        pub power: Quantity<f64>,
    }

    /// Star tracker card.
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTrackerCard {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// SDR GPS card.
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsCard {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// ADCS card (IMU and magnetometer readout).
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// DxWiFi experiment card.
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiCard {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
    }

    /// End card with the deployable tri-band turnstile antenna (frequencies as stated for OreSat0).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct EndCard {
        /// Source: THANK YOU (line 126): "Deployable tri-band turnstile antenna (UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz)"
        #[sysml::attr(unit = "Hz", default = 436.5 * MHZ)]
        pub uhf_frequency: Quantity<f64>,
        /// Source: THANK YOU (line 126): "Deployable tri-band turnstile antenna (UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz)"
        #[sysml::attr(unit = "Hz", default = 1.265 * GHZ)]
        pub l_band_frequency: Quantity<f64>,
        /// Source: THANK YOU (line 126): "Deployable tri-band turnstile antenna (UHF @ 436.5 MHz / L band @ 1.265 GHz / L1 band @ 1.575 GHz)"
        #[sysml::attr(unit = "Hz", default = 1.575 * GHZ)]
        pub l1_frequency: Quantity<f64>,
        #[sysml::port]
        pub rf: Conjugated<RfPort>,
    }

    /// Magnetometer end cap board (one on each of the +Z and -Z faces).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct MagnetometerEndCapBoard {}

    /// Reaction wheel with its motor control board.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheel {}

    /// CFC sensor (child of the CFC processor).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensor {}

    /// CFC processor card that controls the CFC sensor.
    #[sysml::part]
    #[sysml::specializes(OresatCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessor {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
        #[sysml::part]
        pub cfc_sensor: CfcSensor,
    }

    /// Diode test card (OreSat0.5 only).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestCard {}

    /// Communications group: C3 onboard computer, DxWiFi and the end-card antenna.
    #[sysml::part]
    #[sysml::connect(interface = CanBusLink, name = "c3ToDxWifi", from = c3.can, to = dxwifi.can)]
    #[sysml::connect(interface = RfLink, name = "c3ToEndCard", from = c3.rf, to = end_card.rf)]
    #[derive(Debug, Clone, Copy)]
    pub struct CommsSubsystem {
        #[sysml::part]
        pub c3: C3Card,
        #[sysml::part]
        pub dxwifi: DxWifiCard,
        #[sysml::part]
        pub end_card: EndCard,
    }

    /// Attitude group: ADCS, star tracker and GPS.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct AttitudeSubsystem {
        #[sysml::part]
        pub adcs: AdcsCard,
        #[sysml::part]
        pub star_tracker: StarTrackerCard,
        #[sysml::part]
        pub gps: GpsCard,
    }

    /// Structure group: 4 frames and 2 magnetometer end cap boards.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct StructureSubsystem {
        /// Source: OreSat bus subsystems (line 67): "uses 4 anodized Aluminum frames"
        #[sysml::part(mult = "4")]
        pub frame: [OresatFrame; 4],
        #[sysml::part(mult = "2")]
        pub end_cap: [MagnetometerEndCapBoard; 2],
    }

    /// Shared OreSat satellite: the cards every satellite flies, wired on the CAN bus.
    #[sysml::part(abstract)]
    #[sysml::satisfy(req = CubeSatSpecReq, id = "OSAT-REQ-001")]
    #[sysml::connect(interface = CanBusLink, name = "c3ToBattery", from = comms.c3.can, to = battery.can)]
    #[sysml::connect(interface = CanBusLink, name = "c3ToStarTracker", from = comms.c3.can, to = attitude.star_tracker.can)]
    #[sysml::connect(interface = CanBusLink, name = "c3ToGps", from = comms.c3.can, to = attitude.gps.can)]
    #[sysml::connect(interface = CanBusLink, name = "c3ToAdcs", from = comms.c3.can, to = attitude.adcs.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatSatellite {
        #[sysml::part]
        pub structure: StructureSubsystem,
        #[sysml::part]
        pub comms: CommsSubsystem,
        #[sysml::part]
        pub attitude: AttitudeSubsystem,
        #[sysml::part]
        pub battery: BatteryCard,
        /// Source: OreSat bus subsystems (line 67): "That's 4 boards for a 1U"
        #[sysml::part(mult = "4..6")]
        pub solar_module: [SolarModule; 4],
        #[sysml::attr(unit = "m", tbd_value = "orbit altitude not stated for OreSat1; OreSat0 and OreSat0.5 redefine it")]
        pub orbit_altitude: Quantity<f64>,
        #[sysml::attr(dimensionless, tbd_value = "size not stated on the shared base; each satellite redefines it")]
        pub size_u: Quantity<f64>,
    }

    /// Satellites with reaction wheels and the CFC processor (OreSat0.5 and OreSat1).
    #[sysml::part(abstract)]
    #[sysml::specializes(OresatSatellite)]
    #[derive(Debug, Clone, Copy)]
    pub struct OresatCfcSatellite {
        /// Reaction wheels 1..4 (cards.csv rw_1..rw_4).
        #[sysml::part(mult = "4")]
        pub reaction_wheel: [ReactionWheel; 4],
        #[sysml::part]
        pub cfc_processor: CfcProcessor,
        /// Source: Rows of oresat0_5/cards.csv (line 21): "solar_6"
        #[sysml::part(redefines = "solarModule", mult = "6")]
        pub solar_module: [SolarModule; 6],
        /// Source: OreSat (line 1): "OreSat is a 2U CubeSat"
        #[sysml::attr(redefines, dimensionless, default = 2.0)]
        pub size_u: Quantity<f64>,
    }

    /// OreSat0: 1U satellite with 4 solar modules, no reaction wheels, no CFC.
    #[sysml::part]
    #[sysml::specializes(OresatSatellite)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(redefines, unit = "m", default = 525.0 * KM)]
        pub orbit_altitude: Quantity<f64>,
        /// Source: OreSat0 (line 1): "a 1U CubeSat that provides"
        #[sysml::attr(redefines, dimensionless, default = 1.0)]
        pub size_u: Quantity<f64>,
    }

    /// OreSat0.5: 2U technology-demonstration satellite with reaction wheels, CFC and the diode test card.
    #[sysml::part]
    #[sysml::specializes(OresatCfcSatellite)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat05 {
        #[sysml::part]
        pub diode_test: DiodeTestCard,
        /// Source: OreSat0.5 (line 1): "deployed into a 510 km sun synchronous low earth orbit"
        #[sysml::attr(redefines, unit = "m", default = 510.0 * KM)]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1 (called OreSat on its page): 2U satellite with reaction wheels and CFC.
    #[sysml::part]
    #[sysml::specializes(OresatCfcSatellite)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {}
}
/// STEP 1 of 4 — Layer 1 (`OresatBusTypes`): payloads, ports and interfaces shared by every subsystem.
#[sysml::package(name = "OresatBusTypes", require_source)]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod types {
    use super::*;

    /// CAN frame exchanged between cards over the backplane CAN bus.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CanFrame;

    /// RF signal carried between the C3 radio and the end-card antenna.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RfSignal;

    /// CAN bus port of a card.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CanPort {
        #[sysml::out_item]
        pub frame: CanFrame,
    }

    /// RF port of a card.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct RfPort {
        #[sysml::out_item]
        pub signal: RfSignal,
    }

    /// CAN bus link between two cards.
    #[sysml::interface]
    pub struct CanBusLink {
        #[sysml::end]
        pub source: CanPort,
        #[sysml::end]
        pub sink: Conjugated<CanPort>,
    }

    /// RF link between the C3 radio and the end-card antenna.
    #[sysml::interface]
    pub struct RfLink {
        #[sysml::end]
        pub source: RfPort,
        #[sysml::end]
        pub sink: Conjugated<RfPort>,
    }
}
