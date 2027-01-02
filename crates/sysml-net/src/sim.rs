//! Discrete-event network simulator built from a [`NetSpec`] (PLAN P3 skeleton).
//!
//! Exact integer-nanosecond time on the `sysml-sim` DES queue. What is modelled:
//! - **Talkers** release frames on their *local* clock (so sync error moves the bursts),
//!   with the `paced`, `perLineBurst` and `singleBurst` patterns, UDP packetization and IPv4
//!   (in-path style) / IPv6 (source fragment header) fragmentation.
//! - **Ports and links**: full duplex, per-direction propagation delay with asymmetry,
//!   bit errors (frame corruption), serialization with preamble/SFD and the inter-frame gap.
//! - **Bridges**: store-and-forward or cut-through, fabric latency, 8 queues per egress port served in
//!   strict priority, per-queue capacity and a shared buffer, tail drop.
//! - **gPTP (802.1AS, P2P)**: Pdelay_Req/Resp/Resp_Follow_Up (meanLinkDelay,
//!   neighborRateRatio), two-step Sync/Follow_Up from a static grandmaster, time-aware relays
//!   with residence-time and rate-ratio correction, transparent bridges that forward gPTP like
//!   data, timestamp resolution and jitter, a PI servo with the unlocked -> locking -> locked
//!   -> holdover state machine and the sync receipt timeout.
//! - **Listeners**: fragment reassembly (buffer and timeout), per-frame latency, deadline and
//!   loss accounting.
//!
//! Every internal state is registered in [`Observer`] under its SysML path.
//!
//! Known simplifications (reported in `NetSpec::warnings` when the model asks for them):
//! CBS/TAS shapers, preemption, BMCA and closed control loops are later phases.
//! gPTP and Pdelay messages that cross transparent bridges are sent once per downstream
//! gPTP node (no multicast replication inside the transparent bridge).

use crate::rules::{is_vlan_id, is_vlan_tag};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use crate::net::packet::{EthAddr, Packet};

use serde::Serialize;
use sysml_sim::des::{EventQueue, SimTimeNs};
use sysml_sim::math;

use crate::capture::{CaptureRecord, CaptureSink, Direction};
use crate::check;
use crate::net::{BitsPerSecond, Hertz, Seconds};
use crate::net::{
    Bridge, ClockServo, ForwardingMode, GptpProfile, HostStack, PtpClock, TimeSource,
    UnknownMulticast,
};
use crate::observe::{EventKind, EventRec, LocId, Note, Observer, StateId, WhatId};
use crate::packet::{PacketBytes, PacketProvenance};
use crate::spec::*;
use crate::wire;

mod bound;
mod classify;
mod clock;
mod copies;
mod cpu;
mod discovery;
pub(crate) mod domains;
mod external;
mod igmp;
mod l2;
pub(crate) mod live;
pub use live::LiveSim;

mod mcast;
mod mcu;
mod model_map;
mod pipeline;
mod ptp;
mod receive;
mod record;
mod runnable;
mod setup;
mod sizes;
mod startup;
mod summary;
mod timeline;
mod timing_tree;
mod traffic;
mod transmit;

pub use bound::{burst_bounds, BurstReport, QueueBound};
pub use clock::Rng;
use clock::*;
pub use cpu::{processor_loads, ProcessorSummary, ProcessorTaskSummary};
pub use discovery::{ServiceClientSummary, ServiceSummary};
use external::External;
pub use external::{ExternalDelivery, ExternalPtpFrame};
pub use igmp::MulticastControlSummary;
use mcast::Multicast;
pub use mcu::{
    management_loads, ManagementSummary, ManagementTaskSummary, STATES as MANAGEMENT_STATES,
};
use pipeline::Pipelines;
pub use pipeline::{MipiChannelSummary, PipelineSummary};
pub use ptp::SERVO_STATES;
use ptp::*;
use record::CaptureRt;
pub use record::{simulate_with_capture, CaptureRequest, CaptureResult};
pub use setup::fragment_sizes;
use sizes::{FramePlan, FrameSizes};
pub use startup::{FirstFrame, LinkStartSummary, NodeStartSummary, StartupSummary};
pub use summary::{
    ClockSummary, CrossDomainSummary, PortPdelaySummary, PortSummary, QueueSummary,
    RequirementVerdict, RunSummary, StreamSummary,
};
use timeline::Timeline;
use traffic::Traffic;
use transmit::SharedSlot;

