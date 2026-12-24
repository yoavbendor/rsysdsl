//! The network model in Rust: typed parts, links, streams and the gPTP domain.
//!
//! This is the network vocabulary of `SysmlStdNet` written as Rust types. A model is ordinary
//! Rust: it compiles, the compiler checks its types, and [`Network::to_spec`] lowers it into the
//! simulator's resolved [`crate::spec::NetSpec`] with no SysML text in between
//! (docs/plans/2026-12-18-rust-model-live-sim/DESIGN.md, step 1).
//!
//! - Every type's `Default` is the `SysmlStdNet` library default, so a value left alone is the
//!   library's visible default, never a simulator invention.
//! - Units are in the field names (`_s`, `_bps`, `_b`, `_hz`, `_ppm`), in SI base units.
//! - A model's own part definitions wrap a vocabulary type and add what they like (a price, a
//!   temperature); [`crate::net_node!`] makes them network nodes.
//!
//! ```
//! use sysml_net::net::*;
//!
//! #[derive(Debug, Clone)]
//! struct Camera { sensor: Sensor, price_usd: f64 }
//! sysml_net::net_node!(Camera, sensor: Sensor);
//!
//! let mut cam = Camera { sensor: Sensor::default(), price_usd: 120.0 };
//! cam.sensor.frame_rate_hz = Some(30.0);
//! let mut net = Network::new("lab");
//! net.add_node("cam", cam);
//! assert_eq!(net.node("cam").unwrap().type_name(), "Camera");
//! ```

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub use crate::spec::{
    Allow, BridgeKind, Dist, DistKind, FrameSizeLimits, FrameSync, GptpSyncLink, IngressMeter,
    IngressPriority, IpVersion, L2Forwarding, LoopProtection, MacLearning, MeterTraffic,
    MipiChannelSpec, MirrorEnvelope, PipelineInput, PipelineSpec, PipelineTrigger, PortVectorMode,
    StaticGroupEntry, StaticMacEntry, TcamAction, TcamEgress, TcamRule, TimestampPoint, TraceLevel,
    TxPattern, VlanDomain, VlanEdit, VlanTagMode,
};

pub mod codegen;
pub mod draft;
pub mod dynamics;
pub mod import;
pub mod lower;
pub mod management;
pub mod packet;
pub mod reference;

pub use draft::Draft;
pub use dynamics::{DynamicValue, Dynamics, Environment, LawInputs, PortLoad};
pub use management::{ManagementEvent, ManagementEventKind, ManagementLive, SwitchManagement};
pub use packet::{BufferPool, BufferPoolStats, PayloadBuf, PayloadSlice, HEADROOM};

// ---------------------------------------------------------------------------------------------
// Enumerations not already in `spec`
// ---------------------------------------------------------------------------------------------

/// Saved as "is it cut-through".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum ForwardingMode {
    #[default]
    StoreAndForward,
    CutThrough,
}

impl From<bool> for ForwardingMode {
    fn from(cut_through: bool) -> Self {
        if cut_through {
            Self::CutThrough
        } else {
            Self::StoreAndForward
        }
    }
}

impl From<ForwardingMode> for bool {
    fn from(m: ForwardingMode) -> bool {
        m == ForwardingMode::CutThrough
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShaperKind {
    #[default]
    StrictPriority,
    CreditBased,
    TimeAware,
    Asynchronous,
}

impl ShaperKind {
    /// The kind with this `SysmlStdNet` literal.
    pub fn parse(literal: &str) -> Option<Self> {
        [
            Self::StrictPriority,
            Self::CreditBased,
            Self::TimeAware,
            Self::Asynchronous,
        ]
        .into_iter()
        .find(|k| k.as_str() == literal)
    }

    /// The `SysmlStdNet` literal.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StrictPriority => "strictPriority",
            Self::CreditBased => "creditBased",
            Self::TimeAware => "timeAware",
            Self::Asynchronous => "asynchronous",
        }
    }
}

/// Saved as "is it flooded".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum UnknownMulticast {
    #[default]
    Flood,
    Drop,
}

impl From<bool> for UnknownMulticast {
    fn from(flood: bool) -> Self {
        if flood {
            Self::Flood
        } else {
            Self::Drop
        }
    }
}

