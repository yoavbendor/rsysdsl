//! Resolved network description: what the simulator and `net-check` consume.
//!
//! Every field comes from a SysmlStdNet attribute (model value, or the library default). All
//! quantities are SI: seconds, bit/s for rates, bytes for sizes.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Sensor,
    Ecu,
    Actuator,
    EndStation,
    Bridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BridgeKind {
    TimeAware,
    Transparent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TxPattern {
    Paced,
    PerLineBurst,
    SingleBurst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IpVersion {
    Ipv4,
    Ipv6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimestampPoint {
    Phy,
    Mac,
    Software,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TraceLevel {
    Off,
    Summary,
    Events,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DistKind {
    Fixed,
    Uniform,
    Normal,
    Exponential,
}

/// `DurationDistribution` (seconds).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dist {
    pub kind: DistKind,
    pub mean: f64,
    pub spread: f64,
    pub bound: f64,
}

impl Default for Dist {
    fn default() -> Self {
        Self {
            kind: DistKind::Fixed,
            mean: 0.0,
            spread: 0.0,
            bound: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServoSpec {
    pub kp: f64,
    pub ki: f64,
    pub freq_clamp_ppm: f64,
    pub max_freq_step_ppm: f64,
    pub step_threshold_s: f64,
    pub lock_threshold_s: f64,
    pub lock_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockSpec {
    pub drift_bound_ppm: f64,
    /// Exact drift (ppm) when the model gives one; else drawn in +-`drift_bound_ppm`.
    #[serde(default)]
    pub drift_ppm: Option<f64>,
    /// Exact offset (s) at t = 0 when the model gives one; else drawn in +-the bound.
    #[serde(default)]
    pub initial_offset_s: Option<f64>,
    pub drift_wander_ppm_per_s: f64,
    pub initial_offset_bound_s: f64,
    pub timestamp_resolution_s: f64,
    pub timestamp_point: TimestampPoint,
    pub timestamp_jitter: Dist,
    pub servo: ServoSpec,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortSpec {
    pub name: String,
    pub link_speed_bps: f64,
    pub phy_tx_latency_s: f64,
    pub phy_rx_latency_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gptp_vlan: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_size_limits: Option<FrameSizeLimits>,
    /// PCP -> queue (identity unless the model says otherwise). Queue 7 is served first.
    pub pcp_to_queue: [u8; 8],
    /// Per-queue byte capacity; `None` = bounded only by the node's shared buffer.
    pub queue_capacity_b: [Option<f64>; 8],
    /// `macAddress`; `None`: derived from the model's structure (`wire::port_mac`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<[u8; 6]>,
    /// `ipAddress` / `prefixLength`; `None`: derived (`wire::ipv4_of` / `ipv6_of`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<std::net::IpAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_len: Option<u8>,
    /// VLANs the port carries (`vlans`, else its `nativeVlan`).
    #[serde(default = "default_vlans")]
    pub vlans: Vec<u16>,
    /// Configuration checks allowed on this port (`allow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

/// Ethernet wire lengths in bytes, including the FCS and excluding preamble and IFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameSizeLimits {
    pub rx_untagged: u32,
    pub rx_tagged: u32,
    pub tx: u32,
}

fn default_vlans() -> Vec<u16> {
    vec![1]
}

/// `allow = ("mac_clash: <reason>")`: a configuration check (`crate::check`) that may fail on
/// this element, on purpose, for the stated reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub check: String,
    pub reason: String,
}

/// A bridge's protection against layer-2 loops (`loopProtection`). The simulator does not run
/// any of these protocols; the configuration check uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoopProtection {
    #[default]
    None,
    Stp,
    Rstp,
    Mstp,
    Erps,
}

impl PortSpec {
    /// Lower a checked Rust model policy into the legacy simulator fields.
    pub fn apply_queue_policy(&mut self, policy: &crate::model::EgressQueuePolicy) {
        self.pcp_to_queue = *policy.pcp_to_queue();
        self.queue_capacity_b = policy.capacities().map(|c| c.map(|b| b.bytes() as f64));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeSpec {
    pub kind: BridgeKind,
    pub cut_through: bool,
    pub fabric_latency: Dist,
    pub shared_buffer_b: Option<f64>,
    pub shaper: String,
    pub preemption: bool,
    /// Multicast forwarding table size (entries); `None` = unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multicast_entries: Option<u32>,
    /// Flood a multicast frame with no table entry to every port but the ingress (else drop).
    #[serde(default = "default_true")]
    pub flood_unknown_multicast: bool,
    #[serde(default)]
    pub loop_protection: LoopProtection,
    /// Configuration checks allowed on this bridge (`allow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
    /// How deep the classifier looks into a frame (`parserDepth`, bytes): packets keep at
    /// least this many bytes eagerly, and a TCAM rule beyond it never matches.
    #[serde(default = "default_parser_depth")]
    pub parser_depth_b: u32,
    /// Classifier rules on the frame's bytes, checked in order at ingress; the first match acts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tcam: Vec<TcamRule>,
    /// Require a TCAM egress decision for data crossing this bridge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tcam_only: bool,
    /// When present, data forwarding is resolved from VLANs and the MAC table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l2: Option<L2Forwarding>,
}

/// VLAN-aware unicast forwarding for a bridge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct L2Forwarding {
    /// VID 0 denotes an internal untagged domain, admitted only through a PVID.
    pub vlans: std::collections::BTreeMap<u16, VlanDomain>,
    /// Per-member wire policy. Missing entries preserve the packet's tag.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub egress_tags:
        std::collections::BTreeMap<u16, std::collections::BTreeMap<String, VlanTagMode>>,
    /// Untagged and priority-tagged ingress is admitted only on ports with a PVID.
    pub pvids: std::collections::BTreeMap<String, u16>,
    pub static_entries: Vec<StaticMacEntry>,
    /// Tagged ingress PCP-to-queue overrides, evaluated before TCAM actions.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub ingress_priority: std::collections::BTreeMap<String, IngressPriority>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub ingress_meters: std::collections::BTreeMap<String, Vec<IngressMeter>>,
    /// Mirror framing per physical port. Other data uses ordinary Ethernet.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mirror_envelopes: std::collections::BTreeMap<String, MirrorEnvelope>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub static_groups: Vec<StaticGroupEntry>,
    /// Eligible egress ports for unknown unicast, still limited to VLAN members.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flood_unknown_unicast: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flood_unknown_multicast: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flood_broadcast: Vec<String>,
    pub learning: Option<MacLearning>,
}

/// An eight-byte monitor envelope that replaces a customer VLAN tag.
/// The prefix includes the outer EtherType, two marker bytes and two control
/// bytes. The last two bytes of the envelope carry the original VLAN TCI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorEnvelope {
    pub prefix: [u8; 6],
}

/// A VLAN's physical membership and shared forwarding database ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlanDomain {
    pub fid: u16,
    pub ports: Vec<String>,
}

/// An ingress token bucket with an exact rational bit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngressMeter {
    pub traffic: MeterTraffic,
    pub rate_numerator_bps: u64,
    pub rate_denominator: u32,
    pub burst_bytes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeterTraffic {
    Broadcast,
    KnownMulticast,
}

/// Optional queue override for each PCP, with an explicit DEI policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngressPriority {
    pub queues: [Option<u8>; 8],
    pub include_dei: bool,
}

/// Wire tagging for a physical member of a VLAN.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VlanTagMode {
    Tagged,
    Untagged,
}

/// A permanent unicast destination in the forwarding database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticMacEntry {
    pub fid: u16,
    pub mac: [u8; 6],
    pub port: String,
}

/// A configured multicast group within a forwarding database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticGroupEntry {
    pub fid: u16,
    pub mac: [u8; 6],
    pub ports: Vec<String>,
}

/// Bounded dynamic unicast learning. Static entries have separate storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacLearning {
    pub capacity: u32,
    pub age_ns: u64,
    pub prevent_moves: bool,
}

fn default_parser_depth() -> u32 {
    128
}

/// A ternary match on a frame's bytes: `(frame[offset + i] & mask[i]) == (value[i] & mask[i])`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TcamRule {
    pub name: String,
    /// Empty matches any ingress port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingress_ports: Vec<String>,
    /// Match the normalized control key of a framed monitor copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub match_envelope: bool,
    /// Reserve four zero bytes at the tag position of an untagged frame.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub normalize_untagged: bool,
    /// Optional switch counter shared with other rules on the same bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counter: Option<u16>,
    /// Select an internal VID and rewrite the outer tag before VLAN admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingress_vlan: Option<u16>,
    pub offset: u16,
    pub value: Vec<u8>,
    pub mask: Vec<u8>,
    pub action: TcamAction,
}