#[derive(Debug, Clone, Copy)]
enum Payload {
    Data {
        stream: u32,
        frame: u32,
        dgram: u32,
        frag: u16,
        nfrags: u16,
    },
    Ptp {
        msg: Ptp,
        from: u32,
        to: PtpTo,
    },
    External {
        id: u64,
    },
    /// IGMP or MLD: who listens to which multicast group.
    Group(igmp::GroupMsg),
}

impl Payload {
    /// Control traffic between neighbours: no VLAN admission and no forwarding by address, but
    /// explicit TCAM rules see it.
    fn is_link_local(&self) -> bool {
        matches!(self, Self::Ptp { .. } | Self::Group(_))
    }
}

/// Charge `bytes` in units of `cell_size_b` when configured, or byte-exact otherwise.
#[inline]
pub(super) fn charged_bytes(bytes: u32, cell_size_b: Option<u32>) -> u64 {
    let b = u64::from(bytes);
    match cell_size_b {
        Some(c) if c > 0 => {
            let c = u64::from(c);
            b.div_ceil(c) * c
        }
        _ => b,
    }
}

/// Inline single-entry storage for the common one-group frame case (zero heap allocation).
enum GroupRelease {
    One(u64),
    Many(Vec<u64>),
}

impl GroupRelease {
    fn new(n: usize) -> Self {
        if n <= 1 {
            Self::One(u64::MAX)
        } else {
            Self::Many(vec![u64::MAX; n])
        }
    }

    fn get(&self, i: usize) -> Option<u64> {
        match self {
            Self::One(v) => (i == 0).then_some(*v),
            Self::Many(vs) => vs.get(i).copied(),
        }
    }

    fn set(&mut self, i: usize, v: u64) {
        match self {
            Self::One(slot) if i == 0 => *slot = v,
            Self::Many(vs) => {
                if let Some(slot) = vs.get_mut(i) {
                    *slot = v;
                }
            }
            _ => {}
        }
    }

    fn iter(&self) -> std::slice::Iter<'_, u64> {
        match self {
            Self::One(v) => std::slice::from_ref(v).iter(),
            Self::Many(vs) => vs.iter(),
        }
    }
}

const MAX_SWITCH_HOPS: u8 = 32;
/// What a cut-through switch reads of a frame before it forwards it: the shortest frame, so
/// addresses, VLAN tag and the headers its rules look at are all in.
const CUT_THROUGH_WINDOW_B: u32 = 64;

#[derive(Debug, Clone)]
struct Frame {
    /// Most recent ingress, used to report actual bridge queue admissions.
    ingress_port: Option<usize>,
    /// Ethernet frame bytes (header, VLAN tag, payload, FCS); preamble and IFG excluded.
    bytes: u32,
    /// Bridge shared-buffer slot + 1 for replicated copies at the current bridge (`0` = unshared).
    shared_slot: u32,
    /// Data/gPTP/external frames: the packet itself, its header window eager and payload lazy or
    /// backed by a shared external buffer. Copies of a multicast frame share it until edited.
    pkt: Option<Arc<Packet>>,
    pcp: u8,
    queue_override: Option<u8>,
    /// Remaining hops once a bridge forwards from its modeled switch configuration.
    switch_hops: Option<u8>,
    switch_path: Option<Arc<copies::EgressVisit>>,
    mirrored: bool,
    route: u32,
    hop: u16,
    /// Multicast group index + 1 (0: unicast, forwarded along `route`).
    mcast: u16,
    payload: Payload,
}

impl Frame {
    /// A frame that sets out: no bridge has seen it yet.
    fn new(bytes: u32, pcp: u8, pkt: Option<Arc<Packet>>, payload: Payload) -> Self {
        Self {
            ingress_port: None,
            bytes,
            shared_slot: 0,
            pkt,
            pcp,
            queue_override: None,
            switch_hops: None,
            switch_path: None,
            mirrored: false,
            route: 0,
            hop: 0,
            mcast: 0,
            payload,
        }
    }
}