impl From<UnknownMulticast> for bool {
    fn from(m: UnknownMulticast) -> bool {
        m == UnknownMulticast::Flood
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Criticality {
    Sync,
    Safety,
    Control,
    Sensing,
    Management,
    #[default]
    BestEffort,
}

impl Criticality {
    /// The `SysmlStdNet` literal (what [`crate::spec::StreamSpec::criticality`] holds).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Safety => "safety",
            Self::Control => "control",
            Self::Sensing => "sensing",
            Self::Management => "management",
            Self::BestEffort => "bestEffort",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecutionModel {
    #[default]
    EventTriggered,
    TimeTriggered,
    LogicalExecutionTime,
}

// ---------------------------------------------------------------------------------------------
// Clocks and gPTP
// ---------------------------------------------------------------------------------------------

/// `ClockServo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockServo {
    pub kp: f64,
    pub ki: f64,
    pub freq_clamp_ppm: f64,
    pub max_freq_step_ppm: f64,
    pub step_threshold_s: f64,
    pub lock_threshold_s: f64,
    pub lock_count: u32,
}

/// A further clock of an end station: a subcomponent with its own oscillator and servo, tied to
/// one of the station's Ethernet ports (a NIC's hardware clock). It timestamps that port's gPTP
/// messages and is synchronized through it. Ports without one use the station's main clock.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PortClock {
    pub name: String,
    /// The name of the port it is tied to.
    pub port: String,
    #[serde(flatten)]
    pub clock: PtpClock,
}

impl Default for ClockServo {
    fn default() -> Self {
        Self {
            kp: 0.7,
            ki: 0.4,
            freq_clamp_ppm: 500.0,
            max_freq_step_ppm: 50.0,
            step_threshold_s: 1e-3,
            lock_threshold_s: 1e-6,
            lock_count: 3,
        }
    }
}

/// `PtpClock`. A saved network keeps its older names for three of the values (`rename`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PtpClock {
    /// |drift| bound; each clock draws its drift in +-bound from (seed, path).
    #[serde(rename = "drift_bound_ppm")]
    pub nominal_drift_ppm: f64,
    pub drift_wander_ppm_per_s: f64,
    /// |offset| bound at t = 0 (`initialOffset`).
    #[serde(rename = "initial_offset_bound_s")]
    pub initial_offset_s: f64,
    /// Exact drift; replaces the draw.
    #[serde(default)]
    pub drift_ppm: Option<f64>,
    /// Exact offset at t = 0; replaces the draw.
    #[serde(rename = "initial_offset_s", default)]
    pub start_offset_s: Option<f64>,
    pub timestamp_resolution_s: f64,
    pub timestamp_point: TimestampPoint,
    pub timestamp_jitter: Dist,
    pub servo: ClockServo,
    /// The gPTP domains this clock follows, by name. Empty: every domain that reaches its port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    /// What the run has made of this clock so far (written by [`crate::sim::LiveSim`]).
    #[serde(skip)]
    pub live: Live<ClockLive>,
}

impl Default for PtpClock {
    fn default() -> Self {
        Self {
            nominal_drift_ppm: 25.0,
            drift_wander_ppm_per_s: 0.0,
            initial_offset_s: 1e-3,
            drift_ppm: None,
            start_offset_s: None,
            timestamp_resolution_s: 8e-9,
            timestamp_point: TimestampPoint::Phy,
            timestamp_jitter: Dist::default(),
            servo: ClockServo::default(),
            domains: Vec::new(),
            live: Live::default(),
        }
    }
}

/// `GptpProfile`: how one gPTP domain runs. Each domain has its own, so profiles can be mixed.
///
/// The grandmaster and the port roles are fixed: the simulator sends no Announce messages and
/// runs no best-clock selection (BMCA). That is the automotive profile, [`Self::automotive`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GptpProfile {
    /// 0 to 127, different for every domain of a network.
    #[serde(default)]
    pub domain_number: u8,
    pub log_sync_interval: i32,
    pub log_pdelay_req_interval: i32,
    /// Kept for the model; no Announce is simulated.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub log_announce_interval: i32,
    pub sync_receipt_timeout: u32,
    pub allowed_lost_responses: u32,
    pub neighbor_prop_delay_thresh_s: f64,
    /// Not simulated: a warning says so and the grandmaster stays fixed.
    pub bmca_enabled: bool,
    pub two_step: bool,
    /// Ports are asCapable from start-up (automotive profile). When false, a port is asCapable
    /// only while Pdelay works: at most `allowed_lost_responses` lost in a row and a mean link
    /// delay within `neighbor_prop_delay_thresh_s` (802.1AS 11.2.13).
    #[serde(default = "default_true")]
    pub as_capable_static: bool,
    /// Pdelay exchanges the neighborRateRatio estimate spans.
    #[serde(rename = "nrr_window", default = "default_nrr_window")]
    pub neighbor_rate_ratio_window: u32,
    /// Egress priority of gPTP frames inside a node; on the wire they are untagged (802.1AS)
    /// unless the port has a `gptp_vlan`.
    pub ptp_pcp: u8,
}

fn is_zero(v: &i32) -> bool {
    *v == 0
}
fn default_true() -> bool {
    true
}
fn default_nrr_window() -> u32 {
    8
}
fn default_ptp_epoch_s() -> u64 {
    crate::spec::DEFAULT_PTP_EPOCH_S
}
fn default_utc_offset_s() -> i32 {
    37
}

impl GptpProfile {
    /// Automotive gPTP: a fixed grandmaster and fixed port roles, no Announce, no best-clock
    /// selection, and ports that are asCapable from start-up. Also the default.
    pub fn automotive() -> Self {
        Self::default()
    }

    /// IEEE 802.1AS: ports become asCapable once Pdelay has measured their link. Its Announce
    /// messages and best-clock selection are not simulated: a warning says so, and the
    /// grandmaster is the domain's [`GptpDomain::grandmaster`].
    pub fn standard() -> Self {
        Self {
            bmca_enabled: true,
            as_capable_static: false,
            ..Self::default()
        }
    }

    /// This profile in domain `number`.
    pub fn in_domain(self, number: u8) -> Self {
        Self {
            domain_number: number,
            ..self
        }
    }
}

impl Default for GptpProfile {
    fn default() -> Self {
        Self {
            domain_number: 0,
            log_sync_interval: -3,
            log_pdelay_req_interval: 0,
            log_announce_interval: 0,
            sync_receipt_timeout: 3,
            allowed_lost_responses: 3,
            neighbor_prop_delay_thresh_s: 8e-7,
            bmca_enabled: false,
            two_step: true,
            as_capable_static: true,
            neighbor_rate_ratio_window: 8,
            ptp_pcp: 7,
        }
    }
}

