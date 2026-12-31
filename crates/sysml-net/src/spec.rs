//! Resolved network description: what the simulator and `net-check` consume.
//!
//! Every field comes from a SysmlStdNet attribute (model value, or the library default). All
//! quantities are SI: seconds, bit/s for rates, bytes for sizes.

pub use crate::net::vocabulary::net_vocabulary::{
    BridgeKind, Dist, DistKind, FrameSizeLimits, FrameSync, GptpSyncLink, IpVersion,
    LoopProtection, MacLearning, MeterTraffic, MipiChannelSpec, PacketEdit, PipelineInput,
    PipelineSpec, PipelineTrigger, PortVectorMode, PowerSupply, Processor, SomeIpService,
    StaticGroupEntry, StaticMacEntry, TcamAction, TcamEgress, TcamRule, TcamStage, TimestampPoint,
    TraceLevel, TxPattern, VlanEdit, VlanTagMode,
};
use crate::net::{Bridge, EthPort, GptpDomain, HostStack, Nic, PortClock, PtpClock};
use sysml_dsl::measures::*;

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
    pub queue_capacity_b: [Option<Bytes>; 8],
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

/// `allow = ("mac_clash: <reason>")`: a configuration check (`crate::check`) that may fail on
/// this element, on purpose, for the stated reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub check: String,
    pub reason: String,
}

/// `check: reason`, how SysML writes it. A check needs a reason to be allowed to fail.
impl std::str::FromStr for Allow {
    type Err = String;
    fn from_str(item: &str) -> Result<Self, String> {
        let (check, reason) = item.split_once(':').unwrap_or((item, ""));
        let (check, reason) = (check.trim(), reason.trim());
        if !crate::check::CHECKS.contains(&check) {
            return Err(format!(
                "`{check}` is not a configuration check ({}); ignored",
                crate::check::CHECKS.join(", ")
            ));
        }
        if reason.is_empty() {
            return Err(format!(
                "`{check}` is allowed without a reason (`{check}: <why>`); ignored"
            ));
        }
        Ok(Self {
            check: check.into(),
            reason: reason.into(),
        })
    }
}

/// VLAN-aware unicast forwarding for a bridge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct MirrorEnvelope {
    pub prefix: [u8; 6],
}

/// A VLAN's physical membership and shared forwarding database ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VlanDomain {
    pub fid: u16,
    pub ports: Vec<String>,
}

/// An ingress token bucket with an exact rational bit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngressMeter {
    pub traffic: MeterTraffic,
    pub rate_numerator_bps: u64,
    pub rate_denominator: u32,
    pub burst_bytes: u32,
}

/// Optional queue override for each PCP, with an explicit DEI policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngressPriority {
    pub queues: [Option<u8>; 8],
    pub include_dei: bool,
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
    pub avg_data_rate_bps: Option<BitsPerSecond>,
    pub frame_rate_hz: Option<Hertz>,
    pub grandmaster_capable: bool,
    /// End stations: the NIC's egress token-bucket shaper for data frames (`nic.shapingRate`).
    /// `None`: the NIC sends at line rate, so a burst leaves back to back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_shaper: Option<ShaperSpec>,
    /// End stations: the NIC. Its shaper is `egress_shaper` and at its default in here; the other
    /// values are not simulated yet (see [`nic_warnings`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nic: Option<Nic>,
    /// ECUs and MCUs: the cores of `processor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// End stations: the CPU and RAM that receiving, processing and sending share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processor: Option<Processor>,
    /// End stations: relay gPTP Sync/Follow_Up as a boundary clock without L2 data switching.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gptp_relay: bool,
    /// When the node has power, and how long it takes to start.
    #[serde(default, skip_serializing_if = "PowerSupply::is_always_on")]
    pub power: PowerSupply,
}

/// A token bucket: data frames leave at most at `rate_bps` on average, with at most `burst_b`
/// bytes back to back. Bytes are counted on the wire (frame plus 20 B preamble and gap).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShaperSpec {
    pub rate_bps: BitsPerSecond,
    pub burst_b: Bytes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkSpec {
    pub name: String,
    pub a: (usize, usize),
    pub b: (usize, usize),
    pub propagation_delay_s: Seconds,
    pub delay_asymmetry_s: Seconds,
    pub bit_error_rate: f64,
    /// When the cable is in, and how long the link then takes to come up.
    #[serde(default, skip_serializing_if = "CableSpec::is_always_up")]
    pub cable: CableSpec,
    /// The slower of the two port speeds.
    pub speed_bps: BitsPerSecond,
    /// Configuration checks allowed on this link (`allow`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Allow>,
}