#[derive(Debug)]
enum Ev {
    FrameRelease {
        stream: u32,
        k: u32,
    },
    GroupRelease {
        stream: u32,
        k: u32,
        group: u32,
        release_t: u64,
    },
    TxDone {
        port: u32,
    },
    /// A shaped NIC has gathered enough tokens for the data frame at the head of a queue.
    ShaperReady {
        port: u32,
    },
    Rx {
        port: u32,
        frame: Frame,
        rx_start: u64,
    },
    Enqueue {
        port: u32,
        frame: Frame,
    },
    /// The grandmaster of domain `dom` sends its next Sync.
    SyncTimer {
        dom: u8,
    },
    /// The time of domain `dom` jumps (`GptpDomain::time_steps[ix]`).
    TimeStep {
        dom: u8,
        ix: u32,
    },
    /// Something at the management controller of switch `node`; void if `epoch` has passed.
    Mcu {
        node: u32,
        epoch: u32,
        what: mcu::McuEv,
    },
    /// A core of station `node` has done its task; void if that was interrupted.
    Cpu {
        node: u32,
        core: u32,
        token: u32,
    },
    /// Power, a cable, or the end of a start-up.
    Startup(startup::StartupEv),
    Discovery(discovery::DiscoveryEv),
    /// Something at the listeners of multicast groups.
    Group(igmp::GroupEv),
    /// `ix`: which of the node's link ends (`NodeRt::pdelay`) measures.
    PdelayTimer {
        node: u32,
        ix: u32,
    },
    SyncWatch {
        node: u32,
        dom: u8,
    },
    Sample,
    ReasmTimeout {
        node: u32,
        key: (u32, u32, u32),
    },
    MipiFrameStart {
        channel: u32,
        k: u64,
    },
    MipiFrameEnd {
        channel: u32,
        origin_ns: u64,
        transfer_ns: u64,
    },
    PipelineTriggerEth {
        stream: u32,
        frame: u32,
        bytes: u32,
        origin_ns: u64,
    },
    PipelineTick {
        pipeline: u32,
        k: u64,
    },
    PipelineComplete {
        pipeline: u32,
        origin_ns: u64,
        proc_ns: u64,
    },
}

struct QueueIds {
    occupancy: StateId,
    frames: StateId,
    drops: StateId,
}

struct PortRt {
    node: usize,
    /// The node's clock that timestamps it (an index into `NodeRt::oscs`).
    clock: usize,
    name: String,
    path: String,
    loc: LocId,
    peer: Option<usize>,
    speed_bps: f64,
    prop_ns: u64,
    /// PHY latency between the MAC and the wire, each direction (`phyTxLatency`, `phyRxLatency`).
    phy_tx_ns: u64,
    phy_rx_ns: u64,
    /// gPTP timestamps are taken at the wire (`timestampPoint = phy`), else at the MAC.
    ts_at_phy: bool,
    ber: f64,
    pcp_to_queue: [u8; 8],
    cap_b: [Option<u64>; 8],
    cell_size_b: Option<u32>,
    max_frames: Option<u32>,
    frame_size_limits: Option<FrameSizeLimits>,
    queues: [VecDeque<Frame>; 8],
    q_bytes: [u64; 8],
    queue_peaks_b: [u64; 8],
    busy: bool,
    busy_ns: u64,
    /// Bridge shared-buffer slot + bytes held by the frame currently serializing on the wire.
    tx_holding: Option<(u32, u64)>,
    tx_frames: u64,
    /// Frames transmitted per queue (all frames, like `tx_frames`).
    tx_frames_q: [u64; 8],
    ids: Vec<QueueIds>,
    id_busy: StateId,
    id_link_drops: StateId,
    /// The NIC's token bucket (end stations with `nic.shapingRate`).
    shaper: Option<ShaperRt>,
    /// Suppress synthetic stream releases egressing this port (replaced by external feed).
    external_replace_tx: bool,
    /// Suppress internal gPTP on this port and channel peer gPTP frames externally.
    external_ptp_channel: bool,
}