/// What keeps a grandmaster's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeSource {
    /// Its own oscillator, with the clock's drift and start offset.
    #[default]
    Oscillator,
    /// An external reference such as GPS: true time.
    External,
}

impl TimeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oscillator => "oscillator",
            Self::External => "external",
        }
    }
    fn is_oscillator(&self) -> bool {
        *self == Self::Oscillator
    }
}

/// A jump of a grandmaster's time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimeStep {
    pub at_s: f64,
    /// Positive: forwards.
    pub by_s: f64,
}

/// `GptpDomain`: one time base with its grandmaster, its tree and its profile. A saved network
/// has the profile's values beside the domain's own, and the grandmaster as a node index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GptpDomain {
    pub name: String,
    #[serde(flatten)]
    pub profile: GptpProfile,
    /// The node whose clock is the grandmaster, or one of its further clocks
    /// (`ecu1.clockB`); `None`: the first grandmaster-capable node.
    #[serde(skip)]
    pub grandmaster: Option<String>,
    /// The links that carry Sync, each with its master end: the whole tree, fixed. Empty: the
    /// shortest paths from the grandmaster.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_links: Vec<GptpSyncLink>,
    /// What keeps the grandmaster's time.
    #[serde(default, skip_serializing_if = "TimeSource::is_oscillator")]
    pub time_source: TimeSource,
    /// Jumps of the grandmaster's time during the run (a GPS correction, a manual set). The
    /// domain is monotonic without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub time_steps: Vec<TimeStep>,
    /// PTP (TAI) seconds the grandmaster's clock reads at simulation time 0; every gPTP
    /// timestamp on the wire is this plus the node's local time.
    #[serde(default = "default_ptp_epoch_s")]
    pub ptp_epoch_s: u64,
    /// TAI - UTC (s): hosts stamp application data with UTC (PTP time minus this).
    #[serde(rename = "utc_offset_s", default = "default_utc_offset_s")]
    pub current_utc_offset_s: i32,
}

impl Default for GptpDomain {
    fn default() -> Self {
        Self {
            name: "gptp".into(),
            profile: GptpProfile::default(),
            grandmaster: None,
            sync_links: Vec::new(),
            time_source: TimeSource::Oscillator,
            time_steps: Vec::new(),
            ptp_epoch_s: crate::spec::DEFAULT_PTP_EPOCH_S,
            current_utc_offset_s: 37,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ports, links, egress, NICs, host stacks
// ---------------------------------------------------------------------------------------------

/// `EthPort`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EthPort {
    pub name: String,
    pub link_speed_bps: f64,
    pub phy_tx_latency_s: f64,
    pub phy_rx_latency_s: f64,
    /// Optional 802.1Q tag used by gPTP messages on this modeled port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gptp_vlan: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_size_limits: Option<FrameSizeLimits>,
    /// `None`: derived from the model's structure, unique by construction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<[u8; 6]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<IpAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_len: Option<u8>,
    /// VLANs the port carries; empty: `native_vlan` only.
    #[serde(default = "default_vlans")]
    pub vlans: Vec<u16>,
    #[serde(default = "default_vlan", skip_serializing_if = "is_default_vlan")]
    pub native_vlan: u16,
    /// The port's own PCP -> queue map, used when the node's egress gives none; `None`: identity.
    #[serde(default)]
    pub pcp_to_queue: Option<[u8; 8]>,
    /// Configuration checks this port may fail on purpose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
    /// What the run has done on this port so far (written by [`crate::sim::LiveSim`]).
    #[serde(skip)]
    pub live: Live<PortLive>,
}

/// PCP `p` -> queue `p`; queue 7 is served first.
const IDENTITY_PCP: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

fn default_vlan() -> u16 {
    1
}

fn default_vlans() -> Vec<u16> {
    vec![default_vlan()]
}

fn is_default_vlan(v: &u16) -> bool {
    *v == default_vlan()
}

impl EthPort {
    /// The PCP -> queue map in use.
    pub fn queue_map(&self) -> [u8; 8] {
        self.pcp_to_queue.unwrap_or(IDENTITY_PCP)
    }
    pub fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

impl Default for EthPort {
    fn default() -> Self {
        Self {
            name: "eth".into(),
            link_speed_bps: 1e9,
            phy_tx_latency_s: 0.0,
            phy_rx_latency_s: 0.0,
            gptp_vlan: None,
            frame_size_limits: None,
            mac: None,
            ip: None,
            prefix_len: None,
            vlans: Vec::new(),
            native_vlan: default_vlan(),
            pcp_to_queue: None,
            allow: Vec::new(),
            live: Live::default(),
        }
    }
}

// ---- live state: what a run writes into the model's instances (DESIGN §3.3) ----
//
// These fields are never lowered: the simulator writes them, the modeller and the part's laws
// read them. A fresh model (and every run's start) has them at their defaults.

/// Run state held in the model. It reads like a `T` but cannot be written outside this crate.
///
/// ```
/// use sysml_net::net::EthPort;
/// let port = EthPort::default();
/// assert_eq!(port.live.tx_frames, 0);
/// ```
///
/// ```compile_fail
/// use sysml_net::net::EthPort;
/// let mut port = EthPort::default();
/// port.live.tx_frames = 1;
/// ```
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Live<T>(T);

impl<T> Live<T> {
    pub(crate) fn set(&mut self, value: T) {
        self.0 = value;
    }
}

impl<T> std::ops::Deref for Live<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Live<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: PartialEq> PartialEq<T> for Live<T> {
    fn eq(&self, other: &T) -> bool {
        self.0 == *other
    }
}

/// A port's run state at the last time the run published it. Counts are since t = 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PortLive {
    /// Bytes waiting in each egress queue.
    pub queue_b: [u64; 8],
    pub tx_frames: u64,
    /// Frames dropped on the way out of this port (full queue, shared buffer, link errors).
    pub drops: u64,
    /// Time spent transmitting.
    pub busy_s: f64,
    /// Bits per second served over the last law step.
    pub served_bps: f64,
}

/// A clock's run state at the last time the run published it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClockLive {
    /// This clock minus the grandmaster's, now (exact, not a measurement).
    pub true_offset_s: f64,
    /// The servo's frequency correction.
    pub freq_adj_ppm: f64,
    /// `unlocked`, `locking`, `locked` or `holdover`; empty before the run starts.
    pub servo_state: &'static str,
    pub syncs: u64,
    /// The largest |true offset| seen at a Sync after the settle time.
    pub max_abs_offset_after_settle_s: f64,
}

/// A stream's run state at the last time the run published it. Counts are after warmup.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StreamLive {
    pub released: u64,
    pub delivered: u64,
    pub lost: u64,
    pub max_latency_s: Option<f64>,
}

