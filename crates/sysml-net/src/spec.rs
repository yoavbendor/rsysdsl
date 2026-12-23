//! Resolved network description: what the simulator and `net-check` consume.
//!
//! Every field comes from a SysmlStdNet attribute (model value, or the library default). All
//! quantities are SI: seconds, bit/s for rates, bytes for sizes.

use crate::net::{Bridge, EthPort, GptpDomain, HostStack, Nic, PortClock, PtpClock};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Sensor,
    Ecu,
    Mcu,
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

/// A port of the network as it runs: the model's own [`EthPort`], resolved, and what the node
/// gives it. Reads and writes like the `EthPort` it holds.
///
/// Resolved means: `vlans` has at least one valid ID (so `native_vlan` is at its default),
/// `pcp_to_queue` is given, and `live` is at its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortSpec {
    #[serde(flatten)]
    pub port: EthPort,
    /// Per-queue byte capacity; `None` = bounded only by the node's shared buffer.
    pub queue_capacity_b: [Option<f64>; 8],
    /// Optional buffer cell/block granularity in bytes (e.g. 256 B). `None` = byte-exact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_size_b: Option<u32>,
    /// Optional per-queue frame/descriptor cap. `None` = unlimited descriptors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_frames: Option<u32>,
}

impl std::ops::Deref for PortSpec {
    type Target = EthPort;
    fn deref(&self) -> &EthPort {
        &self.port
    }
}

impl std::ops::DerefMut for PortSpec {
    fn deref_mut(&mut self) -> &mut EthPort {
        &mut self.port
    }
}

/// Ethernet wire lengths in bytes, including the FCS and excluding preamble and IFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameSizeLimits {
    pub rx_untagged: u32,
    pub rx_tagged: u32,
    pub tx: u32,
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
        self.port.pcp_to_queue = Some(*policy.pcp_to_queue());
        self.queue_capacity_b = policy.capacities().map(|c| c.map(|b| b.bytes() as f64));
    }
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
pub struct NodeSpec {
    pub name: String,
    pub kind: NodeKind,
    pub type_name: String,
    pub clock: PtpClock,
    /// End stations: further clocks, each tied to a port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_clocks: Vec<PortClock>,
    /// End stations: the gPTP domain whose time applications use, when the model names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_domain: Option<String>,
    pub ports: Vec<PortSpec>,
    /// Bridges: the model's own [`Bridge`], resolved. What the node holds is at its default in it:
    /// the ports and their queues, the clock and the grandmaster ability.
    pub bridge: Option<Bridge>,
    pub host: HostStack,
    /// Sensors: average data rate (bit/s) and frame rate (Hz).
    pub avg_data_rate_bps: Option<f64>,
    pub frame_rate_hz: Option<f64>,
    pub grandmaster_capable: bool,
    /// End stations: the NIC's egress token-bucket shaper for data frames (`nic.shapingRate`).
    /// `None`: the NIC sends at line rate, so a burst leaves back to back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_shaper: Option<ShaperSpec>,
    /// End stations: the NIC. Its shaper is `egress_shaper` and at its default in here; the other
    /// values are not simulated yet (see [`nic_warnings`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nic: Option<Nic>,
    /// ECUs and MCUs: processor cores (not simulated yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// End stations: relay gPTP Sync/Follow_Up as a boundary clock without L2 data switching.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gptp_relay: bool,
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
    /// Optional explicit 802.1Q VLAN ID; overrides the talker port's first VLAN when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<u16>,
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
    /// The talker's and the listener's port, when the node has several and the model names one.
    /// `None`: whichever is on the shortest path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talker_port: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listener_port: Option<usize>,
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

/// A gPTP domain as the simulator runs it: the model's own [`GptpDomain`] with its grandmaster
/// resolved to a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GptpSpec {
    /// Resolved: the grandmaster is given by index (below) and is `None` in here, the priority is
    /// at most 7 and the rate ratio window at least 2.
    #[serde(flatten)]
    pub domain: GptpDomain,
    /// The grandmaster's index in [`NetSpec::nodes`]; `None`: nothing synchronizes.
    pub grandmaster: Option<usize>,
    /// Which of its clocks: 0 is the main one, 1.. are its [`NodeSpec::other_clocks`].
    #[serde(default, skip_serializing_if = "is_first")]
    pub grandmaster_clock: usize,
}