/// Token bucket in bits on the wire. Data frames wait for tokens; gPTP frames do not.
struct ShaperRt {
    rate_bps: f64,
    burst_bits: f64,
    tokens: f64,
    at: u64,
    /// A pending `ShaperReady`, so one is not scheduled per frame.
    wake: Option<u64>,
}

impl PortRt {
    /// The egress queue a frame goes to.
    fn queue_of(&self, frame: &Frame) -> usize {
        let of_pcp = self.pcp_to_queue[frame.pcp as usize & 7];
        frame.queue_override.unwrap_or(of_pcp) as usize
    }
}

impl ShaperRt {
    fn refill(&mut self, now: u64) {
        let add = now.saturating_sub(self.at) as f64 * 1e-9 * self.rate_bps;
        self.tokens = (self.tokens + add).min(self.burst_bits);
        self.at = now;
    }
    /// A frame longer than the bucket goes once the bucket is full.
    fn need(&self, bytes: u32) -> f64 {
        ((bytes as f64 + 20.0) * 8.0).min(self.burst_bits)
    }
}

struct Reasm {
    got: u16,
    n: u16,
    bytes: u64,
    dead: bool,
}

struct NodeRt {
    name: String,
    path: String,
    loc: LocId,
    /// `<node>.stack`: where datagrams are reassembled and delivered.
    loc_stack: LocId,
    /// Free-running local oscillator: every gPTP protocol timestamp (t1..t4, Sync ingress and
    /// egress, residence) is taken on it, as 802.1AS's LocalClock.
    /// One per clock of the node: the main one, then those tied to a port.
    oscs: Vec<Clock>,
    /// Unoverridden sampled drift (ppm) for each oscillator, restored if `drift_ppm` is cleared.
    drawn_drifts: Vec<f64>,
    /// The node's time in every gPTP domain: the oscillator, steered by that domain's servo.
    domains: Vec<domains::NodeDomain>,
    /// The domain whose clock applications release frames on.
    app_domain: usize,
    /// One per link end that some domain uses: this node's measurements of its links.
    pdelay: Vec<PdelayRt>,
    rng: Rng,
    port_base: usize,
    bridge: Option<Bridge>,
    l2: Option<l2::L2Runtime>,
    /// The switch's management controller, if modelled.
    mcu: Option<Box<mcu::McuRt>>,
    /// The station's CPU and RAM, if modelled.
    cpu: Option<Box<cpu::CpuRt>>,
    shared_cap: Option<u64>,
    shared_used: u64,
    shared_cell_size_b: Option<u32>,
    shared_slots: Vec<SharedSlot>,
    free_shared_slots: Vec<u32>,
    host: HostStack,
    rx_sink: Option<pipeline::RxSinkRt>,
    reasm: HashMap<(u32, u32, u32), Reasm>,
    reasm_used: u64,
    id_shared: Option<StateId>,
    id_reasm: StateId,
    id_reasm_drops: StateId,
    /// Hits of each of the bridge's TCAM rules (`<node>.tcam[<rule>].hits`).
    /// Whether a TCAM rule acts on the frames that leave.
    egress_rules: bool,
    tcam_ids: Vec<StateId>,
    tcam_counters: BTreeMap<u16, StateId>,
}

struct FrameTrack {
    plan: Arc<FramePlan>,
    release_t: u64,
    origin_ns: Option<u64>,
    remaining: u32,
    /// True release time of each datagram group (u64::MAX until released).
    group_release: GroupRelease,
    /// Worst datagram latency so far (datagram release -> last fragment delivered).
    max_dgram_lat: u64,
}