/// A requirement's verdict from a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub pass: bool,
    pub measured: String,
    pub limit: String,
}

/// `EthLink` between `a` and `b` (node name, port name).
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub name: String,
    pub a: (String, String),
    pub b: (String, String),
    pub propagation_delay_s: f64,
    pub delay_asymmetry_s: f64,
    pub bit_error_rate: f64,
    pub allow: Vec<Allow>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            name: String::new(),
            a: Default::default(),
            b: Default::default(),
            propagation_delay_s: 2.5e-8,
            delay_asymmetry_s: 0.0,
            bit_error_rate: 0.0,
            allow: Vec::new(),
        }
    }
}

/// `EgressPort` (one setting for all of a node's ports). A saved network has the queue map and the
/// capacities at each port instead.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Egress {
    pub shaper: ShaperKind,
    /// `None`: identity (PCP p -> queue p; queue 7 served first).
    #[serde(skip)]
    pub pcp_to_queue: Option<[u8; 8]>,
    #[serde(rename = "preemption")]
    pub preemption_enabled: bool,
    /// Per-queue capacity, the same for every queue; `None`: bounded only by the shared buffer.
    #[serde(skip)]
    pub queue_capacity_b: Option<f64>,
    /// Optional buffer cell/block granularity in bytes (e.g. 256 B). `None`: byte-exact.
    #[serde(skip)]
    pub cell_size_b: Option<u32>,
    /// Optional per-queue frame/descriptor cap. `None`: unlimited descriptors.
    #[serde(skip)]
    pub max_frames: Option<u32>,
}

impl Egress {
    /// A checked [`crate::model::EgressQueuePolicy`] as this node's egress setting.
    /// Only a uniform capacity is representable here; the first queue's is used.
    pub fn from_policy(p: &crate::model::EgressQueuePolicy) -> Self {
        Self {
            pcp_to_queue: Some(*p.pcp_to_queue()),
            queue_capacity_b: p.capacities()[0].map(|c| c.bytes() as f64),
            ..Self::default()
        }
    }
}

/// `Nic`. A saved network has the shaper at the node instead.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nic {
    pub tx_queues: u32,
    pub interrupt_coalescing_s: f64,
    pub hw_timestamping: bool,
    /// Egress token-bucket rate for data; `None`: line rate.
    #[serde(skip)]
    pub shaping_rate_bps: Option<f64>,
    #[serde(skip)]
    pub shaping_burst_b: f64,
}

impl Default for Nic {
    fn default() -> Self {
        Self {
            tx_queues: 8,
            interrupt_coalescing_s: 0.0,
            hw_timestamping: true,
            shaping_rate_bps: None,
            shaping_burst_b: 1542.0,
        }
    }
}

/// `HostStack`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostStack {
    pub tx_processing: Dist,
    pub rx_processing: Dist,
    pub reassembly_timeout_s: f64,
    pub reassembly_buffer_b: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_sink_rate_bps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_sink_buffer_b: Option<f64>,
}

impl HostStack {
    /// What a node without a host stack (a bridge) has.
    pub(crate) fn none() -> Self {
        Self {
            tx_processing: Dist::default(),
            rx_processing: Dist::default(),
            reassembly_timeout_s: 0.0,
            reassembly_buffer_b: 0.0,
            rx_sink_rate_bps: None,
            rx_sink_buffer_b: None,
        }
    }
}

