//! Time-sensitive networking (TSN) & IEEE 802.1AS (gPTP) timing primitives.
//!
//! Abstract bases declare SI units with **no placeholder defaults** (Golden Rule 3):
//! specializing models provide explicit parameters from their specification or mark open
//! ones with `tbd_value = "..."`.

use sysml_dsl::prelude::*;

/// sysml-std library package for IEEE 802.1AS (gPTP) & switched Ethernet timing architectures.
#[sysml::package(library, name = "SysmlStdTiming")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdComms::*")]
pub mod sysml_std_timing {
    use super::*;
    use crate::comms::sysml_std_comms::{DigitalBusChannel, InfoChannel};
    use crate::flows::sysml_std_flows::{DataBusPort, InfoPort, InformationFlow};

    /// IEEE 802.1AS / 1588 timing frame carrying origin timestamp and accumulated residence correction.
    #[sysml::item]
    #[sysml::specializes(InformationFlow)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PtpSyncFrame {
        #[sysml::attr(budget = "none", unit = "s")]
        pub origin_timestamp: Quantity<f64>,
        #[sysml::attr(budget = "none", unit = "s")]
        pub correction_field: Quantity<f64>,
    }

    /// Switched Ethernet data-plane frame carrying length and QoS priority class.
    #[sysml::item]
    #[sysml::specializes(InformationFlow)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SwitchedFrame {
        #[sysml::attr(dimensionless)]
        pub frame_bytes: f64,
        #[sysml::attr(dimensionless)]
        pub priority_class: f64,
    }

    /// Directed gPTP timing output port (master side). Connects to `Conjugated<PtpMasterPort>`
    /// on the slave side so clock-tree direction is enforced at `rustc` compile time.
    #[sysml::port]
    #[sysml::specializes(InfoPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PtpMasterPort {
        #[sysml::out_item]
        pub sync_frame: PtpSyncFrame,
    }

    /// Symmetric switched Ethernet port carrying bidirectional L2 frames.
    #[sysml::port(symmetric)]
    #[sysml::specializes(DataBusPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SwitchedEthernetPort {
        #[sysml::inout_item]
        pub frame: SwitchedFrame,
    }

    /// Abstract directed gPTP timing channel from a master port to a slave port.
    #[sysml::interface(abstract)]
    #[sysml::specializes(InfoChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpSyncLink {
        #[sysml::attr(budget = "none", unit = "s")]
        pub propagation_delay: Quantity<f64>,
        #[sysml::attr(budget = "none", unit = "s")]
        pub delay_asymmetry: Quantity<f64>,
        #[sysml::end]
        pub master: PtpMasterPort,
        #[sysml::end]
        pub slave: Conjugated<PtpMasterPort>,
    }

    /// Abstract switched Ethernet link carrying propagation delay and egress queue capacity.
    #[sysml::interface(abstract)]
    #[sysml::specializes(DigitalBusChannel)]
    #[derive(Debug, Clone, Copy)]
    pub struct SwitchedEthernetLink {
        #[sysml::attr(budget = "none", unit = "s")]
        pub propagation_delay: Quantity<f64>,
        #[sysml::attr(dimensionless)]
        pub queue_capacity: f64,
        #[sysml::end]
        pub port_a: SwitchedEthernetPort,
        #[sysml::end]
        pub port_b: SwitchedEthernetPort,
    }

    /// Abstract node with a local oscillator participating in gPTP synchronization.
    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpClockNode {
        /// Natural free-running oscillator frequency offset in parts per million (`ppm`).
        #[sysml::attr(dimensionless)]
        pub oscillator_drift_ppm: f64,
        /// gPTP Sync message transmission interval.
        #[sysml::attr(budget = "none", unit = "s")]
        pub sync_interval: Quantity<f64>,
        /// Peer-delay (Pdelay_Req) measurement interval.
        #[sysml::attr(budget = "none", unit = "s")]
        pub pdelay_interval: Quantity<f64>,
    }

    /// Abstract IEEE 802.1AS Grandmaster clock sourcing authoritative time.
    #[sysml::part(abstract)]
    #[sysml::specializes(PtpClockNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpGrandmaster {
        #[sysml::port]
        pub ptp_out: PtpMasterPort,
    }

    /// Abstract IEEE 802.1AS Time-Aware Bridge (switch) with egress QoS priority queues.
    #[sysml::part(abstract)]
    #[sysml::specializes(PtpClockNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct TimeAwareBridge {
        /// Per-queue packet capacity on congested egress ports.
        #[sysml::attr(dimensionless)]
        pub queue_capacity: f64,
        /// Egress priority bucket assigned to untagged frames (including `0x88F7` gPTP):
        /// `0` = high priority, `1` = best effort.
        #[sysml::attr(dimensionless)]
        pub untagged_priority_class: f64,
        /// Target upper bound on bridge residence time.
        #[sysml::attr(budget = "none", unit = "s")]
        pub residence_time_budget: Quantity<f64>,
        #[sysml::port]
        pub ptp_in: Conjugated<PtpMasterPort>,
        #[sysml::port]
        pub ptp_out: PtpMasterPort,
    }

    /// Abstract IEEE 802.1AS End Station (ordinary clock / slave client).
    #[sysml::part(abstract)]
    #[sysml::specializes(PtpClockNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct PtpEndStation {
        #[sysml::port]
        pub ptp_in: Conjugated<PtpMasterPort>,
    }

    /// Wire serialization delay [s] for a frame of `frame_bytes` at `bit_rate_hz` [bit/s].
    #[sysml::calc]
    pub fn serialization_delay_s(frame_bytes: f64, bit_rate_hz: f64) -> f64 {
        (frame_bytes * 8.0) / bit_rate_hz
    }

    /// Uncorrected clock drift [s] over interval `dt_s` [s] for an oscillator offset of `drift_ppm`.
    #[sysml::calc]
    pub fn drift_offset_s(dt_s: f64, drift_ppm: f64) -> f64 {
        dt_s * drift_ppm * 1e-6
    }
}