struct StreamRt {
    name: String,
    /// Index in `spec.streams`.
    spec_ix: usize,
    /// Multicast group index, and whether this stream releases the group's frames.
    mcast: Option<(u16, bool)>,
    pipeline_triggered: bool,
    next_k: u32,
    what: WhatId,
    talker: usize,
    listener: usize,
    route: u32,
    pcp: u8,
    period_local_ns: f64,
    load_multiplier: Option<f64>,
    phase_local_ns: f64,
    /// How a frame is cut up; of frames of different sizes the largest.
    plan: Arc<FramePlan>,
    /// If the frames have different sizes.
    sizes: Option<FrameSizes>,
    ip: IpVersion,
    mtu: u32,
    vlan: bool,
    deadline_ns: Option<u64>,
    frames: HashMap<u32, FrameTrack>,
    released: u64,
    released_counted: u64,
    delivered: u64,
    lost: u64,
    deadline_misses: u64,
    /// The first counted frame that was lost or late: when, and the state that counts such.
    first_bad: Option<(u64, StateId)>,
    latencies_ns: Vec<u64>,
    e2e_latencies_ns: Vec<u64>,
    /// The largest of `latencies_ns`.
    max_latency_ns: Option<u64>,
    max_span_ns: u64,
    id_released: StateId,
    id_delivered: StateId,
    id_lost: StateId,
    id_misses: StateId,
    id_latency: StateId,
}

/// A run of a network. Each part owns its data, and nothing else writes what is private to it;
/// what an event does to several of them is a method here, in the file of its subject.
pub struct NetSim {
    pub spec: NetSpec,
    pub obs: Observer,
    pub warnings: Vec<String>,
    time: Timeline,
    nodes: Vec<NodeRt>,
    ports: Vec<PortRt>,
    streams: Vec<StreamRt>,
    routes: Vec<Vec<u32>>,
    gptp: Gptp,
    multicast: Multicast,
    /// Only for a network in which something is not there from the start.
    startup: Option<startup::Startup>,
    /// Only for a network with SOME/IP services.
    discovery: Option<discovery::Discovery>,
    /// Only for a network in which a frame can become several.
    copies: Option<copies::CopyTracker>,
    pipelines: Pipelines,
    external: External,
    capture: Option<CaptureRt>,
    /// Only for a view that reads it.
    traffic: Option<Traffic>,
    /// Header-window depth of data packets: the deepest bridge classifier (`parserDepth`).
    window_depth: usize,
    /// True when at least one bridge has TCAM rules (so gPTP frames must carry inline Packets).
    any_tcam: bool,
}

impl NetSim {
    /// Route of a stream as SysML port paths (for reports).
    fn route_paths(&self, r: u32) -> Vec<String> {
        self.routes[r as usize]
            .iter()
            .map(|p| self.ports[*p as usize].path.clone())
            .collect()
    }

    // ---- run ----

    pub fn run(&mut self) -> RunSummary {
        self.advance_to(self.time.end_ns);
        self.summary()
    }

    /// Current simulation true time in integer nanoseconds.
    pub fn now_ns(&self) -> u64 {
        self.time.now_ns
    }

    /// True time (s) the run has reached.
    pub fn now_s(&self) -> f64 {
        self.time.now_ns as f64 * 1e-9
    }

    /// End of the run (s): `sim.duration`.
    pub fn duration_s(&self) -> f64 {
        self.time.end_ns as f64 * 1e-9
    }

    /// Handle every event up to and including true time `t_ns` (at most the run's duration),
    /// starting the run first if needed. Running in pieces gives the same run as one call.
    pub fn advance_to(&mut self, t_ns: u64) {
        let end = t_ns.min(self.time.end_ns);
        let mut q = match self.time.suspend() {
            Some(q) => q,
            None => self.initial_events(),
        };
        while q.peek_time().is_some_and(|t| t.0 <= end) {
            let (t, ev) = q.pop().expect("peeked");
            self.time.events_handled += 1;
            self.time.now_ns = t.0;
            self.handle(t.0, ev, &mut q);
        }
        self.time.now_ns = self.time.now_ns.max(end);
        self.time.resume(q);
    }

    /// Finish the run (to `sim.duration`) and summarize it.
    pub fn finish(&mut self) -> RunSummary {
        self.run()
    }