/// What a matching TCAM rule does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TcamAction {
    /// Discard the frame (an ACL deny).
    Drop,
    /// Rewrite the frame's VLAN PCP (and its egress queue) to this value.
    SetPcp(u8),
    /// Override the queue without changing the wire PCP or choosing an egress.
    SetQueue(u8),
    /// Select a single egress for a unicast frame, with optional queue override
    /// and replacement of an existing 802.1Q VID.
    Forward {
        port: String,
        queue: Option<u8>,
        vlan: Option<u16>,
    },
    /// Combine explicit output ports with the VLAN bridge's L2 decision.
    ForwardVector {
        mode: PortVectorMode,
        /// Permit a matched explicit vector to transmit through its ingress.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        allow_ingress: bool,
        outputs: Vec<TcamEgress>,
        /// Queue override for every output without a per-port override.
        queue: Option<u8>,
        /// An observational copy. It cannot satisfy a stream listener.
        mirror: Option<TcamEgress>,
    },
    /// Only count it.
    Count,
}

/// How the TCAM port vector modifies the destination set from the VLAN bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortVectorMode {
    Replace,
    Add,
    Intersect,
}

/// Wire and queue settings of one TCAM output copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TcamEgress {
    pub port: String,
    pub queue: Option<u8>,
    pub tag: VlanEdit,
}