impl Default for HostStack {
    fn default() -> Self {
        Self {
            tx_processing: Dist::default(),
            rx_processing: Dist::default(),
            reassembly_timeout_s: 30.0,
            reassembly_buffer_b: 4_194_304.0,
            rx_sink_rate_bps: None,
            rx_sink_buffer_b: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------------------------

/// `Bridge`. A saved network has the ports, the clock and the grandmaster ability at the node
/// instead, and older names for two of the values (`rename`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bridge {
    pub kind: BridgeKind,
    #[serde(rename = "cut_through")]
    pub forwarding: ForwardingMode,
    pub fabric_latency: Dist,
    pub shared_buffer_b: Option<f64>,
    /// Multicast forwarding table size (entries); `None`: unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multicast_entries: Option<u32>,
    /// What to do with a multicast frame no table entry matches.
    #[serde(rename = "flood_unknown_multicast", default)]
    pub unknown_multicast: UnknownMulticast,
    #[serde(default)]
    pub loop_protection: LoopProtection,
    /// Configuration checks this bridge may fail on purpose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
    #[serde(skip)]
    pub clock: PtpClock,
    #[serde(skip)]
    pub grandmaster_capable: bool,
    #[serde(skip)]
    pub ports: Vec<EthPort>,
    #[serde(flatten)]
    pub egress: Egress,
    /// How deep the classifier looks into a frame (bytes): packets keep at least this many bytes
    /// eagerly, and a TCAM rule beyond it never matches.
    #[serde(default = "default_parser_depth")]
    pub parser_depth_b: u32,
    /// Classifier rules on the frame's bytes, checked in order at ingress; the first match
    /// acts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tcam: Vec<TcamRule>,
    /// Require a TCAM egress decision for data crossing this bridge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tcam_only: bool,
    /// VLAN admission and MAC forwarding on TCAM rules without an egress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l2: Option<L2Forwarding>,
    /// The controller on an internal port that runs the switch's gPTP and writes its tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management: Option<SwitchManagement>,
}

fn default_parser_depth() -> u32 {
    128
}

impl Bridge {
    /// A default bridge with ports `p1..=pN`.
    pub fn with_ports(n: usize) -> Self {
        Self {
            ports: (1..=n).map(|i| EthPort::named(&format!("p{i}"))).collect(),
            ..Self::default()
        }
    }
}

impl Default for Bridge {
    fn default() -> Self {
        Self {
            kind: BridgeKind::TimeAware,
            forwarding: ForwardingMode::StoreAndForward,
            fabric_latency: Dist {
                mean: 2e-6,
                ..Dist::default()
            },
            shared_buffer_b: None,
            multicast_entries: None,
            unknown_multicast: UnknownMulticast::Flood,
            loop_protection: LoopProtection::None,
            allow: Vec::new(),
            clock: PtpClock::default(),
            grandmaster_capable: false,
            ports: Vec::new(),
            egress: Egress::default(),
            parser_depth_b: default_parser_depth(),
            tcam: Vec::new(),
            tcam_only: false,
            l2: None,
            management: None,
        }
    }
}

/// `EndStation`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EndStation {
    pub clock: PtpClock,
    pub grandmaster_capable: bool,
    /// Relay gPTP `Sync`/`Follow_Up` as a boundary clock without L2 data switching.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gptp_relay: bool,
    /// The shaper applies to each port.
    pub nic: Nic,
    pub stack: HostStack,
    pub eth: EthPort,
    pub egress: Egress,
    /// Further Ethernet ports. The station does not forward between its ports.
    pub other_ports: Vec<EthPort>,
    /// Further clocks, each tied to a port.
    pub other_clocks: Vec<PortClock>,
    /// The gPTP domain whose time the station's applications use, by name; `None`: the first
    /// domain that reaches it.
    pub time_domain: Option<String>,
}

/// `ReleaseSpec`.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// No library default: a stream without a period is not simulated (with a warning).
    pub period_s: Option<f64>,
    pub phase_s: f64,
    pub active_fraction: f64,
    pub pattern: TxPattern,
    pub lines_per_frame: u32,
}

impl Default for Release {
    fn default() -> Self {
        Self {
            period_s: None,
            phase_s: 0.0,
            active_fraction: 0.9,
            pattern: TxPattern::PerLineBurst,
            lines_per_frame: 1,
        }
    }
}

/// `PacketizationSpec`.
#[derive(Debug, Clone, PartialEq)]
pub struct Packetization {
    pub ip_version: IpVersion,
    pub mtu_b: f64,
    pub udp_payload_b: f64,
    pub vlan_tagged: bool,
    pub vid: Option<u16>,
    pub pcp: u8,
    pub dscp: u8,
}

impl Default for Packetization {
    fn default() -> Self {
        Self {
            ip_version: IpVersion::Ipv4,
            mtu_b: 1500.0,
            udp_payload_b: 1472.0,
            vlan_tagged: true,
            vid: None,
            pcp: 0,
            dscp: 0,
        }
    }
}

/// `NetworkedSensor`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sensor {
    pub station: EndStation,
    pub frame_rate_hz: Option<f64>,
    pub avg_data_rate_bps: Option<f64>,
    pub release: Release,
    pub packetization: Packetization,
}

/// `ControlEcu`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ecu {
    pub station: EndStation,
    pub cores: Option<u32>,
}

/// `Mcu`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Mcu {
    pub station: EndStation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
}

/// `Actuator`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Actuator {
    pub station: EndStation,
    pub command_timeout_s: Option<f64>,
    pub response_time_s: Option<f64>,
}