    /// A clock that starts far from 0, as one that counts from 1970, makes the number of the first
    /// frame too large for 32 bits. The frames of such a stream are numbered from the run's start.
    fn number_frames_from_the_start(&mut self) {
        for s in &mut self.streams {
            let l0 = self.nodes[s.talker].app().clock.read(0);
            let before = ((l0 - s.phase_local_ns) / s.period_local_ns).floor();
            if before > f64::from(u32::MAX / 2) {
                s.phase_local_ns += before * s.period_local_ns;
            }
        }
    }

    fn initial_events(&mut self) -> EventQueue<Ev> {
        self.number_frames_from_the_start();
        let mut q: EventQueue<Ev> = EventQueue::new();
        // Talkers: first frame at the first local release time >= 0.
        for (si, s) in self.streams.iter().enumerate() {
            let follows = s.pipeline_triggered || matches!(s.mcast, Some((_, false)));
            if follows || self.is_discovery_message(si) {
                continue; // triggered by a pipeline, its multicast group's leader or a service
            }
            let c = &self.nodes[s.talker].app().clock;
            let l0 = c.read(0);
            let k0 = ((l0 - s.phase_local_ns) / s.period_local_ns)
                .ceil()
                .max(0.0) as u32;
            let t = c.true_at(s.phase_local_ns + k0 as f64 * s.period_local_ns);
            q.schedule(
                SimTimeNs(t),
                Ev::FrameRelease {
                    stream: si as u32,
                    k: k0,
                },
            );
        }
        self.time.schedule_early(&mut q);
        self.schedule_initial_mipi(&mut q);
        self.schedule_initial_pipelines(&mut q);
        self.initial_gptp_events(&mut q);
        self.begin_startup(&mut q);
        self.start_mcus(&mut q);
        self.begin_group_control(&mut q);
        self.begin_discovery(&mut q);
        q.schedule(SimTimeNs(0), Ev::Sample);
        q
    }

    fn on_shaper_ready(&mut self, now: u64, port: usize, q: &mut EventQueue<Ev>) {
        let p = &mut self.ports[port];
        if let Some(sh) = p.shaper.as_mut() {
            if sh.wake == Some(now) {
                sh.wake = None;
            }
        }
        if !p.busy {
            self.start_tx(now, port, q);
        }
    }

    fn handle(&mut self, now: u64, ev: Ev, q: &mut EventQueue<Ev>) {
        match ev {
            Ev::FrameRelease { stream, k } => self.on_frame_release(now, stream, k, q),
            Ev::GroupRelease {
                stream,
                k,
                group,
                release_t,
            } => self.on_group_release(now, stream, k, group, release_t, q),
            Ev::TxDone { port } => self.on_tx_done(now, port as usize, q),
            Ev::ShaperReady { port } => self.on_shaper_ready(now, port as usize, q),
            Ev::Rx {
                port,
                frame,
                rx_start,
            } => self.on_rx(now, port as usize, frame, rx_start, q),
            Ev::Enqueue { port, frame } => self.enqueue(now, port as usize, frame, q),
            Ev::Mcu { node, epoch, what } => self.on_mcu(now, node as usize, epoch, what, q),
            Ev::Startup(what) => {
                self.on_startup(now, what, q);
                self.look_who_is_there(now, q);
                self.look_at_listeners(now, q);
            }
            Ev::Discovery(what) => self.on_discovery(now, what, q),
            Ev::Group(what) => self.on_group_event(now, what, q),
            Ev::SyncTimer { dom } => self.on_sync_timer(now, dom as usize, q),
            Ev::TimeStep { dom, ix } => self.on_time_step(now, dom as usize, ix as usize),
            Ev::PdelayTimer { node, ix } => {
                self.on_pdelay_timer(now, node as usize, ix as usize, q)
            }
            Ev::SyncWatch { node, dom } => self.on_sync_watch(now, node as usize, dom as usize, q),
            Ev::Sample => self.on_sample(now, q),
            Ev::ReasmTimeout { node, key } => self.on_reasm_timeout(now, node as usize, key),
            Ev::MipiFrameStart { channel, k } => self.on_mipi_frame_start(now, channel, k, q),
            Ev::MipiFrameEnd {
                channel,
                origin_ns,
                transfer_ns,
            } => self.on_mipi_frame_end(now, channel, origin_ns, transfer_ns, q),
            Ev::PipelineTriggerEth {
                stream,
                frame,
                bytes,
                origin_ns,
            } => self.trigger_eth_pipelines(now, (stream, frame), bytes, origin_ns, q),
            Ev::Cpu { node, core, token } => {
                self.on_cpu(now, node as usize, core as usize, token, q)
            }
            Ev::PipelineTick { pipeline, k } => self.on_pipeline_tick(now, pipeline, k, q),
            Ev::PipelineComplete {
                pipeline,
                origin_ns,
                proc_ns,
            } => self.on_pipeline_complete(now, pipeline, origin_ns, proc_ns, q),
        }
    }

