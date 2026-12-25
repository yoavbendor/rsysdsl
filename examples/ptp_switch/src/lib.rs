//! IEEE 802.1AS (gPTP) & TSN Strict-Priority Switched LAN Model (`PtpSwitchModel`).
//!
//! Declarative SysML v2 architecture specializing `SysmlStdTiming` (`PtpGrandmaster`,
//! `TimeAwareBridge`, `PtpEndStation`, `PtpSyncLink`) with:
//! - Product-line variation (`PtpQueuePolicyOption`: high-priority vs best-effort untagged
//!   class for `0x88F7` gPTP frames, mirroring `syncsim/ns3/sim/scenarios/qos-test.yaml`).
//! - Executable `PtpPortRole` BMCA / holdover state machine (`Listening`, `Slave`, `Master`,
//!   `Holdover`, `Faulty`).
//! - Quantitative timing & safety requirements (`PTP-001`..`PTP-004`) verified by
//!   `examples/ptp_switch_sim` using both `sysml-sim::bfs` and `sysml-sim::des`.

use sysml_dsl::ir::Model;
use sysml_dsl::prelude::*;

#[sysml::package(name = "PtpSwitchModel")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdComms::*")]
#[sysml::import("SysmlStdTiming::*")]
#[sysml::import("ModelingMetadata::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod ptp_switch_model {
    use super::*;
    use sysml_std::prelude::*;

    // =========================================================================
    // 1. State Machine Events & Functional Actions
    // =========================================================================

    /// BMCA announce reception event (`gm_available > 0.5` locks port to `Slave`).
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct BmcaAnnounceEvent {
        #[sysml::attr(dimensionless, default = 1.0)]
        pub gm_available: f64,
        #[sysml::attr(dimensionless, default = 0.0)]
        pub promote_master: f64,
    }

    /// Grandmaster loss or timeout event forcing transition into `Holdover`.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct GmLossEvent {
        #[sysml::attr(dimensionless, default = 1.0)]
        pub gm_lost: f64,
    }

    /// Physical link-down event forcing port into `Faulty`.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct LinkFaultEvent {
        #[sysml::attr(dimensionless, default = 1.0)]
        pub link_down: f64,
    }

    /// Source authoritative gPTP Sync and Follow_Up timestamps from the Grandmaster.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SourceGrandmasterTime;

    /// Forward Ethernet frames with strict-priority egress queuing and residence-time correction.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ForwardAndTimestampPtp;

    /// Steer local oscillator phase and frequency via PI clock servo.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SteerLocalClock;

    // =========================================================================
    // 2. Requirements & Quantitative Timing / Safety Constraints (0 Orphans)
    // =========================================================================

    /// PTP-001: Under nominal uncongested operation, steady-state final clock offset shall
    /// converge to <= 2 us (syncsim `gptp-spike.yaml` final_tol_us = 2.0).
    #[sysml::requirement(id = "PTP-001")]
    #[sysml::rationale(
        "Source: syncsim/ns3/sim/scenarios/gptp-spike.yaml (report.final_tol_us = 2.0)"
    )]
    #[sysml::require_constraint(actual_final_offset_s <= max_final_offset_s)]
    #[derive(Debug, Clone, Copy)]
    pub struct SteadyStateSyncRequirement {
        #[sysml::attr(budget = "none", default = 0.000002, unit = "s")]
        pub max_final_offset_s: Quantity<f64>,
        #[sysml::attr(budget = "none", unit = "s", evidence)]
        pub actual_final_offset_s: Quantity<f64>,
    }

    /// PTP-002: Under oversubscribed egress contention (~142 Mbps into 100 Mbps), peak gPTP
    /// offset at the congested sink shall stay <= 150 us when gPTP is in priority class 0.
    #[sysml::requirement(id = "PTP-002")]
    #[sysml::rationale("Source: syncsim/baselines/qos-test.json (sink peak_offset_us = 108.6 us with untagged_class = 0)")]
    #[sysml::require_constraint(actual_peak_offset_s <= max_peak_offset_s)]
    #[derive(Debug, Clone, Copy)]
    pub struct CongestedPeakOffsetRequirement {
        #[sysml::attr(budget = "none", default = 0.000150, unit = "s")]
        pub max_peak_offset_s: Quantity<f64>,
        #[sysml::attr(budget = "none", unit = "s", evidence)]
        pub actual_peak_offset_s: Quantity<f64>,
    }

    /// PTP-003: Strict-priority egress protection shall incur zero gPTP frame drops on the
    /// congested switch egress port.
    #[sysml::requirement(id = "PTP-003")]
    #[sysml::rationale("Source: syncsim/ns3/sim/scenarios/qos-test.yaml (0 gPTP drops when untagged_class = 0 vs 670 drops when untagged_class = 1)")]
    #[sysml::require_constraint(actual_ptp_drops <= max_ptp_drops)]
    #[derive(Debug, Clone, Copy)]
    pub struct ZeroPtpFrameDropsRequirement {
        #[sysml::attr(dimensionless, default = 0.0)]
        pub max_ptp_drops: f64,
        #[sysml::attr(dimensionless, evidence)]
        pub actual_ptp_drops: f64,
    }

    /// PTP-004: BMCA failover shall never allow more than one active Grandmaster simultaneously
    /// and shall transition slaves to `holdover` when all GMs are lost.
    #[sysml::requirement(id = "PTP-004")]
    #[sysml::rationale("Source: IEEE 802.1AS BMCA single-master invariant; ASIL B is an engineering placeholder for timing-critical control LANs.")]
    #[sysml::safety_goal(asil = AsilB, safe_state = "holdover", ftti_ms = 50)]
    #[sysml::require_constraint(actual_active_masters <= max_active_masters)]
    #[derive(Debug, Clone, Copy)]
    pub struct BmcaFailoverSafetyRequirement {
        #[sysml::attr(dimensionless, default = 1.0)]
        pub max_active_masters: f64,
        #[sysml::attr(dimensionless, evidence)]
        pub actual_active_masters: f64,
    }

    // =========================================================================
    // 3. Concrete Timing Link Interface
    // =========================================================================

    /// 100 Mbps full-duplex Ethernet link with 1 us propagation delay (matches syncsim scenarios).
    #[sysml::interface]
    #[sysml::specializes(PtpSyncLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct FastEthernetPtpLink {
        #[sysml::attr(redefines = "symbolRate", default = 100000000.0, unit = "Hz")]
        pub symbol_rate: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "maxLatency",
            default = 0.0005,
            unit = "s"
        )]
        pub max_latency: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "propagationDelay",
            default = 0.000001,
            unit = "s"
        )]
        pub propagation_delay: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "delayAsymmetry",
            default = 0.0,
            unit = "s"
        )]
        pub delay_asymmetry: Quantity<f64>,
        #[sysml::end]
        pub master: PtpMasterPort,
        #[sysml::end]
        pub slave: Conjugated<PtpMasterPort>,
    }

    // =========================================================================
    // 4. Clock Nodes, Switch Variants & End Stations
    // =========================================================================

    /// Authoritative drift-free IEEE 802.1AS Grandmaster (`0 ppm`, 125 ms Sync, 50 ms Pdelay).
    #[sysml::part]
    #[sysml::specializes(PtpGrandmaster)]
    #[sysml::perform(source_time: SourceGrandmasterTime)]
    #[sysml::fmea(
        failure_mode = "GmSignalLoss",
        effect = "Loss of authoritative Sync messages; downstream bridges must enter holdover or fail over to backup GM",
        severity = 8,
        occurrence = 2,
        detection = 2
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct GrandmasterClock {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = 0.0)]
        pub oscillator_drift_ppm: f64,
        #[sysml::attr(
            budget = "none",
            redefines = "syncInterval",
            default = 0.125,
            unit = "s"
        )]
        pub sync_interval: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "pdelayInterval",
            default = 0.050,
            unit = "s"
        )]
        pub pdelay_interval: Quantity<f64>,
        #[sysml::port(redefines)]
        pub ptp_out: PtpMasterPort,
    }

    /// Abstract core Time-Aware Bridge sharing oscillator drift, intervals, and queue depth.
    #[sysml::part(abstract)]
    #[sysml::specializes(TimeAwareBridge)]
    #[sysml::perform(forward_ptp: ForwardAndTimestampPtp)]
    #[derive(Debug, Clone, Copy)]
    pub struct CoreTimeAwareSwitch {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = 50.0)]
        pub oscillator_drift_ppm: f64,
        #[sysml::attr(
            budget = "none",
            redefines = "syncInterval",
            default = 0.125,
            unit = "s"
        )]
        pub sync_interval: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "pdelayInterval",
            default = 0.050,
            unit = "s"
        )]
        pub pdelay_interval: Quantity<f64>,
        #[sysml::attr(dimensionless, redefines = "queueCapacity", default = 10.0)]
        pub queue_capacity: f64,
        #[sysml::attr(
            budget = "none",
            redefines = "residenceTimeBudget",
            default = 0.000150,
            unit = "s"
        )]
        pub residence_time_budget: Quantity<f64>,
        #[sysml::attr(dimensionless, default = 0.5)]
        pub role_trip_threshold: f64,
        /// The clock servo follows the grandmaster; otherwise the oscillator runs free.
        #[sysml::attr(default = false)]
        pub servo_tracking: bool,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
        #[sysml::port(redefines)]
        pub ptp_out: PtpMasterPort,
    }

    /// Protected switch variant: untagged `0x88F7` gPTP frames map to strict-priority class 0.
    #[sysml::part]
    #[sysml::specializes(CoreTimeAwareSwitch)]
    #[sysml::satisfy(req = CongestedPeakOffsetRequirement, id = "PTP-002")]
    #[sysml::satisfy(req = ZeroPtpFrameDropsRequirement, id = "PTP-003")]
    #[sysml::satisfy(req = BmcaFailoverSafetyRequirement, id = "PTP-004")]
    #[sysml::fmea(
        failure_mode = "EgressQueueOverflow",
        effect = "Best-effort queue drops frames under oversubscription; class 0 gPTP remains isolated",
        severity = 6,
        occurrence = 4,
        detection = 2
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpHighPrioritySwitch {
        #[sysml::attr(dimensionless, redefines = "untaggedPriorityClass", default = 0.0)]
        pub untagged_priority_class: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
        #[sysml::port(redefines)]
        pub ptp_out: PtpMasterPort,
    }

    /// Unprotected switch variant: untagged `0x88F7` gPTP frames share best-effort class 1.
    #[sysml::part]
    #[sysml::specializes(CoreTimeAwareSwitch)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpBestEffortSwitch {
        #[sysml::attr(dimensionless, redefines = "untaggedPriorityClass", default = 1.0)]
        pub untagged_priority_class: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
        #[sysml::port(redefines)]
        pub ptp_out: PtpMasterPort,
    }

    /// Product-line variation choosing how untagged gPTP frames are queued on congested egress.
    #[sysml::variation(of = CoreTimeAwareSwitch)]
    #[derive(Debug, Clone, Copy)]
    pub enum PtpQueuePolicyOption {
        HighPriority(PtpHighPrioritySwitch),
        BestEffort(PtpBestEffortSwitch),
    }

    /// Abstract gPTP end station sharing sync/pdelay intervals and slave clock port.
    #[sysml::part(abstract)]
    #[sysml::specializes(PtpEndStation)]
    #[sysml::perform(steer_clock: SteerLocalClock)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpClientStation {
        #[sysml::attr(
            budget = "none",
            redefines = "syncInterval",
            default = 0.125,
            unit = "s"
        )]
        pub sync_interval: Quantity<f64>,
        #[sysml::attr(
            budget = "none",
            redefines = "pdelayInterval",
            default = 0.050,
            unit = "s"
        )]
        pub pdelay_interval: Quantity<f64>,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    /// Congested sink station (`+150 ppm` oscillator drift, matches `qos-test.yaml` `sink`).
    #[sysml::part]
    #[sysml::specializes(PtpClientStation)]
    #[sysml::satisfy(req = SteadyStateSyncRequirement, id = "PTP-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct SinkStation {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = 150.0)]
        pub oscillator_drift_ppm: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    /// High-priority sensor source (`+126.61 ppm` drift, matches `qos-test.yaml` `cHi`).
    #[sysml::part]
    #[sysml::specializes(PtpClientStation)]
    #[derive(Debug, Clone, Copy)]
    pub struct HighPrioSensor {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = 126.61)]
        pub oscillator_drift_ppm: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    /// Best-effort traffic generator A (`-52.37 ppm` drift, matches `qos-test.yaml` `cBe1`).
    #[sysml::part]
    #[sysml::specializes(PtpClientStation)]
    #[derive(Debug, Clone, Copy)]
    pub struct BestEffortNodeA {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = -52.37)]
        pub oscillator_drift_ppm: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    /// Best-effort traffic generator B (`+175.62 ppm` drift, matches `qos-test.yaml` `cBe2`).
    #[sysml::part]
    #[sysml::specializes(PtpClientStation)]
    #[derive(Debug, Clone, Copy)]
    pub struct BestEffortNodeB {
        #[sysml::attr(dimensionless, redefines = "oscillatorDriftPpm", default = 175.62)]
        pub oscillator_drift_ppm: f64,
        #[sysml::port(redefines)]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    // =========================================================================
    // 5. Executable BMCA / Holdover Port State Machine
    // =========================================================================

    /// Follow the grandmaster's Sync messages.
    #[sysml::action]
    pub fn track_grandmaster(switch: &mut CoreTimeAwareSwitch) {
        switch.servo_tracking = true;
    }

    /// Keep the last frequency: nothing to follow.
    #[sysml::action]
    pub fn hold_frequency(switch: &mut CoreTimeAwareSwitch) {
        switch.servo_tracking = false;
    }

    /// IEEE 802.1AS bridge port role & holdover safety state machine.
    #[sysml::state(subject = CoreTimeAwareSwitch)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PtpPortRole {
        #[sysml::initial]
        #[sysml::transition(
            on = BmcaAnnounceEvent,
            guard = event.gm_available > subject.role_trip_threshold,
            to = Slave
        )]
        #[sysml::transition(
            on = BmcaAnnounceEvent,
            guard = event.promote_master > subject.role_trip_threshold,
            to = Master
        )]
        #[sysml::transition(
            on = LinkFaultEvent,
            guard = event.link_down > subject.role_trip_threshold,
            to = Faulty
        )]
        Listening,

        #[sysml::transition(
            on = GmLossEvent,
            guard = event.gm_lost > subject.role_trip_threshold,
            to = Holdover
        )]
        #[sysml::transition(
            on = LinkFaultEvent,
            guard = event.link_down > subject.role_trip_threshold,
            to = Faulty
        )]
        #[sysml::entry(track_grandmaster(subject))]
        #[sysml::exit(hold_frequency(subject))]
        Slave,

        #[sysml::transition(
            on = BmcaAnnounceEvent,
            guard = event.gm_available > subject.role_trip_threshold,
            to = Slave
        )]
        #[sysml::transition(
            on = LinkFaultEvent,
            guard = event.link_down > subject.role_trip_threshold,
            to = Faulty
        )]
        Master,

        #[sysml::transition(
            on = BmcaAnnounceEvent,
            guard = event.gm_available > subject.role_trip_threshold,
            to = Slave
        )]
        #[sysml::transition(
            on = LinkFaultEvent,
            guard = event.link_down > subject.role_trip_threshold,
            to = Faulty
        )]
        Holdover,

        #[sysml::transition(
            on = BmcaAnnounceEvent,
            guard = event.gm_available > subject.role_trip_threshold,
            to = Listening
        )]
        Faulty,
    }

    // =========================================================================
    // 6. Top-Level System Context (6-Node Switched TSN LAN)
    // =========================================================================

    /// Top-level switched TSN LAN context mirroring `syncsim`'s `qos-test` topology.
    #[sysml::part]
    #[sysml::connect(interface = FastEthernetPtpLink, name = "gmToCore", from = gm.ptp_out, to = sw_core.ptp_in)]
    #[sysml::connect(interface = FastEthernetPtpLink, name = "coreToSink", from = sw_core.ptp_out, to = sink.ptp_in)]
    #[sysml::connect(interface = FastEthernetPtpLink, name = "coreToHiSensor", from = sw_core.ptp_out, to = hi_sensor.ptp_in)]
    #[sysml::connect(interface = FastEthernetPtpLink, name = "coreToBeA", from = sw_core.ptp_out, to = be_a.ptp_in)]
    #[sysml::connect(interface = FastEthernetPtpLink, name = "coreToBeB", from = sw_core.ptp_out, to = be_b.ptp_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpSwitchLan {
        #[sysml::part]
        pub gm: GrandmasterClock,
        #[sysml::part(variation = PtpQueuePolicyOption)]
        pub sw_core: CoreTimeAwareSwitch,
        #[sysml::part]
        pub sink: SinkStation,
        #[sysml::part]
        pub hi_sensor: HighPrioSensor,
        #[sysml::part]
        pub be_a: BestEffortNodeA,
        #[sysml::part]
        pub be_b: BestEffortNodeB,
    }
}