/// Edits to a single 802.1Q header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VlanEdit {
    /// Use the port's VLAN tagging policy when one is configured.
    Preserve,
    /// Preserve the wire tag even when the port has a default policy.
    KeepWire,
    /// Suppress this egress copy.
    Drop,
    /// Wrap the original wire frame with an 802.1ad service tag.
    PushService {
        vid: Option<u16>,
    },
    /// Ensure the admitted VLAN is tagged on egress.
    Tag,
    Replace(u16),
    Insert {
        vid: u16,
        pcp: u8,
    },
    Remove,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSpec {
    pub tx_processing: Dist,
    pub rx_processing: Dist,
    pub reassembly_timeout_s: f64,
    pub reassembly_buffer_b: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeSpec {
    pub name: String,
    pub kind: NodeKind,
    pub type_name: String,
    pub clock: ClockSpec,
    pub ports: Vec<PortSpec>,
    pub bridge: Option<BridgeSpec>,
    pub host: HostSpec,
    /// Sensors: average data rate (bit/s) and frame rate (Hz).
    pub avg_data_rate_bps: Option<f64>,
    pub frame_rate_hz: Option<f64>,
    pub grandmaster_capable: bool,
    /// End stations: the NIC's egress token-bucket shaper for data frames (`nic.shapingRate`).
    /// `None`: the NIC sends at line rate, so a burst leaves back to back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_shaper: Option<ShaperSpec>,
    /// End stations: the NIC's other values (not simulated yet; see the warnings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nic: Option<NicSpec>,
    /// ECUs: processor cores (not simulated yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
}

/// A NIC's values beyond its shaper. None is simulated yet: a non-default value is reported.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NicSpec {
    pub tx_queues: u32,
    pub interrupt_coalescing_s: f64,
    pub hw_timestamping: bool,
}

/// A token bucket: data frames leave at most at `rate_bps` on average, with at most `burst_b`
/// bytes back to back. Bytes are counted on the wire (frame plus 20 B preamble and gap).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShaperSpec {
    pub rate_bps: f64,
    pub burst_b: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkSpec {
    pub name: String,
    pub a: (usize, usize),
    pub b: (usize, usize),
    pub propagation_delay_s: f64,
    pub delay_asymmetry_s: f64,
    pub bit_error_rate: f64,
    /// The slower of the two port speeds.
    pub speed_bps: f64,
    /// Configuration checks allowed on this link (`allow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficSpec {
    pub period_s: f64,
    pub phase_s: f64,
    pub active_fraction: f64,
    pub pattern: TxPattern,
    pub lines_per_frame: u32,
    pub ip_version: IpVersion,
    pub mtu_b: f64,
    pub udp_payload_b: f64,
    pub vlan_tagged: bool,
    pub pcp: u8,
    /// DSCP written into the IPv4 TOS / IPv6 traffic class byte (upper six bits).
    #[serde(default)]
    pub dscp: u8,
    pub bytes_per_frame: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamSpec {
    pub name: String,
    pub talker: usize,
    pub listener: usize,
    pub criticality: String,
    pub deadline_s: Option<f64>,
    pub traffic: TrafficSpec,
    /// Links allocated in the model (`allocate s to l;`), in model order. Empty = shortest path.
    pub allocated_links: Vec<usize>,
    /// Multicast group: the streams of one talker with the same group are sent once and
    /// replicated by the bridges' multicast forwarding tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Optional wire MAC for an explicitly configured multicast group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_mac: Option<[u8; 6]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp_multicast_v4: Option<([u8; 4], u16)>,
    /// Sent to the broadcast address and flooded by every bridge; `listener` is the end station
    /// whose delivery is tracked, every other end station receives and discards it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub broadcast: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GptpSpec {
    pub name: String,
    pub grandmaster: Option<usize>,
    /// An explicit directed synchronization tree. Empty uses topology discovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_links: Vec<GptpSyncLink>,
    pub log_sync_interval: i32,
    pub log_pdelay_req_interval: i32,
    pub sync_receipt_timeout: u32,
    pub allowed_lost_responses: u32,
    pub neighbor_prop_delay_thresh_s: f64,
    pub bmca_enabled: bool,
    pub two_step: bool,
    /// Egress priority of gPTP frames inside a node; on the wire they are untagged (802.1AS).
    pub ptp_pcp: u8,
    #[serde(default)]
    pub domain_number: u8,
    /// Ports are asCapable from start-up (automotive profile). When false, a port is asCapable
    /// only while Pdelay works: at most `allowed_lost_responses` lost in a row and a mean link
    /// delay within `neighbor_prop_delay_thresh_s` (802.1AS 11.2.13).
    #[serde(default = "default_true")]
    pub as_capable_static: bool,
    /// Pdelay exchanges the neighborRateRatio estimate spans.
    #[serde(default = "default_nrr_window")]
    pub nrr_window: u32,
    /// PTP (TAI) seconds the grandmaster's clock reads at simulation time 0; every gPTP
    /// timestamp on the wire is this plus the node's local time.
    #[serde(default = "default_ptp_epoch_s")]
    pub ptp_epoch_s: u64,
    /// TAI - UTC (s): hosts stamp application data with UTC (PTP time minus this).
    #[serde(default = "default_utc_offset_s")]
    pub utc_offset_s: i32,
}

/// Select the master end of a physical link in a static gPTP domain.
/// The opposite end is the slave. Both ends initiate Pdelay independently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GptpSyncLink {
    pub link: String,
    pub master: String,
    pub master_log_pdelay: Option<i32>,
    pub slave_log_pdelay: Option<i32>,
}