/// A node's vocabulary part, borrowed.
#[derive(Debug, Clone, Copy)]
pub enum DeviceRef<'a> {
    Bridge(&'a Bridge),
    Sensor(&'a Sensor),
    Ecu(&'a Ecu),
    Mcu(&'a Mcu),
    Actuator(&'a Actuator),
    Station(&'a EndStation),
}

/// A node's vocabulary part, mutably borrowed.
#[derive(Debug)]
pub enum DeviceMut<'a> {
    Bridge(&'a mut Bridge),
    Sensor(&'a mut Sensor),
    Ecu(&'a mut Ecu),
    Mcu(&'a mut Mcu),
    Actuator(&'a mut Actuator),
    Station(&'a mut EndStation),
}

impl<'a> DeviceMut<'a> {
    /// The end-station part of any node but a bridge.
    pub fn station_mut(self) -> Option<&'a mut EndStation> {
        match self {
            Self::Bridge(_) => None,
            Self::Sensor(s) => Some(&mut s.station),
            Self::Ecu(e) => Some(&mut e.station),
            Self::Mcu(m) => Some(&mut m.station),
            Self::Actuator(a) => Some(&mut a.station),
            Self::Station(s) => Some(s),
        }
    }

    /// The node's ports and its main clock.
    pub fn ports_and_clock(self) -> (Vec<&'a mut EthPort>, &'a mut PtpClock) {
        let st = match self {
            DeviceMut::Bridge(b) => return (b.ports.iter_mut().collect(), &mut b.clock),
            DeviceMut::Sensor(s) => &mut s.station,
            DeviceMut::Ecu(e) => &mut e.station,
            DeviceMut::Mcu(m) => &mut m.station,
            DeviceMut::Actuator(a) => &mut a.station,
            DeviceMut::Station(s) => s,
        };
        let ports = std::iter::once(&mut st.eth).chain(&mut st.other_ports);
        (ports.collect(), &mut st.clock)
    }
}

impl<'a> DeviceRef<'a> {
    /// The node's ports and its main clock.
    pub fn ports_and_clock(self) -> (Vec<&'a EthPort>, Option<&'a PtpClock>) {
        match self {
            Self::Bridge(b) => (b.ports.iter().collect(), Some(&b.clock)),
            other => other.station().map_or((Vec::new(), None), |st| {
                let ports = std::iter::once(&st.eth).chain(&st.other_ports);
                (ports.collect(), Some(&st.clock))
            }),
        }
    }

    /// The end-station part of any node but a bridge.
    pub fn station(self) -> Option<&'a EndStation> {
        match self {
            Self::Bridge(_) => None,
            Self::Sensor(s) => Some(&s.station),
            Self::Ecu(e) => Some(&e.station),
            Self::Mcu(m) => Some(&m.station),
            Self::Actuator(a) => Some(&a.station),
            Self::Station(s) => Some(s),
        }
    }
}

/// A node's vocabulary part, owned: one variant per [`DeviceRef`] kind.
///
/// Not boxed, so that generated models read plainly; there is one per node.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum ImportedDevice {
    Bridge(Bridge),
    Sensor(Sensor),
    Ecu(Ecu),
    Mcu(Mcu),
    Actuator(Actuator),
    Station(EndStation),
}

impl ImportedDevice {
    pub fn device(&self) -> DeviceRef<'_> {
        match self {
            Self::Bridge(d) => DeviceRef::Bridge(d),
            Self::Sensor(d) => DeviceRef::Sensor(d),
            Self::Ecu(d) => DeviceRef::Ecu(d),
            Self::Mcu(d) => DeviceRef::Mcu(d),
            Self::Actuator(d) => DeviceRef::Actuator(d),
            Self::Station(d) => DeviceRef::Station(d),
        }
    }

    pub fn device_mut(&mut self) -> DeviceMut<'_> {
        match self {
            Self::Bridge(d) => DeviceMut::Bridge(d),
            Self::Sensor(d) => DeviceMut::Sensor(d),
            Self::Ecu(d) => DeviceMut::Ecu(d),
            Self::Mcu(d) => DeviceMut::Mcu(d),
            Self::Actuator(d) => DeviceMut::Actuator(d),
            Self::Station(d) => DeviceMut::Station(d),
        }
    }
}

impl From<DeviceRef<'_>> for ImportedDevice {
    fn from(d: DeviceRef<'_>) -> Self {
        match d {
            DeviceRef::Bridge(b) => Self::Bridge(b.clone()),
            DeviceRef::Sensor(s) => Self::Sensor(s.clone()),
            DeviceRef::Ecu(e) => Self::Ecu(e.clone()),
            DeviceRef::Mcu(m) => Self::Mcu(m.clone()),
            DeviceRef::Actuator(a) => Self::Actuator(a.clone()),
            DeviceRef::Station(s) => Self::Station(s.clone()),
        }
    }
}

/// A network node: a model part whose network behaviour is one vocabulary part.
///
/// Implemented for the vocabulary types themselves and, through [`crate::net_node!`], for a
/// model's own part definitions, which keep any further fields of their own.
pub trait NetNode: std::fmt::Debug + Send + 'static {
    /// The part definition's name ([`crate::spec::NodeSpec::type_name`]).
    fn type_name(&self) -> &str;
    fn device(&self) -> DeviceRef<'_>;
    fn device_mut(&mut self) -> DeviceMut<'_>;
    fn clone_node(&self) -> Box<dyn NetNode>;
    fn as_any(&self) -> &dyn std::any::Any;
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// Whether a run must step this node's laws. `false` promises that [`Self::step_laws`] does
    /// nothing and that no dynamic value depends on run state: a [`crate::sim::LiveSim`] then
    /// skips the node at law steps. The default `true` is always safe.
    fn has_laws(&self) -> bool {
        true
    }
    /// Advance the node's dynamic values over a law step (see [`Dynamics`]); none by default.
    fn step_laws(&mut self, _inputs: &LawInputs) {}
    /// The node's dynamic values (see [`Dynamics`]); none by default.
    fn dynamic_values(&self) -> Vec<DynamicValue> {
        Vec::new()
    }
}

/// `net_node!(MyType, field: Kind)`: `MyType` is a network node whose `field` is the vocabulary
/// part of kind `Kind` (`Bridge`, `Sensor`, `Ecu`, `Mcu`, `Actuator` or `Station`). Its type name
/// is `MyType`. `MyType` must be `Debug + Clone + Send + 'static`. With a trailing `, dynamics`,
/// `MyType` also implements [`Dynamics`] and its laws run in a [`crate::sim::LiveSim`].
#[macro_export]
macro_rules! net_node {
    ($ty:ident, $field:ident : $kind:ident, dynamics) => {
        $crate::net_node!(@impl $ty, $field: $kind,
            fn step_laws(&mut self, inputs: &$crate::net::LawInputs) {
                <$ty as $crate::net::Dynamics>::step(self, inputs)
            }
            fn dynamic_values(&self) -> Vec<$crate::net::DynamicValue> {
                <$ty as $crate::net::Dynamics>::dynamic_values(self)
            }
        );
    };
    ($ty:ident, $field:ident : $kind:ident) => {
        $crate::net_node!(@impl $ty, $field: $kind,
            fn has_laws(&self) -> bool {
                false
            }
        );
    };
    (@impl $ty:ident, $field:ident : $kind:ident, $($extra:item)*) => {
        impl $crate::net::NetNode for $ty {
            fn type_name(&self) -> &str {
                stringify!($ty)
            }
            fn device(&self) -> $crate::net::DeviceRef<'_> {
                $crate::net::DeviceRef::$kind(&self.$field)
            }
            fn device_mut(&mut self) -> $crate::net::DeviceMut<'_> {
                $crate::net::DeviceMut::$kind(&mut self.$field)
            }
            fn clone_node(&self) -> Box<dyn $crate::net::NetNode> {
                Box::new(self.clone())
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
            $($extra)*
        }
    };
}

macro_rules! vocabulary_node {
    ($ty:ident, $kind:ident, $def:literal) => {
        impl NetNode for $ty {
            fn type_name(&self) -> &str {
                $def
            }
            fn has_laws(&self) -> bool {
                false
            }
            fn device(&self) -> DeviceRef<'_> {
                DeviceRef::$kind(self)
            }
            fn device_mut(&mut self) -> DeviceMut<'_> {
                DeviceMut::$kind(self)
            }
            fn clone_node(&self) -> Box<dyn NetNode> {
                Box::new(self.clone())
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }
    };
}
vocabulary_node!(Bridge, Bridge, "Bridge");
vocabulary_node!(Sensor, Sensor, "NetworkedSensor");
vocabulary_node!(Ecu, Ecu, "ControlEcu");
vocabulary_node!(Mcu, Mcu, "Mcu");
vocabulary_node!(Actuator, Actuator, "Actuator");
vocabulary_node!(EndStation, Station, "EndStation");

// ---------------------------------------------------------------------------------------------
// Traffic, control loops, requirements, simulation settings
// ---------------------------------------------------------------------------------------------

/// A `#stream` flow from `talker.eth` to `listener.eth`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stream {
    pub name: String,
    /// The talker, and its port when it has several: `ecu1` or `ecu1.eth1`. The same for the
    /// listener. Without a port the shortest path decides.
    pub talker: String,
    pub listener: String,
    pub criticality: Criticality,
    pub deadline_s: Option<f64>,
    /// `None`: the talker's release (a sensor's), else the library default. A value given here
    /// replaces the talker's whole release.
    pub release: Option<Release>,
    /// `None`: the talker's packetization (a sensor's), else the library default.
    pub packetization: Option<Packetization>,
    /// `None`: the talker's `avg_data_rate_bps / frame_rate_hz / 8`.
    pub bytes_per_frame: Option<f64>,
    pub group: Option<String>,
    pub group_mac: Option<[u8; 6]>,
    /// Explicit IPv4 multicast address and UDP destination port.
    pub udp_multicast_v4: Option<([u8; 4], u16)>,
    pub broadcast: bool,
    /// Links allocated to the stream (`allocate s to l;`), in order; empty: shortest path.
    pub allocated: Vec<String>,
    /// What the run has delivered of this stream so far (written by [`crate::sim::LiveSim`]).
    pub live: Live<StreamLive>,
}