/// Build the full `sysml-ir` Model including `sysml-std` and ISO 26262 metadata packages.
pub fn build_model() -> Model {
    let mut packages = sysml_std::std_packages();
    packages.push(sysml_emit::iso26262_metadata_package());
    packages.push(ptp_switch_model::sysml_package());
    Model::new(packages)
}

#[cfg(test)]
mod tests {
    use super::ptp_switch_model::*;
    use super::*;
    use sysml_analyze::validate_sysml_source_with_stdlib;
    use sysml_emit::emit_model;

    #[test]
    fn ptp_switch_validates_zero_errors_zero_warnings_against_omg_stdlib() {
        let model = build_model();
        let text = emit_model(&model);
        let report = validate_sysml_source_with_stdlib("ptp_switch.sysml", &text, None);
        assert!(
            report.valid,
            "OMG stdlib validation errors:\n{:#?}\n\nEmitted SysML:\n{}",
            report, text
        );
        assert_eq!(
            report.warning_count, 0,
            "OMG stdlib warnings:\n{:#?}\n\nEmitted SysML:\n{}",
            report.warnings, text
        );
    }

    #[test]
    fn the_servo_follows_the_grandmaster_only_as_slave() {
        let mut sw = CoreTimeAwareSwitch::default();
        let mut role: Machine<PtpPortRole> = Machine::start(0.0, &mut sw);
        assert!(!sw.servo_tracking);
        let found = BmcaAnnounceEvent {
            gm_available: 1.0,
            promote_master: 0.0,
        };
        assert!(role.dispatch(1.0, &found, &mut sw).moved());
        assert!(sw.servo_tracking);
        let lost = GmLossEvent { gm_lost: 1.0 };
        assert!(role.dispatch(2.0, &lost, &mut sw).moved());
        assert_eq!(role.state(), PtpPortRole::Holdover);
        assert!(!sw.servo_tracking);
    }

    #[test]
    fn ptp_port_role_state_machine_transitions_cleanly() {
        let sw = CoreTimeAwareSwitch::default();
        let mut role = PtpPortRole::initial_state();
        assert_eq!(role, PtpPortRole::Listening);

        role.step_with(
            &BmcaAnnounceEvent {
                gm_available: 1.0,
                promote_master: 0.0,
            },
            &sw,
        )
        .unwrap();
        assert_eq!(role, PtpPortRole::Slave);

        role.step_with(&GmLossEvent { gm_lost: 1.0 }, &sw).unwrap();
        assert_eq!(role, PtpPortRole::Holdover);
        assert_eq!(
            role.sysml_state_name(),
            <BmcaFailoverSafetyRequirement as SafetyGoal>::SAFE_STATE
        );

        role.step_with(&LinkFaultEvent { link_down: 1.0 }, &sw)
            .unwrap();
        assert_eq!(role, PtpPortRole::Faulty);
    }
}