impl GptpSpec {
    /// Resolve a domain; `path` is its model path (for the warnings).
    pub(crate) fn resolve(
        mut domain: GptpDomain,
        grandmaster: Option<(usize, usize)>,
        path: &str,
        warnings: &mut Vec<String>,
    ) -> Self {
        let p = &mut domain.profile;
        if p.bmca_enabled {
            warnings.push(format!(
                "{path}.profile.bmcaEnabled: BMCA is not simulated yet; using the static grandmaster"
            ));
        }
        if !p.two_step {
            warnings.push(format!(
                "{path}.profile.twoStep = false: simulated as two-step"
            ));
        }
        p.ptp_pcp = p.ptp_pcp.min(7);
        p.neighbor_rate_ratio_window = p.neighbor_rate_ratio_window.max(2);
        domain.grandmaster = None;
        Self {
            domain,
            grandmaster: grandmaster.map(|g| g.0),
            grandmaster_clock: grandmaster.map_or(0, |g| g.1),
        }
    }
}

impl std::ops::Deref for GptpSpec {
    type Target = GptpDomain;
    fn deref(&self) -> &GptpDomain {
        &self.domain
    }
}
impl std::ops::DerefMut for GptpSpec {
    fn deref_mut(&mut self) -> &mut GptpDomain {
        &mut self.domain
    }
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
        /// The domain it applies to (an index for [`NetSpec::domain`]).
        #[serde(default, skip_serializing_if = "is_first")]
        domain: usize,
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
pub fn nic_warnings(n: &Nic, nx: &str) -> Vec<String> {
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

fn default_active_fraction() -> f64 {
    0.8
}

fn default_decimation() -> u32 {
    1
}

/// How a camera or periodic ECU pipeline schedules its frame ticks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum FrameSync {
    #[default]
    FreeRunning,
    DomainClock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain: Option<String>,
    },
    ExternalSync {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain: Option<String>,
    },
}

impl FrameSync {
    pub fn is_free_running(&self) -> bool {
        matches!(self, Self::FreeRunning)
    }
}

/// A MIPI CSI-2 camera channel into an ECU port.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MipiChannelSpec {
    pub name: String,
    pub camera: String,
    pub ecu: String,
    pub port: String,
    #[serde(default)]
    pub virtual_channel: u8,
    pub lanes: u8,
    pub lane_rate_bps: f64,
    pub frame_rate_hz: f64,
    #[serde(default)]
    pub phase_s: f64,
    #[serde(default = "default_active_fraction")]
    pub active_fraction: f64,
    pub bytes_per_frame: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_fifo_bytes: Option<f64>,
    #[serde(default, skip_serializing_if = "FrameSync::is_free_running")]
    pub sync: FrameSync,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift_ppm: Option<f64>,
}

/// An input source sampled by a periodic ECU processing pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PipelineInput {
    MipiChannel { channel: String },
    EthStream { stream: String },
}

/// What triggers a reactive or periodic ECU processing pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PipelineTrigger {
    MipiChannel {
        channel: String,
    },
    EthStream {
        stream: String,
    },
    Periodic {
        fps: f64,
        #[serde(default)]
        phase_s: f64,
        #[serde(default, skip_serializing_if = "FrameSync::is_free_running")]
        sync: FrameSync,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        inputs: Vec<PipelineInput>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        require_fresh_input: bool,
    },
}