/// The start-up of a link, as its [`crate::net::Link`] says it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CableSpec {
    pub connected_at_s: Seconds,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disconnected_at_s: Option<Seconds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconnected_at_s: Option<Seconds>,
    pub link_up_time_s: Seconds,
}

impl CableSpec {
    /// The cable is in from the start and stays in, and the link is up at once.
    pub fn is_always_up(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficSpec {
    pub period_s: Seconds,
    pub phase_s: Seconds,
    pub active_fraction: f64,
    pub pattern: TxPattern,
    pub lines_per_frame: u32,
    pub ip_version: IpVersion,
    pub mtu_b: Bytes,
    pub udp_payload_b: Bytes,
    pub vlan_tagged: bool,
    /// Optional explicit 802.1Q VLAN ID; overrides the talker port's first VLAN when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<u16>,
    pub pcp: u8,
    /// DSCP written into the IPv4 TOS / IPv6 traffic class byte (upper six bits).
    #[serde(default)]
    pub dscp: u8,
    /// The size of a frame; with `min_bytes_per_frame` the largest.
    pub bytes_per_frame: Bytes,
    /// Every frame's size is drawn anew, from this to `bytes_per_frame`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_bytes_per_frame: Option<Bytes>,
}

impl TrafficSpec {
    pub fn mean_bytes_per_frame(&self) -> Bytes {
        let min = self.min_bytes_per_frame.unwrap_or(self.bytes_per_frame);
        (min + self.bytes_per_frame) / 2.0
    }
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
    pub deadline_s: Option<Seconds>,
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
    /// When the listener joins and leaves the group; `None`: at the start, and never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_at_s: Option<Seconds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leave_at_s: Option<Seconds>,
    /// The stream is one kind of service discovery message, which the simulator sends when it is
    /// due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<DiscoveryStream>,
}

/// Which service discovery message a stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryStream {
    /// Its index in [`NetSpec::services`].
    pub service: usize,
    /// The node that is the client.
    pub client: usize,
    pub message: DiscoveryMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryMessage {
    /// To every client.
    Offer,
    /// To one client that sent a find.
    OfferToOne,
    StopOffer,
    Find,
    Subscribe,
    SubscribeAck,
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

/// 2026-01-01T00:00:00 UTC on the PTP timescale (TAI = UTC + 37 s).
pub const DEFAULT_PTP_EPOCH_S: u64 = 1_767_225_637;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimSpec {
    pub duration_s: Seconds,
    pub warmup_s: Seconds,
    pub seed: u64,
    pub trace_level: TraceLevel,
    pub trace_sample_interval_s: Seconds,
}

/// A requirement the run is checked against (from `satisfy R by x;` in the system part).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RequirementSpec {
    SyncAccuracy {
        id: String,
        max_offset_s: Seconds,
        settle_time_s: Seconds,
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
    pub sample_period_s: Option<Seconds>,
    /// `eventTriggered`, `timeTriggered` or `logicalExecutionTime` (the SysML literal).
    #[serde(default = "default_execution_model")]
    pub execution_model: String,
    #[serde(default)]
    pub delay_compensation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_age_s: Option<Seconds>,
}

/// Warnings for NIC values off the library default (none of them is simulated yet), as both
/// the elaborator and the Rust lowering report them.
pub fn nic_warnings(n: &Nic, nx: &str) -> Vec<String> {
    let mut w = Vec::new();
    if n.interrupt_coalescing_s != Seconds(0.0) {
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

impl FrameSync {
    pub fn is_free_running(&self) -> bool {
        matches!(self, Self::FreeRunning)
    }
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
    /// SOME/IP services; the messages of their service discovery are streams of [`Self::streams`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<SomeIpService>,
    /// Model content the simulator cannot honour yet (reported, never silently ignored).
    pub warnings: Vec<String>,
    /// Values the elaborator had to supply because neither the model nor the SysmlStdNet
    /// library gave one (`<path> = <value>`). Empty for a model on the bundled library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_defaults: Vec<String>,
    /// Configuration check results (`crate::check`), allowed ones included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::check::Finding>,
    /// Its crate checks it with `sysml_checks!` (see [`sysml_ir::checked`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
}

fn is_first(d: &usize) -> bool {
    *d == 0
}

impl NodeSpec {
    /// How the switch's controller directs multicast, if it does.
    pub(crate) fn multicast_control(&self) -> Option<&crate::net::MulticastControl> {
        self.bridge
            .as_ref()?
            .management
            .as_ref()?
            .multicast
            .as_ref()
    }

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