/// `ControlLoop`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ControlLoop {
    pub name: String,
    pub controller: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub sample_period_s: Option<f64>,
    pub execution_model: ExecutionModel,
    pub delay_compensation: bool,
    pub max_input_age_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RequirementKind {
    /// `SyncAccuracy`.
    SyncAccuracy {
        max_offset_s: f64,
        settle_time_s: f64,
    },
    /// `StreamDeadline`: covers the streams of the satisfying control loop, or the satisfying
    /// stream.
    StreamDeadline { max_loss_ratio: f64 },
}

/// `satisfy <id> by <by>;` with the requirement's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Requirement {
    pub id: String,
    pub by: String,
    pub kind: RequirementKind,
    /// The run's verdict, filled in when a [`crate::sim::LiveSim`] run ends.
    pub evidence: Option<Evidence>,
}

/// `SimulationConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationConfig {
    pub duration_s: f64,
    pub warmup_s: f64,
    pub seed: u64,
    pub trace_level: TraceLevel,
    pub trace_sample_interval_s: f64,
}

impl Default for SimulationConfig {
    fn default() -> Self {
        Self {
            duration_s: 1.0,
            warmup_s: 0.0,
            seed: 1,
            trace_level: TraceLevel::Events,
            trace_sample_interval_s: 1e-3,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The network
// ---------------------------------------------------------------------------------------------

/// A named node of the network.
#[derive(Debug)]
pub struct NodeEntry {
    pub name: String,
    pub part: Box<dyn NetNode>,
}

impl Clone for NodeEntry {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            part: self.part.clone_node(),
        }
    }
}

/// The system part: nodes, links, streams, the gPTP domains, control loops and requirements.
#[derive(Debug, Clone, Default)]
pub struct Network {
    pub name: String,
    pub nodes: Vec<NodeEntry>,
    pub links: Vec<Link>,
    pub streams: Vec<Stream>,
    /// The main gPTP domain: a node both reach uses this one's time, unless its `time_domain`
    /// names another.
    pub gptp: GptpDomain,
    /// Further gPTP domains, each with its own grandmaster, tree and profile. Nothing couples
    /// domains; a node may be in one, several or none.
    pub other_domains: Vec<GptpDomain>,
    pub sim: SimulationConfig,
    pub loops: Vec<ControlLoop>,
    pub requirements: Vec<Requirement>,
    pub mipi_channels: Vec<MipiChannelSpec>,
    pub pipelines: Vec<PipelineSpec>,
    pub environment: Environment,
    /// Values and parts not decided yet; reported as warnings.
    pub drafts: Vec<Draft>,
}

impl Network {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub fn add_node(&mut self, name: &str, part: impl NetNode) -> &mut Self {
        self.nodes.push(NodeEntry {
            name: name.into(),
            part: Box::new(part),
        });
        self
    }