/// A reactive or periodic ECU processing pipeline: trigger -> processing delay -> Ethernet egress streams.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineSpec {
    pub name: String,
    pub ecu: String,
    pub trigger: PipelineTrigger,
    #[serde(default)]
    pub processing_delay: Dist,
    #[serde(default = "default_decimation")]
    pub decimation: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_in_flight: Option<u32>,
    pub emits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetSpec {
    /// Qualified name of the system part (state paths start with it).
    pub system: String,
    pub nodes: Vec<NodeSpec>,
    pub links: Vec<LinkSpec>,
    pub streams: Vec<StreamSpec>,
    /// The main gPTP domain (domain 0 of [`Self::domain`]).
    pub gptp: GptpSpec,
    /// Further gPTP domains (1, 2, ... of [`Self::domain`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_domains: Vec<GptpSpec>,
    pub sim: SimSpec,
    pub requirements: Vec<RequirementSpec>,
    /// Control loops of the model, by name (see [`ControlLoopSpec`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub control_loops: Vec<ControlLoopSpec>,
    /// MIPI CSI-2 camera channels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mipi_channels: Vec<MipiChannelSpec>,
    /// Reactive ECU processing pipelines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipelines: Vec<PipelineSpec>,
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

fn is_first(d: &usize) -> bool {
    *d == 0
}

impl NodeSpec {
    /// The main clock, then the further ones.
    pub fn clocks(&self) -> impl Iterator<Item = &PtpClock> {
        std::iter::once(&self.clock).chain(self.other_clocks.iter().map(|c| &c.clock))
    }

    /// Clock `i`'s name: `clock` for the main one.
    pub fn clock_name(&self, i: usize) -> &str {
        match i {
            0 => "clock",
            _ => &self.other_clocks[i - 1].name,
        }
    }

    /// The clock that timestamps port `port`: the one tied to it, else the main one.
    pub fn clock_of_port(&self, port: usize) -> usize {
        let name = &self.ports[port].name;
        self.other_clocks
            .iter()
            .position(|c| c.port == *name)
            .map_or(0, |i| i + 1)
    }
}

impl NetSpec {
    /// A stream end (`ecu1`, `ecu1.eth1`): the node, and the port when the node has several. An
    /// unknown port of such a node is an error; `Ok(None)`: no such node.
    pub(crate) fn find_end(
        nodes: &[NodeSpec],
        end: &str,
    ) -> Result<Option<(usize, Option<usize>)>, String> {
        let end = end.trim();
        let (node, port) = match end.split_once('.') {
            Some((n, p)) => (n, Some(p)),
            None => (end, None),
        };
        let Some(i) = nodes.iter().position(|n| n.name == node) else {
            return Ok(None);
        };
        let ports = &nodes[i].ports;
        let Some(port) = port.filter(|_| ports.len() > 1) else {
            return Ok(Some((i, None)));
        };
        match ports.iter().position(|p| p.name == port) {
            Some(k) => Ok(Some((i, Some(k)))),
            None => Err(format!("`{node}` has no port `{port}`")),
        }
    }

    /// The node, and the clock of it, that a grandmaster reference (`ecu1`, `ecu1.clock`,
    /// `ecu1.clockB`) names.
    pub(crate) fn find_clock(nodes: &[NodeSpec], name: &str) -> Option<(usize, usize)> {
        let (node, clock) = name.split_once('.').unwrap_or((name, "clock"));
        let n = nodes.iter().position(|n| n.name == node)?;
        if matches!(clock, "clock" | "localClock") {
            return Some((n, 0));
        }
        let k = nodes[n].other_clocks.iter().position(|c| c.name == clock)?;
        Some((n, k + 1))
    }

    /// Every gPTP domain, the main one first.
    pub fn domains(&self) -> impl Iterator<Item = &GptpSpec> {
        std::iter::once(&self.gptp).chain(&self.other_domains)
    }

    /// Domain `i`: 0 is the main one.
    pub fn domain(&self, i: usize) -> &GptpSpec {
        match i {
            0 => &self.gptp,
            _ => &self.other_domains[i - 1],
        }
    }

    pub fn domain_index(&self, name: &str) -> Option<usize> {
        self.domains().position(|d| d.name == name)
    }

    pub fn node_index(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }
}