    // ---- traffic ----

    fn frame_label(&self, f: &Frame) -> (WhatId, u32, u32, u16) {
        match f.payload {
            Payload::Data {
                stream,
                frame,
                dgram,
                frag,
                ..
            } => (self.streams[stream as usize].what, frame, dgram, frag),
            Payload::Ptp { msg, to, .. } => {
                (self.gptp.domains[to.dom()].what[msg.idx()], msg.seq(), 0, 0)
            }
            Payload::External { id } => (self.external.what, id as u32, 0, 0),
            Payload::Group(msg) => self.multicast.group_label(msg),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn log(
        &mut self,
        t: u64,
        kind: EventKind,
        at: LocId,
        f: &Frame,
        queue: u8,
        ts: f64,
        note: Note,
    ) {
        self.log_timed(t, kind, at, f, queue, ts, note, 0, 0);
    }

    /// [`NetSim::log`] with the latency and span of a completed frame.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn log_timed(
        &mut self,
        t: u64,
        kind: EventKind,
        at: LocId,
        f: &Frame,
        queue: u8,
        ts: f64,
        note: Note,
        lat_ns: u64,
        span_ns: u64,
    ) {
        if !self.obs.full() {
            return;
        }
        let (what, seq, dgram, frag) = self.frame_label(f);
        self.obs.record(&EventRec {
            t,
            kind,
            at,
            what,
            seq,
            dgram,
            frag,
            bytes: f.bytes,
            queue,
            ts,
            note,
            lat_ns,
            span_ns,
        });
    }

    /// A frame was dropped: it is lost for its stream (of copies, once the last one is settled, for
    /// the listeners that got none), gPTP values are recycled, and
    /// external drops are counted.
    fn mark_lost(&mut self, now: u64, f: &Frame) {
        match f.payload {
            Payload::Ptp { msg, .. } => {
                self.gptp.in_flight.release(msg);
            }
            Payload::External { .. } => {
                self.external.dropped += 1;
            }
            Payload::Group(_) => {}
            Payload::Data { stream, frame, .. } => {
                if self.copies.is_some() {
                    self.settle_copy(now, f, None);
                    return;
                }
                self.lose_frame(now, stream as usize, frame);
            }
        }
    }

    fn lose_frame(&mut self, now: u64, si: usize, k: u32) {
        let s = &mut self.streams[si];
        if let Some(tr) = s.frames.remove(&k) {
            if tr.release_t >= self.obs.stats_from_ns {
                s.lost += 1;
                s.first_bad.get_or_insert((now, s.id_lost));
            }
            let (id, v) = (s.id_lost, s.lost as f64);
            self.obs.set(now, id, v);
            self.forget_parts(now, si, k);
        }
    }
}

/// Elaborate-free convenience: build and run.
pub fn simulate(spec: NetSpec) -> Result<(RunSummary, Observer), String> {
    simulate_to(spec, None)
}

/// Build and run, streaming the logs to a run directory when `out` is given (finish it with
/// [`Observer::finish_run`]); without it the logs stay in memory.
pub fn simulate_to(
    spec: NetSpec,
    out: Option<(&std::path::Path, crate::columnar::RunFormat)>,
) -> Result<(RunSummary, Observer), String> {
    simulate_with_capture(spec, out, None).map(|(s, o, _)| (s, o))
}

#[cfg(test)]
mod tests;