    pub fn node(&self, name: &str) -> Option<&dyn NetNode> {
        self.nodes
            .iter()
            .find(|n| n.name == name)
            .map(|n| n.part.as_ref())
    }

    pub fn node_mut(&mut self, name: &str) -> Option<&mut (dyn NetNode + 'static)> {
        self.nodes
            .iter_mut()
            .find(|n| n.name == name)
            .map(|n| n.part.as_mut())
    }

    /// The node `name` as the model type `T`.
    pub fn part<T: 'static>(&self, name: &str) -> Option<&T> {
        self.node(name)?.as_any().downcast_ref()
    }

    pub fn part_mut<T: 'static>(&mut self, name: &str) -> Option<&mut T> {
        self.node_mut(name)?.as_any_mut().downcast_mut()
    }

    /// The link called `name`.
    pub fn link_mut(&mut self, name: &str) -> Result<&mut Link, String> {
        self.links
            .iter_mut()
            .find(|l| l.name == name)
            .ok_or_else(|| format!("no link `{name}`"))
    }

    /// The stream called `name`.
    pub fn stream_mut(&mut self, name: &str) -> Result<&mut Stream, String> {
        self.streams
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or_else(|| format!("no stream `{name}`"))
    }

    /// The port `port` of the node `node`.
    pub fn port_mut(&mut self, node: &str, port: &str) -> Result<&mut EthPort, String> {
        let part = self
            .node_mut(node)
            .ok_or_else(|| format!("no node `{node}`"))?;
        let (ports, _) = part.device_mut().ports_and_clock();
        ports
            .into_iter()
            .find(|p| p.name == port)
            .ok_or_else(|| format!("node `{node}` has no port `{port}`"))
    }

    /// Every gPTP domain, the main one first.
    pub fn domains(&self) -> impl Iterator<Item = &GptpDomain> {
        std::iter::once(&self.gptp).chain(&self.other_domains)
    }

    /// The gPTP domain called `name`.
    pub fn domain_mut(&mut self, name: &str) -> Result<&mut GptpDomain, String> {
        std::iter::once(&mut self.gptp)
            .chain(&mut self.other_domains)
            .find(|d| d.name == name)
            .ok_or_else(|| format!("no gPTP domain `{name}`"))
    }

    /// The clock of the node `node`.
    pub fn clock_mut(&mut self, node: &str) -> Result<&mut PtpClock, String> {
        let part = self
            .node_mut(node)
            .ok_or_else(|| format!("no node `{node}`"))?;
        Ok(part.device_mut().ports_and_clock().1)
    }

    /// `interface <name> : EthLink connect a.pa to b.pb` with the library's link defaults.
    pub fn connect(&mut self, name: &str, a: (&str, &str), b: (&str, &str)) -> &mut Link {
        self.links.push(Link {
            name: name.into(),
            a: (a.0.into(), a.1.into()),
            b: (b.0.into(), b.1.into()),
            ..Link::default()
        });
        self.links.last_mut().unwrap()
    }

    /// `#stream flow <name> from talker.eth to listener.eth`.
    pub fn stream(&mut self, name: &str, talker: &str, listener: &str) -> &mut Stream {
        self.streams.push(Stream {
            name: name.into(),
            talker: talker.into(),
            listener: listener.into(),
            ..Stream::default()
        });
        self.streams.last_mut().unwrap()
    }

    /// `allocate <stream> to <link>;` for each link in order.
    pub fn allocate(&mut self, stream: &str, links: &[&str]) -> &mut Self {
        if let Some(s) = self.streams.iter_mut().find(|s| s.name == stream) {
            s.allocated.extend(links.iter().map(|l| l.to_string()));
        }
        self
    }

    pub fn satisfy(&mut self, id: &str, by: &str, kind: RequirementKind) -> &mut Self {
        self.requirements.push(Requirement {
            id: id.into(),
            by: by.into(),
            kind,
            evidence: None,
        });
        self
    }

    pub fn mipi_channel(&mut self, ch: MipiChannelSpec) -> &mut Self {
        self.mipi_channels.push(ch);
        self
    }

    pub fn pipeline(&mut self, p: PipelineSpec) -> &mut Self {
        self.pipelines.push(p);
        self
    }
}