/// 2026-01-01T00:00:00 UTC on the PTP timescale (TAI = UTC + 37 s).
pub const DEFAULT_PTP_EPOCH_S: u64 = 1_767_225_637;

fn default_ptp_epoch_s() -> u64 {
    DEFAULT_PTP_EPOCH_S
}
fn default_true() -> bool {
    true
}
fn default_nrr_window() -> u32 {
    8
}
fn default_utc_offset_s() -> i32 {
    37
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimSpec {
    pub duration_s: f64,
    pub warmup_s: f64,
    pub seed: u64,
    pub trace_level: TraceLevel,
    pub trace_sample_interval_s: f64,
}

/// A requirement the run is checked against (from `satisfy R by x;` in the system part).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RequirementSpec {
    SyncAccuracy {
        id: String,
        max_offset_s: f64,
        settle_time_s: f64,
    },
    StreamDeadline {
        id: String,
        max_loss_ratio: f64,
        /// Streams the satisfying element covers (a ControlLoop's inputs and outputs).
        streams: Vec<usize>,
        /// The satisfying element's name, as written in the model (`satisfy <id> by <by>`): a
        /// control loop named in [`NetSpec::control_loops`], or a stream.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        by: String,
    },
}

/// A control loop of the model (`part x : ControlLoop`), by node name. The loop is not
/// simulated yet (PLAN P4); the spec keeps the model's loops so it can be read back into a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlLoopSpec {
    pub name: String,
    pub controller: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_period_s: Option<f64>,
    /// `eventTriggered`, `timeTriggered` or `logicalExecutionTime` (the SysML literal).
    #[serde(default = "default_execution_model")]
    pub execution_model: String,
    #[serde(default)]
    pub delay_compensation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_age_s: Option<f64>,
}

/// Warnings for NIC values off the library default (none of them is simulated yet), as both
/// the elaborator and the Rust lowering report them.
pub fn nic_warnings(n: &NicSpec, nx: &str) -> Vec<String> {
    let mut w = Vec::new();
    if n.interrupt_coalescing_s != 0.0 {
        w.push(format!(
            "{nx}.interruptCoalescing = {} s: interrupt coalescing is not simulated yet",
            n.interrupt_coalescing_s
        ));
    }
    if !n.hw_timestamping {
        w.push(format!(
            "{nx}.hwTimestamping = false: software timestamping is not simulated yet; \
             timestamps follow clock.timestampPoint"
        ));
    }
    w
}

fn default_execution_model() -> String {
    "eventTriggered".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetSpec {
    /// Qualified name of the system part (state paths start with it).
    pub system: String,
    pub nodes: Vec<NodeSpec>,
    pub links: Vec<LinkSpec>,
    pub streams: Vec<StreamSpec>,
    pub gptp: GptpSpec,
    pub sim: SimSpec,
    pub requirements: Vec<RequirementSpec>,
    /// Control loops of the model, by name (see [`ControlLoopSpec`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub control_loops: Vec<ControlLoopSpec>,
    /// Model content the simulator cannot honour yet (reported, never silently ignored).
    pub warnings: Vec<String>,
    /// Values the elaborator had to supply because neither the model nor the SysmlStdNet
    /// library gave one (`<path> = <value>`). Empty for a model on the bundled library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_defaults: Vec<String>,
    /// Configuration check results (`crate::check`), allowed ones included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::check::Finding>,
}

impl NetSpec {
    pub fn node_index(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }
}
