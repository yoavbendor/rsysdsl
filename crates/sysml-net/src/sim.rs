//! Discrete-event network simulator built from a [`NetSpec`] (PLAN P3 skeleton).
//!
//! Exact integer-nanosecond time on the `sysml-sim` DES queue. What is modelled:
//! - **Talkers** release frames on their *local* clock (so sync error moves the bursts),
//!   with the `paced`, `perLineBurst` and `singleBurst` patterns, UDP packetization and IPv4
//!   (in-path style) / IPv6 (source fragment header) fragmentation.
//! - **Ports and links**: full duplex, per-direction propagation delay with asymmetry,
//!   bit errors (frame corruption), serialization with preamble/SFD and the inter-frame gap.
//! - **Bridges**: store-and-forward, fabric latency, 8 queues per egress port served in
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
//! CBS/TAS shapers, preemption, cut-through, BMCA and closed control loops are later phases.
//! gPTP and Pdelay messages that cross transparent bridges are sent once per downstream
//! gPTP node (no multicast replication inside the transparent bridge).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use crate::net::packet::{EthAddr, Packet};

use serde::Serialize;
use sysml_sim::des::{EventQueue, SimTimeNs};

use crate::capture::{CaptureRecord, CaptureSink, Direction};
use crate::check;
use crate::net::{Bridge, ClockServo, HostStack, UnknownMulticast};
use crate::observe::{EventKind, EventRec, LocId, Note, Observer, StateId, WhatId};
use crate::packet::{PacketBytes, PacketProvenance};
use crate::spec::*;
use crate::wire;

mod bound;
mod classify;
mod copies;
mod l2;
mod live;
pub use live::LiveSim;

mod mcast;
mod model_map;
mod timing_tree;

pub use bound::{burst_bounds, BurstReport, QueueBound};

/// The servo states, in the order the run counts them.
pub const SERVO_STATES: [&str; 4] = ["unlocked", "locking", "locked", "holdover"];
const UNLOCKED: usize = 0;
const LOCKING: usize = 1;
const LOCKED: usize = 2;
const HOLDOVER: usize = 3;

/// gPTP message sizes (802.1AS PTP message + Ethernet header + FCS; gPTP frames are untagged).
const SYNC_B: u32 = 44 + 14 + 4;
const FOLLOW_UP_B: u32 = 76 + 14 + 4;
const PDELAY_B: u32 = 54 + 14 + 4;

// ------------------------------------------------------------------------------------------
// randomness
// ------------------------------------------------------------------------------------------

/// SplitMix64, seeded from (run seed, entity path): adding an entity never reshuffles another.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn for_path(seed: u64, path: &str) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in path.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Rng(h ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in (0, 1).
    pub fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) * (1.0 / (1u64 << 53) as f64)
    }
    pub fn symmetric(&mut self, bound: f64) -> f64 {
        (2.0 * self.unit() - 1.0) * bound
    }
    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.unit(), self.unit());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
    /// Sample a duration distribution (seconds), clamped at >= 0 and at `bound` if set.
    pub fn sample(&mut self, d: &Dist) -> f64 {
        let x = match d.kind {
            DistKind::Fixed => d.mean,
            DistKind::Uniform => d.mean + self.symmetric(d.spread),
            DistKind::Normal => d.mean + d.spread * self.normal(),
            DistKind::Exponential => -d.mean * self.unit().ln(),
        };
        let x = x.max(0.0);
        if d.bound > 0.0 {
            x.min(d.bound)
        } else {
            x
        }
    }
}

fn s_to_ns(s: f64) -> u64 {
    (s * 1e9).round().max(0.0) as u64
}

// ------------------------------------------------------------------------------------------
// clocks
// ------------------------------------------------------------------------------------------

/// Local oscillator: piecewise linear in true time, steered by the servo.
#[derive(Debug, Clone)]
struct Clock {
    base_t: u64,
    base_l: f64,
    drift_ppm: f64,
    adj_ppm: f64,
    res_ns: f64,
    jitter: Dist,
}

impl Clock {
    fn rate(&self) -> f64 {
        1.0 + (self.drift_ppm + self.adj_ppm) * 1e-6
    }
    fn read(&self, t: u64) -> f64 {
        self.base_l + (t as f64 - self.base_t as f64) * self.rate()
    }
    fn rebase(&mut self, t: u64) {
        self.base_l = self.read(t);
        self.base_t = t;
    }
    fn set_adj(&mut self, t: u64, adj_ppm: f64) {
        self.rebase(t);
        self.adj_ppm = adj_ppm;
    }
    fn step(&mut self, t: u64, delta_ns: f64) {
        self.rebase(t);
        self.base_l += delta_ns;
    }
    /// Earliest true time at which the local clock reads `local` (assuming no further steering).
    fn true_at(&self, local: f64) -> u64 {
        let dt = (local - self.base_l) / self.rate();
        (self.base_t as f64 + dt).ceil().max(0.0) as u64
    }
    /// Hardware timestamp: quantized to the resolution, plus jitter.
    fn timestamp(&self, t: u64, rng: &mut Rng) -> f64 {
        let jitter_ns = rng.sample(&self.jitter) * 1e9;
        self.stamp(t, jitter_ns)
    }
    /// The clock's reading at `t`, quantized to the resolution, plus a given capture error.
    fn stamp(&self, t: u64, jitter_ns: f64) -> f64 {
        let l = self.read(t);
        let q = if self.res_ns > 0.0 {
            (l / self.res_ns).floor() * self.res_ns
        } else {
            l
        };
        q + jitter_ns
    }
}

/// One hardware capture of an ingress event read on both of a node's clocks: the free-running
/// oscillator (protocol timestamps) and the disciplined clock (what the servo compares). It is
/// one capture, so it has one capture error (jitter), drawn once.
fn capture(osc: &Clock, clock: &Clock, t: u64, rng: &mut Rng) -> (f64, f64) {
    let jitter_ns = rng.sample(&osc.jitter) * 1e9;
    (osc.stamp(t, jitter_ns), clock.stamp(t, jitter_ns))
}

#[derive(Debug, Clone)]
struct Servo {
    spec: ClockServo,
    state: usize,
    integral_ppm: f64,
    consecutive_in_lock: u32,
    last_sync_t: Option<u64>,
}

// ------------------------------------------------------------------------------------------
// frames and events
// ------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Ptp {
    Sync {
        seq: u32,
    },
    /// `v`: (origin, correction, rate ratio) in [`NetSim::ptp_vals`].
    FollowUp {
        seq: u32,
        v: u32,
    },
    PdelayReq {
        seq: u32,
    },
    /// `v`: t2 in [`NetSim::ptp_vals`].
    PdelayResp {
        seq: u32,
        v: u32,
    },
    /// `v`: t3 in [`NetSim::ptp_vals`].
    PdelayRespFu {
        seq: u32,
        v: u32,
    },
}

impl Ptp {
    const NAMES: [&'static str; 5] = [
        "Sync",
        "Follow_Up",
        "Pdelay_Req",
        "Pdelay_Resp",
        "Pdelay_Resp_Follow_Up",
    ];

    fn idx(&self) -> usize {
        match self {
            Ptp::Sync { .. } => 0,
            Ptp::FollowUp { .. } => 1,
            Ptp::PdelayReq { .. } => 2,
            Ptp::PdelayResp { .. } => 3,
            Ptp::PdelayRespFu { .. } => 4,
        }
    }

    #[allow(dead_code)]
    fn name(&self) -> &'static str {
        match self {
            Ptp::Sync { .. } => "Sync",
            Ptp::FollowUp { .. } => "Follow_Up",
            Ptp::PdelayReq { .. } => "Pdelay_Req",
            Ptp::PdelayResp { .. } => "Pdelay_Resp",
            Ptp::PdelayRespFu { .. } => "Pdelay_Resp_Follow_Up",
        }
    }
    fn seq(&self) -> u32 {
        match *self {
            Ptp::Sync { seq }
            | Ptp::FollowUp { seq, .. }
            | Ptp::PdelayReq { seq }
            | Ptp::PdelayResp { seq, .. }
            | Ptp::PdelayRespFu { seq, .. } => seq,
        }
    }
    fn is_event(&self) -> bool {
        matches!(
            self,
            Ptp::Sync { .. } | Ptp::PdelayReq { .. } | Ptp::PdelayResp { .. }
        )
    }
}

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
        to: u32,
    },
}

const MAX_SWITCH_HOPS: u8 = 32;

#[derive(Debug, Clone)]
struct Frame {
    /// Ethernet frame bytes (header, VLAN tag, payload, FCS); preamble and IFG excluded.
    bytes: u32,
    /// Data frames: the packet itself, its header window eager and its payload lazy. Bridge
    /// classifiers match on and edit these bytes; captures read them. Copies of a multicast
    /// frame share it until one of them is edited.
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
    SyncTimer,
    /// `ix`: which of the node's link ends (`GptpRt::pdelay`) measures.
    PdelayTimer {
        node: u32,
        ix: u32,
    },
    SyncWatch {
        node: u32,
    },
    Sample,
    ReasmTimeout {
        node: u32,
        key: (u32, u32, u32),
    },
}

// ------------------------------------------------------------------------------------------
// runtime entities
// ------------------------------------------------------------------------------------------

struct QueueIds {
    occupancy: StateId,
    frames: StateId,
    drops: StateId,
}

struct PortRt {
    node: usize,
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
    frame_size_limits: Option<FrameSizeLimits>,
    queues: [VecDeque<Frame>; 8],
    q_bytes: [u64; 8],
    queue_peaks_b: [u64; 8],
    busy: bool,
    busy_ns: u64,
    tx_frames: u64,
    /// Frames transmitted per queue (all frames, like `tx_frames`).
    tx_frames_q: [u64; 8],
    ids: Vec<QueueIds>,
    id_busy: StateId,
    id_link_drops: StateId,
    /// The NIC's token bucket (end stations with `nic.shapingRate`).
    shaper: Option<ShaperRt>,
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

impl PdelayRt {
    fn new(
        obs: &mut Observer,
        port_path: &str,
        peer: usize,
        r_out: u32,
        port_ix: usize,
        as_capable_static: bool,
        interval_ns: u64,
    ) -> Self {
        PdelayRt {
            peer,
            r_out,
            port: port_ix,
            interval_ns,
            seq: 0,
            outstanding: false,
            t1: None,
            t2: 0.0,
            t4: None,
            history: VecDeque::new(),
            mld_ns: 0.0,
            nrr: 1.0,
            lost: 0,
            lost_run: 0,
            // 802.1AS: not asCapable until Pdelay has measured the link.
            as_capable: as_capable_static,
            id_as_capable: (!as_capable_static)
                .then(|| obs.num(format!("{port_path}.asCapable"), "1", 0.0)),
            id_mld: obs.num(format!("{port_path}.meanLinkDelay"), "s", 0.0),
            id_nrr: obs.num(format!("{port_path}.neighborRateRatio"), "1", 1.0),
            id_lost: obs.num(format!("{port_path}.pdelayLost"), "1", 0.0),
        }
    }
}

impl GptpRt {
    /// The link end facing `peer`.
    fn pd_ix(&self, peer: usize) -> Option<usize> {
        self.pdelay.iter().position(|p| p.peer == peer)
    }
    /// The upstream port's measurement (what Sync is corrected with).
    fn up_pd(&self) -> Option<&PdelayRt> {
        let (u, _, _) = self.upstream?;
        self.pdelay.iter().find(|p| p.peer == u)
    }
    /// 802.1AS: a master port sends Sync and Follow_Up only while it is asCapable.
    fn down_as_capable(&self, peer: usize) -> bool {
        self.pdelay
            .iter()
            .find(|p| p.peer == peer)
            .is_none_or(|p| p.as_capable)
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

/// One port's Pdelay initiator (802.1AS MDPdelayReq): every port of every gPTP node measures
/// its link, so each link is measured from both ends.
struct PdelayRt {
    /// The gPTP neighbour, the route to it and the global index of the first port on that route.
    peer: usize,
    r_out: u32,
    port: usize,
    interval_ns: u64,
    seq: u32,
    outstanding: bool,
    t1: Option<f64>,
    t2: f64,
    t4: Option<f64>,
    history: VecDeque<(f64, f64)>,
    mld_ns: f64,
    nrr: f64,
    lost: u64,
    /// Lost responses in a row, and 802.1AS asCapable (always true with `asCapableStatic`).
    lost_run: u32,
    as_capable: bool,
    id_mld: StateId,
    id_nrr: StateId,
    id_lost: StateId,
    id_as_capable: Option<StateId>,
}

struct GptpRt {
    is_gm: bool,
    /// Takes part in gPTP (end stations and time-aware bridges; not transparent bridges).
    member: bool,
    /// Upstream gPTP peer and the routes to and from it.
    upstream: Option<(usize, u32, u32)>,
    /// Downstream gPTP peers and the route to each.
    downstream: Vec<(usize, u32)>,
    /// One per link end: the upstream port's and every downstream port's.
    pdelay: Vec<PdelayRt>,
    /// (seq, oscillator ingress timestamp, disciplined-clock ingress timestamp).
    sync_in: Option<(u32, f64, f64)>,
    fu_in: Option<(u32, f64, f64, f64)>,
    /// Per downstream: (seq, egress timestamp) of the forwarded Sync awaiting its Follow_Up.
    pending: Vec<Option<(u32, f64)>>,
    rr_cum: f64,
    syncs: u64,
    id_rr: StateId,
    id_meas: StateId,
    id_syncs: StateId,
}

struct NodeRt {
    name: String,
    path: String,
    loc: LocId,
    /// `<node>.stack`: where datagrams are reassembled and delivered.
    loc_stack: LocId,
    /// Free-running local oscillator: every gPTP protocol timestamp (t1..t4, Sync ingress and
    /// egress, residence) is taken on it, as 802.1AS's LocalClock.
    osc: Clock,
    /// Disciplined clock (oscillator + servo): what applications release frames on.
    clock: Clock,
    servo: Servo,
    rng: Rng,
    port_base: usize,
    bridge: Option<Bridge>,
    l2: Option<l2::L2Runtime>,
    shared_cap: Option<u64>,
    shared_used: u64,
    host: HostStack,
    reasm: HashMap<(u32, u32, u32), Reasm>,
    reasm_used: u64,
    gptp: GptpRt,
    id_true_off: StateId,
    id_adj: StateId,
    id_state: StateId,
    id_integral: StateId,
    id_shared: Option<StateId>,
    id_reasm: StateId,
    id_reasm_drops: StateId,
    max_abs_offset_after_settle: f64,
    /// Offsets sampled (at Syncs) after the settle time.
    offset_samples_after_settle: u64,
    /// Hits of each of the bridge's TCAM rules (`<node>.tcam[<rule>].hits`).
    tcam_ids: Vec<StateId>,
    tcam_counters: BTreeMap<u16, StateId>,
}

struct FrameTrack {
    release_t: u64,
    remaining: u32,
    lost: bool,
    /// True release time of each datagram group (u64::MAX until released).
    group_release: Vec<u64>,
    /// Worst datagram latency so far (datagram release -> last fragment delivered).
    max_dgram_lat: u64,
}

struct StreamRt {
    name: String,
    /// Index in `spec.streams`.
    spec_ix: usize,
    /// Multicast group index, and whether this stream releases the group's frames.
    mcast: Option<(u16, bool)>,
    what: WhatId,
    talker: usize,
    listener: usize,
    route: u32,
    pcp: u8,
    period_local_ns: f64,
    load_multiplier: Option<f64>,
    phase_local_ns: f64,
    /// Datagram groups: (offset from frame release, local ns; payload bytes of each datagram).
    groups: Vec<(f64, Vec<u32>)>,
    dgram_count: u32,
    /// Group index of each datagram of a frame.
    dgram_group: Vec<u32>,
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
    latencies_ns: Vec<u64>,
    /// The largest of `latencies_ns`.
    max_latency_ns: Option<u64>,
    max_span_ns: u64,
    id_released: StateId,
    id_delivered: StateId,
    id_lost: StateId,
    id_misses: StateId,
    id_latency: StateId,
}

// ------------------------------------------------------------------------------------------
// packetization
// ------------------------------------------------------------------------------------------

/// Ethernet frame sizes (bytes, excl. preamble/IFG) of one UDP datagram after IP fragmentation.
pub fn fragment_sizes(payload: u32, ip: IpVersion, mtu: u32, vlan: bool) -> Vec<u32> {
    let l2 = 14 + if vlan { 4 } else { 0 } + 4;
    let (iph, fragh) = match ip {
        IpVersion::Ipv4 => (20, 0),
        IpVersion::Ipv6 => (40, 8),
    };
    let ip_payload = payload + 8; // UDP header
    if iph + ip_payload <= mtu {
        return vec![(l2 + iph + ip_payload).max(64)];
    }
    let per = ((mtu - iph - fragh) / 8) * 8;
    let mut out = Vec::new();
    let mut left = ip_payload;
    while left > 0 {
        let d = left.min(per);
        out.push((l2 + iph + fragh + d).max(64));
        left -= d;
    }
    out
}

/// Datagram release groups of one frame: (offset in local ns, datagram payloads).
fn release_groups(t: &TrafficSpec) -> Vec<(f64, Vec<u32>)> {
    let bytes = t.bytes_per_frame.round().max(1.0) as u64;
    let pay = t.udp_payload_b.round().max(1.0) as u64;
    let window = t.period_s * t.active_fraction * 1e9;
    let split = |total: u64| -> Vec<u32> {
        let mut v = Vec::new();
        let mut left = total;
        while left > 0 {
            let d = left.min(pay);
            v.push(d as u32);
            left -= d;
        }
        v
    };
    match t.pattern {
        TxPattern::SingleBurst => vec![(0.0, split(bytes))],
        TxPattern::Paced => {
            let d = split(bytes);
            let n = d.len() as f64;
            d.into_iter()
                .enumerate()
                .map(|(i, p)| (i as f64 * window / n, vec![p]))
                .collect()
        }
        TxPattern::PerLineBurst => {
            let lines = t.lines_per_frame.max(1) as u64;
            (0..lines)
                .map(|j| {
                    let lb = bytes / lines + u64::from(j < bytes % lines);
                    (j as f64 * window / lines as f64, split(lb))
                })
                .filter(|(_, d)| !d.is_empty())
                .collect()
        }
    }
}

// ------------------------------------------------------------------------------------------
// the simulator
// ------------------------------------------------------------------------------------------

pub struct NetSim {
    pub spec: NetSpec,
    pub obs: Observer,
    nodes: Vec<NodeRt>,
    ports: Vec<PortRt>,
    streams: Vec<StreamRt>,
    routes: Vec<Vec<u32>>,
    gm: Option<usize>,
    sync_interval_ns: u64,
    sample_ns: u64,
    duration_ns: u64,
    sync_seq: u32,
    id_gm_seq: Option<StateId>,
    settle_ns: u64,
    events_handled: u64,
    /// `what` ids of the gPTP message types, by [`Ptp::idx`].
    ptp_what: [WhatId; 5],
    pub warnings: Vec<String>,
    capture: Option<CaptureRt>,
    /// Multicast groups and the bridges' forwarding tables.
    mcast: Vec<mcast::McastRt>,
    mdb: Vec<mcast::Mdb>,
    /// Only enabled for runs containing a bridge with modeled L2 forwarding.
    copies: Option<copies::CopyTracker>,
    /// Pending events between [`NetSim::start`] and the end of the run.
    queue: Option<EventQueue<Ev>>,
    /// True time (ns) the run has reached.
    now_ns: u64,
    /// Header-window depth of data packets: the deepest bridge classifier (`parserDepth`).
    window_depth: usize,
    /// Timestamps carried by gPTP messages in flight (kept out of [`Frame`] so every event
    /// stays small); append-only, a few hundred entries per simulated second.
    ptp_vals: Vec<[f64; 3]>,
}

/// Packet capture at selected ports (see [`NetSim::capture_ports`]).
struct CaptureRt {
    selected: Vec<bool>,
    sink: Box<dyn CaptureSink>,
    records: u64,
    error: Option<std::io::Error>,
    /// Records not yet written, earliest first. An ingress record is stamped at the frame's
    /// start but made when its last bit arrives, so records are held for `horizon_ns` (the
    /// longest frame time of any port) and written in timestamp order.
    pending: std::collections::BinaryHeap<std::cmp::Reverse<PendingRecord>>,
    seq: u64,
    horizon_ns: u64,
}

struct PendingRecord {
    t: u64,
    seq: u64,
    rec: CaptureRecord,
}

impl PartialEq for PendingRecord {
    fn eq(&self, o: &Self) -> bool {
        (self.t, self.seq) == (o.t, o.seq)
    }
}
impl Eq for PendingRecord {}
impl PartialOrd for PendingRecord {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for PendingRecord {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.t, self.seq).cmp(&(o.t, o.seq))
    }
}

impl CaptureRt {
    /// Write every held record stamped before `before` (all of them for `u64::MAX`).
    fn release(&mut self, before: u64) {
        while let Some(std::cmp::Reverse(p)) = self.pending.peek() {
            if p.t >= before || self.error.is_some() {
                break;
            }
            let std::cmp::Reverse(p) = self.pending.pop().unwrap();
            match self.sink.record(&p.rec) {
                Ok(()) => self.records += 1,
                Err(e) => self.error = Some(e),
            }
        }
    }
}

/// Per-stream results.
#[derive(Debug, Clone, Serialize)]
pub struct StreamSummary {
    pub name: String,
    pub talker: String,
    pub listener: String,
    pub criticality: String,
    pub path: Vec<String>,
    /// Frames released after warmup (all counts and latencies below are after warmup).
    pub frames_released: u64,
    /// Release of the frame -> its last byte delivered (includes the talker's own spreading).
    pub frame_span_max_s: Option<f64>,
    pub frames_delivered: u64,
    pub frames_lost: u64,
    pub deadline_s: Option<f64>,
    pub deadline_misses: u64,
    pub in_flight_at_end: u64,
    /// Per frame: the worst datagram latency (datagram release -> last fragment delivered).
    /// The deadline applies to this.
    pub latency_min_s: Option<f64>,
    pub latency_mean_s: Option<f64>,
    pub latency_p99_s: Option<f64>,
    pub latency_max_s: Option<f64>,
    /// Multicast group the stream was sent in (one transmission for all its listeners).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multicast_group: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClockSummary {
    pub node: String,
    pub is_grandmaster: bool,
    /// False for transparent bridges: they forward gPTP and their clock free-runs.
    pub gptp_member: bool,
    pub drift_ppm: f64,
    pub servo_state: String,
    pub syncs_received: u64,
    /// Time of the last Sync this clock's servo used; `None` for a gPTP slave that never
    /// received one (and for the grandmaster and non-members).
    pub last_sync_s: Option<f64>,
    pub max_abs_offset_after_settle_s: f64,
    pub mean_link_delay_s: Option<f64>,
    pub neighbor_rate_ratio: Option<f64>,
    pub pdelay_lost: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueSummary {
    pub path: String,
    pub max_occupancy_b: f64,
    /// Frames transmitted from this queue over the whole run. Summed over a port's queues this
    /// equals `PortSummary::tx_frames`. (The `queues[q].frames` state is the queue depth instead.)
    pub frames: u64,
    pub drops: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortSummary {
    pub path: String,
    pub speed_bps: f64,
    pub utilization: f64,
    pub tx_frames: u64,
    pub queues: Vec<QueueSummary>,
    /// gPTP ports: this port's own Pdelay measurement of its link (802.1AS measures every link
    /// from both ends).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdelay: Option<PortPdelaySummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortPdelaySummary {
    pub requests: u32,
    pub mean_link_delay_s: f64,
    pub neighbor_rate_ratio: f64,
    pub lost: u64,
    pub as_capable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementVerdict {
    pub id: String,
    pub pass: bool,
    pub measured: String,
    pub limit: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub system: String,
    pub duration_s: f64,
    pub warmup_s: f64,
    pub seed: u64,
    pub trace_level: TraceLevel,
    pub events: u64,
    pub states: usize,
    pub streams: Vec<StreamSummary>,
    pub clocks: Vec<ClockSummary>,
    pub ports: Vec<PortSummary>,
    pub requirements: Vec<RequirementVerdict>,
    pub pass: bool,
    pub warnings: Vec<String>,
}

impl NetSim {
    pub fn new(spec: NetSpec) -> Result<Self, String> {
        let sys = spec.system.clone();
        let seed = spec.sim.seed;
        let settle_ns = spec
            .requirements
            .iter()
            .filter_map(|r| match r {
                RequirementSpec::SyncAccuracy { settle_time_s, .. } => {
                    Some(s_to_ns(*settle_time_s))
                }
                _ => None,
            })
            .max()
            .unwrap_or(s_to_ns(spec.sim.warmup_s));
        let mut obs = Observer::new(spec.sim.trace_level, s_to_ns(spec.sim.warmup_s));
        let mut warnings = spec.warnings.clone();

        // ---- nodes and ports ----
        let mut nodes = Vec::new();
        let mut ports: Vec<PortRt> = Vec::new();
        for n in &spec.nodes {
            classify::validate(n)?;
            let path = format!("{sys}.{}", n.name);
            let mut rng = Rng::for_path(seed, &format!("{path}.clock"));
            // Both draws always happen, so setting one exact value leaves every other draw as it was.
            let drawn_drift = rng.symmetric(n.clock.nominal_drift_ppm);
            let drawn_off = rng.symmetric(n.clock.initial_offset_s);
            let drift = n.clock.drift_ppm.unwrap_or(drawn_drift);
            let off0 = n.clock.start_offset_s.unwrap_or(drawn_off) * 1e9;
            let clock = Clock {
                base_t: 0,
                base_l: off0,
                drift_ppm: drift,
                adj_ppm: 0.0,
                res_ns: n.clock.timestamp_resolution_s * 1e9,
                jitter: n.clock.timestamp_jitter,
            };
            let port_base = ports.len();
            let l2 = l2::L2Runtime::new(n, port_base)?;
            for p in &n.ports {
                if p.gptp_vlan.is_some_and(|vid| !(1..=4094).contains(&vid)) {
                    return Err(format!("{path}.{}: invalid gPTP VLAN", p.name));
                }
                let ppath = format!("{path}.egress[{}]", p.name);
                let ids = (0..8)
                    .map(|q| QueueIds {
                        occupancy: obs.num(format!("{ppath}.queues[{q}].occupancy"), "B", 0.0),
                        frames: obs.num(format!("{ppath}.queues[{q}].frames"), "1", 0.0),
                        drops: obs.num(format!("{ppath}.queues[{q}].drops"), "1", 0.0),
                    })
                    .collect();
                let mut cap = [None; 8];
                for (q, c) in p.queue_capacity_b.iter().enumerate() {
                    cap[q] = c.map(|b| b as u64);
                }
                if p.frame_size_limits
                    .is_some_and(|l| l.rx_untagged.min(l.rx_tagged).min(l.tx) < 64)
                {
                    return Err(format!(
                        "{path}.{}: Ethernet frame limits must be at least 64 bytes",
                        p.name
                    ));
                }
                ports.push(PortRt {
                    node: nodes.len(),
                    name: p.name.clone(),
                    id_busy: obs.num(format!("{ppath}.txBusy"), "1", 0.0),
                    id_link_drops: obs.num(format!("{ppath}.linkErrors"), "1", 0.0),
                    loc: obs.loc(&ppath),
                    path: ppath,
                    peer: None,
                    speed_bps: p.link_speed_bps,
                    prop_ns: 0,
                    phy_tx_ns: s_to_ns(p.phy_tx_latency_s),
                    phy_rx_ns: s_to_ns(p.phy_rx_latency_s),
                    ts_at_phy: n.clock.timestamp_point == TimestampPoint::Phy,
                    ber: 0.0,
                    pcp_to_queue: p.queue_map(),
                    cap_b: cap,
                    frame_size_limits: p.frame_size_limits,
                    queues: Default::default(),
                    q_bytes: [0; 8],
                    queue_peaks_b: [0; 8],
                    busy: false,
                    busy_ns: 0,
                    tx_frames: 0,
                    tx_frames_q: [0; 8],
                    ids,
                    shaper: n
                        .egress_shaper
                        .filter(|_| n.bridge.is_none())
                        .map(|sh| ShaperRt {
                            rate_bps: sh.rate_bps,
                            burst_bits: sh.burst_b * 8.0,
                            tokens: sh.burst_b * 8.0,
                            at: 0,
                            wake: None,
                        }),
                });
            }
            let id_shared = n
                .bridge
                .as_ref()
                .map(|_| obs.num(format!("{path}.sharedBufferUsed"), "B", 0.0));
            let tcam_ids = n
                .bridge
                .iter()
                .flat_map(|b| b.tcam.iter())
                .map(|r| obs.num(format!("{path}.tcam[{}].hits", r.name), "1", 0.0))
                .collect();
            let tcam_counters = n
                .bridge
                .iter()
                .flat_map(|b| b.tcam.iter())
                .filter_map(|r| r.counter)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|counter| {
                    (
                        counter,
                        obs.num(format!("{path}.tcamCounters[{counter}]"), "1", 0.0),
                    )
                })
                .collect();
            nodes.push(NodeRt {
                name: n.name.clone(),
                osc: clock.clone(),
                id_true_off: obs.num(format!("{path}.clock.trueOffsetFromGm"), "s", off0 * 1e-9),
                id_adj: obs.num(format!("{path}.clock.freqAdjPpm"), "ppm", 0.0),
                id_state: obs.enumeration(
                    format!("{path}.clock.servo.servoState"),
                    &SERVO_STATES,
                    UNLOCKED,
                ),
                id_integral: obs.num(format!("{path}.clock.servo.integralPpm"), "ppm", 0.0),
                id_reasm: obs.num(format!("{path}.stack.reassemblyBytes"), "B", 0.0),
                id_reasm_drops: obs.num(format!("{path}.stack.reassemblyDrops"), "1", 0.0),
                id_shared,
                gptp: GptpRt {
                    is_gm: false,
                    member: n
                        .bridge
                        .as_ref()
                        .is_none_or(|b| b.kind == BridgeKind::TimeAware),
                    upstream: None,
                    downstream: Vec::new(),
                    pdelay: Vec::new(),
                    sync_in: None,
                    fu_in: None,
                    pending: Vec::new(),
                    rr_cum: 1.0,
                    syncs: 0,
                    id_rr: obs.num(format!("{path}.clock.rateRatio"), "1", 1.0),
                    id_meas: obs.num(format!("{path}.clock.measuredOffset"), "s", 0.0),
                    id_syncs: obs.num(format!("{path}.clock.syncCount"), "1", 0.0),
                },
                loc: obs.loc(&path),
                loc_stack: obs.loc(&format!("{path}.stack")),
                path,
                clock,
                servo: Servo {
                    spec: n.clock.servo.clone(),
                    state: UNLOCKED,
                    integral_ppm: 0.0,
                    consecutive_in_lock: 0,
                    last_sync_t: None,
                },
                rng: Rng::for_path(seed, &format!("{sys}.{}", n.name)),
                port_base,
                shared_cap: n
                    .bridge
                    .as_ref()
                    .and_then(|b| b.shared_buffer_b)
                    .map(|b| b as u64),
                bridge: n.bridge.clone(),
                l2,
                shared_used: 0,
                host: n.host.clone(),
                reasm: HashMap::new(),
                reasm_used: 0,
                max_abs_offset_after_settle: 0.0,
                offset_samples_after_settle: 0,
                tcam_ids,
                tcam_counters,
            });
        }
        for l in &spec.links {
            let pa = nodes[l.a.0].port_base + l.a.1;
            let pb = nodes[l.b.0].port_base + l.b.1;
            for (x, y, sign) in [(pa, pb, 1.0), (pb, pa, -1.0)] {
                let p = &mut ports[x];
                if p.peer.is_some() {
                    warnings.push(format!("{}: port is cabled twice; last link wins", p.path));
                }
                p.peer = Some(y);
                p.speed_bps = l.speed_bps;
                p.prop_ns = s_to_ns(l.propagation_delay_s + sign * l.delay_asymmetry_s / 2.0);
                p.ber = l.bit_error_rate;
            }
        }

        // ---- adjacency and routing ----
        let n = nodes.len();
        let mut adj: Vec<Vec<(usize, usize, usize)>> = vec![Vec::new(); n]; // (egress port, peer node, link)
        for (li, l) in spec.links.iter().enumerate() {
            let pa = nodes[l.a.0].port_base + l.a.1;
            let pb = nodes[l.b.0].port_base + l.b.1;
            adj[l.a.0].push((pa, l.b.0, li));
            adj[l.b.0].push((pb, l.a.0, li));
        }
        let is_bridge = |i: usize| spec.nodes[i].kind == NodeKind::Bridge;
        // BFS over allowed links; intermediates must be bridges.
        let bfs = |src: usize, dst: usize, allowed: Option<&[usize]>| -> Option<Vec<u32>> {
            let mut prev: Vec<Option<(usize, usize)>> = vec![None; n];
            let mut seen = vec![false; n];
            let mut q = VecDeque::from([src]);
            seen[src] = true;
            while let Some(u) = q.pop_front() {
                if u == dst {
                    break;
                }
                if u != src && !is_bridge(u) {
                    continue;
                }
                for &(port, v, li) in &adj[u] {
                    if allowed.is_some_and(|a| !a.contains(&li)) || seen[v] {
                        continue;
                    }
                    seen[v] = true;
                    prev[v] = Some((u, port));
                    q.push_back(v);
                }
            }
            if !seen[dst] {
                return None;
            }
            let mut path = Vec::new();
            let mut cur = dst;
            while cur != src {
                let (u, port) = prev[cur]?;
                path.push(port as u32);
                cur = u;
            }
            path.reverse();
            Some(path)
        };
        let mut routes: Vec<Vec<u32>> = Vec::new();
        let mut route_ix: HashMap<Vec<u32>, u32> = HashMap::new();
        let mut intern = |r: Vec<u32>| -> u32 {
            if let Some(i) = route_ix.get(&r) {
                return *i;
            }
            let i = routes.len() as u32;
            route_ix.insert(r.clone(), i);
            routes.push(r);
            i
        };

        // ---- streams ----
        let mut streams = Vec::new();
        for (spec_ix, s) in spec.streams.iter().enumerate() {
            if let Some((ip, port)) = s.udp_multicast_v4 {
                if !(224..=239).contains(&ip[0])
                    || port == 0
                    || !matches!(s.traffic.ip_version, IpVersion::Ipv4)
                    || s.broadcast
                    || s.group.as_deref().is_none_or(str::is_empty)
                {
                    return Err(format!(
                        "{sys}.{}: invalid IPv4 multicast UDP socket",
                        s.name
                    ));
                }
            }
            if let Some(mac) = s.group_mac {
                if s.group.as_deref().is_none_or(str::is_empty)
                    || s.broadcast
                    || mac[0] & 1 == 0
                    || mac == [0xff; 6]
                {
                    return Err(format!(
                        "{}.{}: invalid multicast group MAC binding",
                        sys, s.name
                    ));
                }
            }
            let path = format!("{sys}.{}", s.name);
            let r = if s.allocated_links.is_empty() {
                bfs(s.talker, s.listener, None)
            } else {
                match bfs(s.talker, s.listener, Some(&s.allocated_links)) {
                    Some(r) if r.len() == s.allocated_links.len() => Some(r),
                    other => {
                        warnings.push(format!(
                            "{path}: allocated links do not form a path {} -> {}{}; using the shortest path",
                            spec.nodes[s.talker].name,
                            spec.nodes[s.listener].name,
                            if other.is_some() { " (some allocations unused)" } else { "" }
                        ));
                        bfs(s.talker, s.listener, None)
                    }
                }
            };
            let Some(r) = r else {
                warnings.push(format!("{path}: no route; stream not simulated"));
                continue;
            };
            let groups = release_groups(&s.traffic);
            let dgram_count = groups.iter().map(|(_, d)| d.len() as u32).sum();
            let dgram_group = groups
                .iter()
                .enumerate()
                .flat_map(|(g, (_, d))| std::iter::repeat_n(g as u32, d.len()))
                .collect();
            streams.push(StreamRt {
                name: s.name.clone(),
                spec_ix,
                mcast: None,
                what: obs.what(&s.name),
                talker: s.talker,
                listener: s.listener,
                route: intern(r),
                pcp: s.traffic.pcp,
                period_local_ns: s.traffic.period_s * 1e9,
                load_multiplier: None,
                phase_local_ns: s.traffic.phase_s * 1e9,
                groups,
                dgram_count,
                dgram_group,
                ip: s.traffic.ip_version,
                mtu: s.traffic.mtu_b as u32,
                vlan: s.traffic.vlan_tagged,
                deadline_ns: s.deadline_s.map(s_to_ns),
                frames: HashMap::new(),
                released: 0,
                released_counted: 0,
                delivered: 0,
                lost: 0,
                deadline_misses: 0,
                latencies_ns: Vec::new(),
                max_latency_ns: None,
                max_span_ns: 0,
                id_released: obs.num(format!("{path}.framesReleased"), "1", 0.0),
                id_delivered: obs.num(format!("{path}.framesDelivered"), "1", 0.0),
                id_lost: obs.num(format!("{path}.framesLost"), "1", 0.0),
                id_misses: obs.num(format!("{path}.deadlineMisses"), "1", 0.0),
                id_latency: obs.num(format!("{path}.lastLatency"), "s", 0.0),
            });
        }

        // ---- gPTP tree ----
        let gm = spec.gptp.grandmaster;
        let timing = timing_tree::TimingTree::from_model(&spec, &nodes, &ports)?;
        let base_pdelay_interval = s_to_ns(2f64.powi(spec.gptp.log_pdelay_req_interval)).max(1);
        let mut id_gm_seq = None;
        if let Some(g) = gm {
            nodes[g].gptp.is_gm = true;
            nodes[g].servo.state = LOCKED; // the reference itself
            let id = nodes[g].id_state;
            obs.set(0, id, LOCKED as f64);
            id_gm_seq = Some(obs.num(format!("{}.clock.syncSequence", nodes[g].path), "1", 0.0));
            let gptp_capable = |i: usize| match &spec.nodes[i].bridge {
                Some(b) => b.kind == BridgeKind::TimeAware,
                None => true,
            };
            // BFS tree from the GM (through bridges only).
            let mut parent: Vec<Option<(usize, usize)>> = vec![None; n]; // (parent node, egress port parent->child)
            let mut seen = vec![false; n];
            let mut q = VecDeque::from([g]);
            seen[g] = true;
            let mut order = Vec::new();
            while let Some(u) = q.pop_front() {
                order.push(u);
                if u != g && !is_bridge(u) {
                    continue;
                }
                for &(port, v, link) in &adj[u] {
                    if !seen[v] && timing.as_ref().is_none_or(|tree| tree.is_master(link, u)) {
                        seen[v] = true;
                        parent[v] = Some((u, port));
                        q.push_back(v);
                    }
                }
            }
            if let Some(timing) = &timing {
                timing.check_reachable(&spec, &seen)?;
                for (i, node) in nodes.iter_mut().enumerate() {
                    node.gptp.member = seen[i];
                }
            }
            for (i, node) in spec.nodes.iter().enumerate() {
                if !seen[i] {
                    warnings.push(format!(
                        "{sys}.{}: not reachable from the grandmaster; free-running",
                        node.name
                    ));
                }
            }
            for &x in order.iter().filter(|&&x| x != g && gptp_capable(x)) {
                // Walk up to the first gPTP-capable ancestor, collecting egress ports downwards.
                let mut down_ports = Vec::new();
                let mut cur = x;
                let up = loop {
                    let Some((p, port)) = parent[cur] else {
                        break None;
                    };
                    down_ports.push(port as u32);
                    if gptp_capable(p) {
                        break Some(p);
                    }
                    cur = p;
                };
                let Some(u) = up else { continue };
                down_ports.reverse(); // u -> x
                                      // x -> u: the reverse ports (peer of each down port), in reverse order.
                let up_ports: Vec<u32> = down_ports
                    .iter()
                    .rev()
                    .map(|p| ports[*p as usize].peer.unwrap() as u32)
                    .collect();
                let first_up = up_ports[0] as usize;
                let r_down = intern(down_ports);
                let r_up = intern(up_ports);
                nodes[x].gptp.upstream = Some((u, r_up, r_down));
                nodes[u].gptp.downstream.push((x, r_down));
                nodes[u].gptp.pending.push(None);
                let first_down = ports[first_up].peer.unwrap();
                let st = spec.gptp.as_capable_static;
                let pd = PdelayRt::new(
                    &mut obs,
                    &format!("{}.{}", nodes[x].path, ports[first_up].name),
                    u,
                    r_up,
                    first_up,
                    st,
                    timing.as_ref().map_or(base_pdelay_interval, |t| {
                        t.pdelay(first_up, base_pdelay_interval)
                    }),
                );
                nodes[x].gptp.pdelay.push(pd);
                let pd = PdelayRt::new(
                    &mut obs,
                    &format!("{}.{}", nodes[u].path, ports[first_down].name),
                    x,
                    r_down,
                    first_down,
                    st,
                    timing.as_ref().map_or(base_pdelay_interval, |t| {
                        t.pdelay(first_down, base_pdelay_interval)
                    }),
                );
                nodes[u].gptp.pdelay.push(pd);
            }
        } else {
            warnings.push(format!(
                "{sys}: no grandmaster (set `ref :>> grandmaster` or isGrandmasterCapable); clocks free-run"
            ));
        }

        let sample_ns = s_to_ns(spec.sim.trace_sample_interval_s).max(1_000);
        let ptp_what = Ptp::NAMES.map(|n| obs.what(n));
        let copies = nodes
            .iter()
            .any(|n| n.l2.is_some())
            .then(copies::CopyTracker::default);
        let mut sim = NetSim {
            ptp_what,
            capture: None,
            mcast: Vec::new(),
            mdb: Vec::new(),
            copies,
            sync_interval_ns: s_to_ns(2f64.powi(spec.gptp.log_sync_interval)),
            duration_ns: s_to_ns(spec.sim.duration_s),
            sample_ns,
            spec,
            obs,
            nodes,
            ports,
            streams,
            routes,
            gm,
            sync_seq: 0,
            id_gm_seq,
            settle_ns,
            events_handled: 0,
            warnings,
            queue: None,
            now_ns: 0,
            window_depth: 0,
            ptp_vals: Vec::new(),
        };
        sim.window_depth = sim
            .spec
            .nodes
            .iter()
            .filter_map(|n| n.bridge.as_ref().map(|b| b.parser_depth_b as usize))
            .max()
            .unwrap_or(crate::net::packet::DEFAULT_WINDOW);
        sim.build_multicast();
        Ok(sim)
    }

    /// Route of a stream as SysML port paths (for reports).
    fn route_paths(&self, r: u32) -> Vec<String> {
        self.routes[r as usize]
            .iter()
            .map(|p| self.ports[*p as usize].path.clone())
            .collect()
    }

    fn ptp_val(&mut self, v: [f64; 3]) -> u32 {
        self.ptp_vals.push(v);
        (self.ptp_vals.len() - 1) as u32
    }

    fn gm_time(&self, t: u64) -> f64 {
        match self.gm {
            Some(g) => self.nodes[g].clock.read(t),
            None => t as f64,
        }
    }

    // ---- run ----

    pub fn run(&mut self) -> RunSummary {
        self.advance_to(self.duration_ns);
        self.summary()
    }

    /// True time (s) the run has reached.
    pub fn now_s(&self) -> f64 {
        self.now_ns as f64 * 1e-9
    }

    /// End of the run (s): `sim.duration`.
    pub fn duration_s(&self) -> f64 {
        self.duration_ns as f64 * 1e-9
    }

    /// Handle every event up to and including true time `t_ns` (at most the run's duration),
    /// starting the run first if needed. Running in pieces gives the same run as one call.
    pub fn advance_to(&mut self, t_ns: u64) {
        let end = t_ns.min(self.duration_ns);
        let mut q = match self.queue.take() {
            Some(q) => q,
            None => self.initial_events(),
        };
        while q.peek_time().is_some_and(|t| t.0 <= end) {
            let (t, ev) = q.pop().expect("peeked");
            self.events_handled += 1;
            self.now_ns = t.0;
            self.handle(t.0, ev, &mut q);
        }
        self.now_ns = self.now_ns.max(end);
        self.queue = Some(q);
    }

    /// Finish the run (to `sim.duration`) and summarize it.
    pub fn finish(&mut self) -> RunSummary {
        self.run()
    }

    fn initial_events(&mut self) -> EventQueue<Ev> {
        let mut q: EventQueue<Ev> = EventQueue::new();
        // Talkers: first frame at the first local release time >= 0.
        for (si, s) in self.streams.iter().enumerate() {
            if matches!(s.mcast, Some((_, false))) {
                continue; // released by its multicast group's first stream
            }
            let c = &self.nodes[s.talker].clock;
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
        if self.gm.is_some() {
            q.schedule(SimTimeNs(0), Ev::SyncTimer);
            for i in 0..self.nodes.len() {
                for ix in 0..self.nodes[i].gptp.pdelay.len() {
                    // Each port's first request at a deterministic point of the first interval,
                    // drawn from (seed, port path).
                    let port = &self.ports[self.nodes[i].gptp.pdelay[ix].port];
                    let mut rng =
                        Rng::for_path(self.spec.sim.seed, &format!("{}.pdelay", port.path));
                    let off = rng.next_u64() % self.nodes[i].gptp.pdelay[ix].interval_ns;
                    let (node, ix) = (i as u32, ix as u32);
                    q.schedule(SimTimeNs(off), Ev::PdelayTimer { node, ix });
                }
                if self.nodes[i].gptp.upstream.is_some() {
                    q.schedule(
                        SimTimeNs(self.sync_interval_ns),
                        Ev::SyncWatch { node: i as u32 },
                    );
                }
            }
        }
        q.schedule(SimTimeNs(0), Ev::Sample);
        q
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
            Ev::TxDone { port } => {
                let p = &mut self.ports[port as usize];
                p.busy = false;
                self.obs.set(now, p.id_busy, 0.0);
                self.start_tx(now, port as usize, q);
            }
            Ev::ShaperReady { port } => {
                let p = &mut self.ports[port as usize];
                if let Some(sh) = p.shaper.as_mut() {
                    if sh.wake == Some(now) {
                        sh.wake = None;
                    }
                }
                if !p.busy {
                    self.start_tx(now, port as usize, q);
                }
            }
            Ev::Rx {
                port,
                frame,
                rx_start,
            } => self.on_rx(now, port as usize, frame, rx_start, q),
            Ev::Enqueue { port, frame } => self.enqueue(now, port as usize, frame, q),
            Ev::SyncTimer => self.on_sync_timer(now, q),
            Ev::PdelayTimer { node, ix } => {
                self.on_pdelay_timer(now, node as usize, ix as usize, q)
            }
            Ev::SyncWatch { node } => self.on_sync_watch(now, node as usize, q),
            Ev::Sample => self.on_sample(now, q),
            Ev::ReasmTimeout { node, key } => self.on_reasm_timeout(now, node as usize, key),
        }
    }

    // ---- traffic ----

    /// Start tracking frame `k` of stream `si` (released now).
    fn track_frame(&mut self, now: u64, si: usize, k: u32) {
        let counted = now >= self.obs.stats_from_ns;
        let s = &mut self.streams[si];
        s.released += 1;
        if counted {
            s.released_counted += 1;
        }
        s.frames.insert(
            k,
            FrameTrack {
                release_t: now,
                remaining: s.dgram_count,
                lost: false,
                group_release: vec![u64::MAX; s.groups.len()],
                max_dgram_lat: 0,
            },
        );
        let (id, v) = (s.id_released, s.released as f64);
        self.obs.set(now, id, v);
    }

    fn on_frame_release(&mut self, now: u64, si: u32, k: u32, q: &mut EventQueue<Ev>) {
        for m in self.members(si as usize) {
            self.track_frame(now, m, k);
        }
        let s = &self.streams[si as usize];
        let clock = self.nodes[s.talker].clock.clone();
        let (base, scale) = if let Some(load) = s.load_multiplier {
            (clock.read(now), load.recip())
        } else {
            (s.phase_local_ns + k as f64 * s.period_local_ns, 1.0)
        };
        for (g, (off, _)) in s.groups.iter().enumerate() {
            let t = if *off == 0.0 {
                now
            } else {
                clock.true_at(base + off * scale).max(now)
            };
            q.schedule(
                SimTimeNs(t),
                Ev::GroupRelease {
                    stream: si,
                    k,
                    group: g as u32,
                    release_t: now,
                },
            );
        }
        let next = clock.true_at(base + s.period_local_ns * scale).max(now + 1);
        q.schedule(
            SimTimeNs(next),
            Ev::FrameRelease {
                stream: si,
                k: k + 1,
            },
        );
    }

    fn on_group_release(
        &mut self,
        now: u64,
        si: u32,
        k: u32,
        g: u32,
        _release_t: u64,
        q: &mut EventQueue<Ev>,
    ) {
        for m in self.members(si as usize) {
            if let Some(tr) = self.streams[m].frames.get_mut(&k) {
                tr.group_release[g as usize] = now;
            }
        }
        let s = &self.streams[si as usize];
        let (mcast, first_ports) = match s.mcast {
            Some((gi, _)) => (gi + 1, self.mcast[gi as usize].first_ports.clone()),
            None => (0, vec![self.routes[s.route as usize][0]]),
        };
        let (ip, mtu, vlan, pcp, route) = (s.ip, s.mtu, s.vlan, s.pcp, s.route);
        let dg_base: u32 = s.groups[..g as usize]
            .iter()
            .map(|(_, d)| d.len() as u32)
            .sum();
        let dgrams = s.groups[g as usize].1.clone();
        let release_stamp = s
            .load_multiplier
            .is_some()
            .then(|| self.utc_release_ns(self.nodes[s.talker].clock.read(now)));
        let tx_delay = {
            let node = &mut self.nodes[s.talker];
            s_to_ns(node.rng.sample(&node.host.tx_processing))
        };
        for (j, payload) in dgrams.into_iter().enumerate() {
            let frags = fragment_sizes(payload, ip, mtu, vlan);
            let nf = frags.len() as u16;
            let dgram = dg_base + j as u32;
            let (mut d, eth) = self.datagram(si as usize, k, dgram, payload, mcast, pcp);
            if let Some(stamp) = release_stamp {
                d.release_ns = stamp;
            }
            // One UDP checksum per datagram, from the fill's cached sums.
            let csum = crate::net::packet::udp_checksum(&d);
            for (fi, bytes) in frags.into_iter().enumerate() {
                let mut frame = Frame {
                    queue_override: None,
                    switch_hops: None,
                    switch_path: None,
                    mirrored: false,
                    bytes,
                    pkt: None,
                    pcp,
                    route,
                    hop: 0,
                    mcast,
                    payload: Payload::Data {
                        stream: si,
                        frame: k,
                        dgram: dg_base + j as u32,
                        frag: fi as u16,
                        nfrags: nf,
                    },
                };
                let wire_len = (bytes as usize).saturating_sub(4);
                let pkt = Packet::data_with_checksum(
                    eth.clone(),
                    &d,
                    mtu,
                    fi,
                    wire_len,
                    self.window_depth,
                    csum,
                );
                frame.pkt = Some(Arc::new(pkt));
                if let Some(copies) = &mut self.copies {
                    copies.start(&frame, first_ports.len());
                }
                for &port in &first_ports {
                    let frame = frame.clone();
                    if tx_delay == 0 {
                        self.enqueue(now, port as usize, frame, q);
                    } else {
                        q.schedule(SimTimeNs(now + tx_delay), Ev::Enqueue { port, frame });
                    }
                }
            }
        }
    }

    fn frame_label(&self, f: &Frame) -> (WhatId, u32, u32, u16) {
        match f.payload {
            Payload::Data {
                stream,
                frame,
                dgram,
                frag,
                ..
            } => (self.streams[stream as usize].what, frame, dgram, frag),
            Payload::Ptp { msg, .. } => (self.ptp_what[msg.idx()], msg.seq(), 0, 0),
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

    /// A data frame dropped on its way out of `port`: its frame is lost for its stream, or, for
    /// a multicast copy, for every listener below that port.
    fn mark_lost(&mut self, now: u64, f: &Frame, port: usize) {
        if self.copies.is_some() {
            self.settle_copy(now, f, None);
            return;
        }
        if let Payload::Data { stream, frame, .. } = f.payload {
            if f.mcast == 0 {
                self.lose_frame(now, stream as usize, frame);
            } else {
                for m in self.mcast[f.mcast as usize - 1].below(port as u32) {
                    self.lose_frame(now, m as usize, frame);
                }
            }
        }
    }

    fn lose_frame(&mut self, now: u64, si: usize, k: u32) {
        let s = &mut self.streams[si];
        if let Some(tr) = s.frames.get_mut(&k) {
            if !tr.lost {
                tr.lost = true;
                if tr.release_t >= self.obs.stats_from_ns {
                    s.lost += 1;
                }
                let (id, v) = (s.id_lost, s.lost as f64);
                self.obs.set(now, id, v);
            }
        }
    }

    // ---- ports ----

    fn enqueue(&mut self, now: u64, port: usize, frame: Frame, q: &mut EventQueue<Ev>) {
        let p = &self.ports[port];
        let qi = frame
            .queue_override
            .unwrap_or(p.pcp_to_queue[frame.pcp as usize & 7]) as usize;
        let node = p.node;
        if p.frame_size_limits
            .is_some_and(|limits| frame.bytes > limits.tx)
        {
            self.log(
                now,
                EventKind::Drop,
                p.loc,
                &frame,
                qi as u8,
                0.0,
                Note::EgressFrameTooLarge,
            );
            self.mark_lost(now, &frame, port);
            return;
        }
        let over_queue = p.cap_b[qi].is_some_and(|c| p.q_bytes[qi] + frame.bytes as u64 > c);
        let over_shared = self.nodes[node]
            .shared_cap
            .is_some_and(|c| self.nodes[node].shared_used + frame.bytes as u64 > c);
        if over_queue || over_shared {
            let id = self.ports[port].ids[qi].drops;
            self.obs.add(now, id, 1.0);
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Drop,
                at,
                &frame,
                qi as u8,
                0.0,
                if over_queue {
                    Note::QueueFull
                } else {
                    Note::SharedBufferFull
                },
            );
            self.mark_lost(now, &frame, port);
            return;
        }
        let fbytes = frame.bytes as u64;
        let logged = self.obs.full().then(|| frame.clone());
        let p = &mut self.ports[port];
        p.queues[qi].push_back(frame);
        p.q_bytes[qi] += fbytes;
        let (occ, cnt, qb, ql) = (
            p.ids[qi].occupancy,
            p.ids[qi].frames,
            p.q_bytes[qi] as f64,
            p.queues[qi].len() as f64,
        );
        self.obs.set(now, occ, qb);
        self.obs.set(now, cnt, ql);
        if self.nodes[node].bridge.is_some() {
            let n = &mut self.nodes[node];
            n.shared_used += fbytes;
            if let Some(id) = n.id_shared {
                let v = n.shared_used as f64;
                self.obs.set(now, id, v);
            }
        }
        if let Some(frame) = logged {
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Enqueue,
                at,
                &frame,
                qi as u8,
                0.0,
                Note::None,
            );
        }
        if !self.ports[port].busy {
            self.start_tx(now, port, q);
        }
        // Count frames that waited in the queue, excluding immediate transmission.
        let p = &mut self.ports[port];
        p.queue_peaks_b[qi] = p.queue_peaks_b[qi].max(p.q_bytes[qi]);
    }

    /// Strict priority; on a shaped NIC a data frame also waits until the bucket holds its bytes.
    fn pick_queue(&mut self, now: u64, port: usize, q: &mut EventQueue<Ev>) -> Option<usize> {
        let p = &mut self.ports[port];
        let Some(sh) = p.shaper.as_mut() else {
            return (0..8).rev().find(|&i| !p.queues[i].is_empty());
        };
        sh.refill(now);
        let mut wait: Option<u64> = None;
        for i in (0..8).rev() {
            let Some(f) = p.queues[i].front() else {
                continue;
            };
            if matches!(f.payload, Payload::Ptp { .. }) {
                return Some(i);
            }
            let need = sh.need(f.bytes);
            if sh.tokens >= need - 1e-6 {
                sh.tokens -= need;
                return Some(i);
            }
            let dt = ((need - sh.tokens) / sh.rate_bps * 1e9).ceil().max(1.0) as u64;
            wait = Some(wait.map_or(dt, |w| w.min(dt)));
        }
        let t = now + wait?;
        if sh.wake.is_none_or(|w| w < now || w > t) {
            sh.wake = Some(t);
            q.schedule(SimTimeNs(t), Ev::ShaperReady { port: port as u32 });
        }
        None
    }

    fn start_tx(&mut self, now: u64, port: usize, q: &mut EventQueue<Ev>) {
        let Some(qi) = self.pick_queue(now, port, q) else {
            return;
        };
        let p = &mut self.ports[port];
        let frame = p.queues[qi].pop_front().unwrap();
        p.q_bytes[qi] -= frame.bytes as u64;
        p.busy = true;
        p.tx_frames += 1;
        p.tx_frames_q[qi] += 1;
        let bit_ns = 1e9 / p.speed_bps;
        let wire_ns = ((frame.bytes as f64 + 20.0) * 8.0 * bit_ns).ceil() as u64;
        let sfd_ns = (8.0 * 8.0 * bit_ns).round() as u64;
        let end_ns = ((frame.bytes as f64 + 8.0) * 8.0 * bit_ns).ceil() as u64;
        p.busy_ns += wire_ns;
        let (occ, cnt, qb, ql, idb) = (
            p.ids[qi].occupancy,
            p.ids[qi].frames,
            p.q_bytes[qi] as f64,
            p.queues[qi].len() as f64,
            p.id_busy,
        );
        let (node, peer, prop, ber) = (p.node, p.peer, p.prop_ns, p.ber);
        // The frame reaches the wire after the PHY; a `phy` timestamp is taken there.
        let (phy_tx, wire_t) = (p.phy_tx_ns, now + sfd_ns + p.phy_tx_ns);
        let ts_t = if p.ts_at_phy { wire_t } else { now + sfd_ns };
        self.obs.set(now, occ, qb);
        self.obs.set(now, cnt, ql);
        self.obs.set(now, idb, 1.0);
        if self.nodes[node].bridge.is_some() {
            let n = &mut self.nodes[node];
            n.shared_used -= frame.bytes as u64;
            if let Some(id) = n.id_shared {
                let v = n.shared_used as f64;
                self.obs.set(now, id, v);
            }
        }
        q.schedule(SimTimeNs(now + wire_ns), Ev::TxDone { port: port as u32 });
        self.capture_frame(now, wire_t, port, &frame, Direction::Egress);

        // gPTP egress timestamp (at the SFD) and the follow-up messages it triggers.
        if let Payload::Ptp { msg, from, to } = frame.payload {
            if from as usize == node && msg.is_event() {
                let ts = {
                    let n = &mut self.nodes[node];
                    n.osc.timestamp(ts_t, &mut n.rng)
                };
                let at = self.ports[port].loc;
                self.log(now, EventKind::PtpTx, at, &frame, qi as u8, ts, Note::None);
                self.on_ptp_egress(now, node, to as usize, msg, ts, q);
            }
        }
        if self.obs.full() {
            let at = self.ports[port].loc;
            self.log(
                now,
                EventKind::Transmit,
                at,
                &frame,
                qi as u8,
                0.0,
                Note::None,
            );
        }

        let Some(peer) = peer else {
            if self.copies.is_some() {
                self.settle_copy(now, &frame, None);
            }
            return; // unconnected port: the frame leaves the model
        };
        if ber > 0.0 {
            let p_err = 1.0 - (1.0 - ber).powf(frame.bytes as f64 * 8.0);
            if self.nodes[node].rng.unit() < p_err {
                let id = self.ports[port].id_link_drops;
                self.obs.add(now, id, 1.0);
                let at = self.ports[port].loc;
                self.log(
                    now,
                    EventKind::Drop,
                    at,
                    &frame,
                    qi as u8,
                    0.0,
                    Note::BitError,
                );
                self.mark_lost(now, &frame, port);
                return;
            }
        }
        // Wire, then the receiver's PHY: `rx_start` is when the frame starts at its MAC.
        let after = phy_tx + prop + self.ports[peer].phy_rx_ns;
        q.schedule(
            SimTimeNs(now + end_ns + after),
            Ev::Rx {
                port: peer as u32,
                frame,
                rx_start: now + sfd_ns + after,
            },
        );
    }

    fn on_rx(
        &mut self,
        now: u64,
        port: usize,
        mut frame: Frame,
        rx_start: u64,
        q: &mut EventQueue<Ev>,
    ) {
        // At the wire, before this port's PHY.
        let wire_t = rx_start - self.ports[port].phy_rx_ns;
        self.capture_frame(now, wire_t, port, &frame, Direction::Ingress);
        if self.ports[port].frame_size_limits.is_some_and(|limits| {
            let tagged = frame.pkt.as_ref().is_some_and(|pkt| pkt.vlan().is_some());
            let limit = if tagged {
                limits.rx_tagged
            } else {
                limits.rx_untagged
            };
            frame.bytes > limit
        }) {
            self.log(
                now,
                EventKind::Drop,
                self.ports[port].loc,
                &frame,
                0,
                0.0,
                Note::IngressFrameTooLarge,
            );
            if let Some(peer) = self.ports[port].peer {
                self.mark_lost(now, &frame, peer);
            }
            return;
        }
        let received_bytes = frame.bytes;
        frame.queue_override = None;
        let node = self.ports[port].node;
        let envelope_key = match self.nodes[node].l2.as_ref() {
            Some(l2) => match l2.decode_mirror(port, &mut frame) {
                Ok(key) => key,
                Err(()) => {
                    self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
                    return;
                }
            },
            None => None,
        };
        if envelope_key.is_none() {
            if let (Some(l2), Some(packet)) = (&self.nodes[node].l2, frame.pkt.as_deref()) {
                frame.queue_override = l2.ingress_queue(port, packet);
            }
        }
        let hit = self.classifier_hit(port, &frame, envelope_key.as_deref());
        let Ok(original) = self.rewrite_ingress_vlan(node, &mut frame, hit) else {
            self.switch_discard(now, port, &frame, Note::TcamForwardingDrop);
            return;
        };
        let admission = match (&self.nodes[node].l2, frame.pkt.as_deref()) {
            (Some(l2), Some(packet)) => match l2.admit(port, packet) {
                Some(vlan) => Some(vlan),
                None => {
                    self.switch_discard(now, port, &frame, Note::VlanAdmissionDrop);
                    return;
                }
            },
            _ => None,
        };
        if frame.mirrored && self.nodes[node].bridge.is_none() {
            self.log(
                now,
                EventKind::MirrorReceive,
                self.ports[port].loc,
                &frame,
                0,
                0.0,
                Note::None,
            );
            return;
        }
        let decision = self.classify(now, port, &mut frame, hit);
        let egress = match (admission, decision) {
            (_, classify::Ingress::Drop) => return,
            (Some(vlan), decision) => {
                self.l2_forward(
                    now,
                    port,
                    l2::L2Ingress {
                        vlan,
                        received_bytes,
                        original,
                    },
                    decision,
                    frame,
                    q,
                );
                return;
            }
            (None, classify::Ingress::Forward { port, .. }) => Some(port),
            (None, classify::Ingress::Continue) => None,
            (None, classify::Ingress::Vector { .. }) => unreachable!("validated L2 vector"),
        };
        if let Some(egress) = egress {
            frame.switch_hops = Some(frame.switch_hops.unwrap_or(MAX_SWITCH_HOPS) - 1);
            self.bridge_egress(now, egress, frame, q);
            return;
        }
        if frame.mcast != 0 {
            return self.on_mcast_rx(now, port, frame, q);
        }
        let route = &self.routes[frame.route as usize];
        if frame.switch_hops.is_none() && (frame.hop as usize) + 1 < route.len() {
            // Forward (bridges only).
            let next = route[frame.hop as usize + 1];
            frame.hop += 1;
            self.bridge_egress(now, next as usize, frame, q);
            return;
        }
        match frame.payload {
            Payload::Ptp { msg, from, to } => {
                let (ts, clk_ts) = if msg.is_event() {
                    let ts_t = if self.ports[port].ts_at_phy {
                        wire_t
                    } else {
                        rx_start
                    };
                    let n = &mut self.nodes[node];
                    capture(&n.osc, &n.clock, ts_t, &mut n.rng)
                } else {
                    (0.0, 0.0)
                };
                if self.obs.full() {
                    let at = self.nodes[node].loc;
                    self.log(now, EventKind::PtpRx, at, &frame, 0, ts, Note::None);
                }
                debug_assert_eq!(to as usize, node);
                self.on_ptp_rx(now, node, from as usize, msg, ts, clk_ts, q);
            }
            Payload::Data {
                stream,
                frame: k,
                dgram,
                nfrags,
                ..
            } => {
                if frame.switch_hops.is_some() && self.streams[stream as usize].listener != node {
                    self.switch_discard(now, port, &frame, Note::UnexpectedListener);
                } else if self.settle_copy(now, &frame, Some(stream as usize)) {
                    self.on_data_rx(now, node, stream, k, dgram, nfrags, &frame, q);
                }
            }
        }
    }

    fn bridge_egress(&mut self, now: u64, port: usize, frame: Frame, q: &mut EventQueue<Ev>) {
        let n = &mut self.nodes[self.ports[port].node];
        let latency = n
            .bridge
            .as_ref()
            .map_or(0, |b| s_to_ns(n.rng.sample(&b.fabric_latency)));
        if latency == 0 {
            self.enqueue(now, port, frame, q);
        } else {
            q.schedule(
                SimTimeNs(now + latency),
                Ev::Enqueue {
                    port: port as u32,
                    frame,
                },
            );
        }
    }

    // ---- listeners ----

    #[allow(clippy::too_many_arguments)]
    fn on_data_rx(
        &mut self,
        now: u64,
        node: usize,
        si: u32,
        k: u32,
        d: u32,
        nfrags: u16,
        frame: &Frame,
        q: &mut EventQueue<Ev>,
    ) {
        if nfrags > 1 {
            let key = (si, k, d);
            let n = &mut self.nodes[node];
            let cap = n.host.reassembly_buffer_b as u64;
            let timeout = s_to_ns(n.host.reassembly_timeout_s);
            let fresh = !n.reasm.contains_key(&key);
            if n.reasm_used + frame.bytes as u64 > cap {
                let id = n.id_reasm_drops;
                if let Some(r) = n.reasm.get_mut(&key) {
                    r.dead = true;
                }
                self.obs.add(now, id, 1.0);
                let at = self.nodes[node].loc_stack;
                self.log(
                    now,
                    EventKind::Drop,
                    at,
                    frame,
                    0,
                    0.0,
                    Note::ReassemblyBufferFull,
                );
                self.lose_frame(now, si as usize, k);
                return;
            }
            let r = n.reasm.entry(key).or_insert(Reasm {
                got: 0,
                n: nfrags,
                bytes: 0,
                dead: false,
            });
            r.got += 1;
            r.bytes += frame.bytes as u64;
            n.reasm_used += frame.bytes as u64;
            let complete = r.got == r.n;
            let dead = r.dead;
            if complete {
                let b = r.bytes;
                n.reasm.remove(&key);
                n.reasm_used -= b;
            }
            let (id, v) = (n.id_reasm, n.reasm_used as f64);
            self.obs.set(now, id, v);
            if fresh && !complete {
                q.schedule(
                    SimTimeNs(now + timeout),
                    Ev::ReasmTimeout {
                        node: node as u32,
                        key,
                    },
                );
            }
            if !complete || dead {
                return;
            }
        }
        // Datagram delivered: to the application after the listener's receive path
        // (`stack.rxProcessing`), which counts in its latency.
        let done = {
            let n = &mut self.nodes[node];
            now + s_to_ns(n.rng.sample(&n.host.rx_processing))
        };
        let s = &mut self.streams[si as usize];
        let g = s.dgram_group.get(d as usize).copied().unwrap_or(0) as usize;
        let Some(tr) = s.frames.get_mut(&k) else {
            return;
        };
        tr.remaining = tr.remaining.saturating_sub(1);
        if let Some(&rel) = tr.group_release.get(g) {
            if rel != u64::MAX {
                tr.max_dgram_lat = tr.max_dgram_lat.max(done.saturating_sub(rel));
            }
        }
        if self.obs.full() {
            let at = self.nodes[node].loc_stack;
            self.log(now, EventKind::Deliver, at, frame, 0, 0.0, Note::Datagram);
        }
        let s = &mut self.streams[si as usize];
        let tr = s.frames.get(&k).unwrap();
        if tr.remaining > 0 {
            return;
        }
        let tr = s.frames.remove(&k).unwrap();
        if tr.lost {
            return;
        }
        let lat = tr.max_dgram_lat;
        let counted = tr.release_t >= self.obs.stats_from_ns;
        if counted {
            s.delivered += 1;
            s.latencies_ns.push(lat);
            s.max_latency_ns = s.max_latency_ns.max(Some(lat));
            s.max_span_ns = s.max_span_ns.max(done - tr.release_t);
            if s.deadline_ns.is_some_and(|dl| lat > dl) {
                s.deadline_misses += 1;
            }
        }
        let ids = (s.id_delivered, s.id_latency, s.id_misses);
        let vals = (
            s.delivered as f64,
            lat as f64 * 1e-9,
            s.deadline_misses as f64,
        );
        self.obs.set(now, ids.0, vals.0);
        self.obs.set(now, ids.1, vals.1);
        self.obs.set(now, ids.2, vals.2);
        if self.obs.full() {
            let at = self.nodes[node].loc_stack;
            let span = done - tr.release_t;
            self.log_timed(
                now,
                EventKind::FrameDone,
                at,
                frame,
                0,
                0.0,
                Note::FrameDone,
                lat,
                span,
            );
        }
    }

    fn on_reasm_timeout(&mut self, now: u64, node: usize, key: (u32, u32, u32)) {
        let n = &mut self.nodes[node];
        if let Some(r) = n.reasm.remove(&key) {
            n.reasm_used -= r.bytes;
            let (id, v, idd) = (n.id_reasm, n.reasm_used as f64, n.id_reasm_drops);
            self.obs.set(now, id, v);
            self.obs.add(now, idd, 1.0);
            self.lose_frame(now, key.0 as usize, key.1);
        }
    }

    // ---- gPTP ----

    fn send_ptp(
        &mut self,
        now: u64,
        from: usize,
        to: usize,
        route: u32,
        msg: Ptp,
        q: &mut EventQueue<Ev>,
    ) {
        let bytes = match msg {
            Ptp::Sync { .. } => SYNC_B,
            Ptp::FollowUp { .. } => FOLLOW_UP_B,
            _ => PDELAY_B,
        };
        let first = self.routes[route as usize][0] as usize;
        let tag_bytes = if self.spec.nodes[from].ports[self.local_port(first)]
            .gptp_vlan
            .is_some()
        {
            4
        } else {
            0
        };
        let frame = Frame {
            queue_override: None,
            switch_hops: None,
            switch_path: None,
            mirrored: false,
            pkt: None,
            bytes: (bytes + tag_bytes).max(64),
            pcp: self.spec.gptp.ptp_pcp,
            route,
            hop: 0,
            mcast: 0,
            payload: Payload::Ptp {
                msg,
                from: from as u32,
                to: to as u32,
            },
        };
        self.enqueue(now, first, frame, q);
    }

    fn on_sync_timer(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        let g = self.gm.unwrap();
        self.sync_seq = self.sync_seq.wrapping_add(1);
        if let Some(id) = self.id_gm_seq {
            self.obs.set(now, id, self.sync_seq as f64);
        }
        let down = self.nodes[g].gptp.downstream.clone();
        for (d, r) in down {
            if self.nodes[g].gptp.down_as_capable(d) {
                self.send_ptp(now, g, d, r, Ptp::Sync { seq: self.sync_seq }, q);
            }
        }
        let c = &self.nodes[g].clock;
        let next = c
            .true_at(c.read(now) + self.sync_interval_ns as f64)
            .max(now + 1);
        q.schedule(SimTimeNs(next), Ev::SyncTimer);
    }

    /// An event message left `node` towards `to` with egress timestamp `ts`.
    fn on_ptp_egress(
        &mut self,
        now: u64,
        node: usize,
        to: usize,
        msg: Ptp,
        ts: f64,
        q: &mut EventQueue<Ev>,
    ) {
        match msg {
            Ptp::Sync { seq } => {
                let gp = &mut self.nodes[node].gptp;
                let Some(di) = gp.downstream.iter().position(|(d, _)| *d == to) else {
                    return;
                };
                if gp.is_gm {
                    let r = gp.downstream[di].1;
                    let fu = Ptp::FollowUp {
                        seq,
                        v: self.ptp_val([ts, 0.0, 1.0]),
                    };
                    self.send_ptp(now, node, to, r, fu, q);
                } else {
                    gp.pending[di] = Some((seq, ts));
                    self.try_relay_follow_up(now, node, q);
                }
            }
            Ptp::PdelayReq { seq } => {
                let gp = &mut self.nodes[node].gptp;
                if let Some(pd) = gp.pd_ix(to).map(|i| &mut gp.pdelay[i]) {
                    if pd.seq == seq {
                        pd.t1 = Some(ts);
                    }
                }
            }
            Ptp::PdelayResp { seq, .. } => {
                // Two-step responder: t3 goes out in the Resp_Follow_Up.
                let gp = &self.nodes[node].gptp;
                if let Some(r) = gp.pd_ix(to).map(|i| gp.pdelay[i].r_out) {
                    let v = self.ptp_val([ts, 0.0, 0.0]);
                    self.send_ptp(now, node, to, r, Ptp::PdelayRespFu { seq, v }, q);
                }
            }
            _ => {}
        }
    }

    fn try_relay_follow_up(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let gp = &self.nodes[node].gptp;
        let (Some((sseq, t_in, _)), Some((fseq, origin, corr, rr))) = (gp.sync_in, gp.fu_in) else {
            return;
        };
        if sseq != fseq {
            return;
        }
        let (mld, nrr) = gp.up_pd().map(|p| (p.mld_ns, p.nrr)).unwrap_or((0.0, 1.0));
        let rr_cum = rr * nrr;
        let mut out = Vec::new();
        let gp = &mut self.nodes[node].gptp;
        for (i, pend) in gp.pending.iter_mut().enumerate() {
            if let Some((seq, t_eg)) = *pend {
                if seq == fseq {
                    // 802.1AS 11.2.14.2.1: upstreamTxTime = ingress - neighborPropDelay /
                    // neighborRateRatio (the link delay is measured in the neighbor's time base).
                    let c = corr + rr_cum * (mld / nrr + (t_eg - t_in));
                    out.push((gp.downstream[i], c));
                    *pend = None;
                }
            }
        }
        for ((d, r), c) in out {
            let fu = Ptp::FollowUp {
                seq: fseq,
                v: self.ptp_val([origin, c, rr_cum]),
            };
            self.send_ptp(now, node, d, r, fu, q);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_ptp_rx(
        &mut self,
        now: u64,
        node: usize,
        from: usize,
        msg: Ptp,
        ts: f64,
        clk_ts: f64,
        q: &mut EventQueue<Ev>,
    ) {
        match msg {
            Ptp::Sync { seq } => {
                if self.nodes[node].gptp.upstream.map(|u| u.0) != Some(from)
                    || !self.upstream_as_capable(node)
                {
                    return;
                }
                self.nodes[node].gptp.sync_in = Some((seq, ts, clk_ts));
                // Time-aware relay: forward to every downstream peer (after the fabric).
                let down = self.nodes[node].gptp.downstream.clone();
                if !down.is_empty() {
                    let lat = {
                        let n = &mut self.nodes[node];
                        n.bridge
                            .as_ref()
                            .map(|b| s_to_ns(n.rng.sample(&b.fabric_latency)))
                            .unwrap_or(0)
                    };
                    for (d, r) in down {
                        if !self.nodes[node].gptp.down_as_capable(d) {
                            continue;
                        }
                        let frame = Frame {
                            queue_override: None,
                            switch_hops: None,
                            switch_path: None,
                            mirrored: false,
                            pkt: None,
                            bytes: SYNC_B.max(64),
                            pcp: self.spec.gptp.ptp_pcp,
                            route: r,
                            hop: 0,
                            mcast: 0,
                            payload: Payload::Ptp {
                                msg: Ptp::Sync { seq },
                                from: node as u32,
                                to: d as u32,
                            },
                        };
                        let port = self.routes[r as usize][0];
                        q.schedule(SimTimeNs(now + lat), Ev::Enqueue { port, frame });
                    }
                }
            }
            Ptp::FollowUp { seq, v } => {
                let [origin, corr, rr] = self.ptp_vals[v as usize];
                if self.nodes[node].gptp.upstream.map(|u| u.0) != Some(from)
                    || !self.upstream_as_capable(node)
                {
                    return;
                }
                self.nodes[node].gptp.fu_in = Some((seq, origin, corr, rr));
                if let Some((sseq, _, clk_in)) = self.nodes[node].gptp.sync_in {
                    if sseq == seq {
                        self.servo_update(now, node, clk_in, origin, corr, rr);
                    }
                }
                self.try_relay_follow_up(now, node, q);
            }
            Ptp::PdelayReq { seq } => {
                // Responder: reply on the port the request came in on.
                let gp = &self.nodes[node].gptp;
                if let Some(r) = gp.pd_ix(from).map(|i| gp.pdelay[i].r_out) {
                    let v = self.ptp_val([ts, 0.0, 0.0]);
                    self.send_ptp(now, node, from, r, Ptp::PdelayResp { seq, v }, q);
                }
            }
            Ptp::PdelayResp { seq, v } => {
                let t2 = self.ptp_vals[v as usize][0];
                let gp = &mut self.nodes[node].gptp;
                if let Some(pd) = gp.pd_ix(from).map(|i| &mut gp.pdelay[i]) {
                    if pd.seq == seq {
                        pd.t2 = t2;
                        pd.t4 = Some(ts);
                    }
                }
            }
            Ptp::PdelayRespFu { seq, v } => {
                let t3 = self.ptp_vals[v as usize][0];
                let Some(ix) = self.nodes[node].gptp.pd_ix(from) else {
                    return;
                };
                let pd = &mut self.nodes[node].gptp.pdelay[ix];
                let (Some(t1), Some(t4)) = (pd.t1, pd.t4) else {
                    return;
                };
                if pd.seq != seq {
                    return;
                }
                pd.history.push_back((t3, t4));
                if pd.history.len() > self.spec.gptp.nrr_window as usize {
                    pd.history.pop_front();
                }
                if pd.history.len() >= 2 {
                    let (a3, a4) = pd.history[0];
                    if t4 > a4 {
                        pd.nrr = (t3 - a3) / (t4 - a4);
                    }
                }
                pd.mld_ns = (((t4 - t1) * pd.nrr - (t3 - pd.t2)) / 2.0).max(0.0);
                pd.outstanding = false;
                pd.lost_run = 0;
                let (im, iv, ir, nv) = (pd.id_mld, pd.mld_ns * 1e-9, pd.id_nrr, pd.nrr);
                self.obs.set(now, im, iv);
                self.obs.set(now, ir, nv);
                let ok = iv <= self.spec.gptp.neighbor_prop_delay_thresh_s;
                self.set_as_capable(now, node, ix, ok);
            }
        }
    }

    /// 802.1AS asCapable of one of a node's ports (fixed true with `asCapableStatic`).
    fn set_as_capable(&mut self, now: u64, node: usize, ix: usize, v: bool) {
        if self.spec.gptp.as_capable_static {
            return;
        }
        let pd = &mut self.nodes[node].gptp.pdelay[ix];
        if pd.as_capable != v {
            pd.as_capable = v;
            if let Some(id) = pd.id_as_capable {
                self.obs.set(now, id, v as u8 as f64);
            }
        }
    }

    /// Sync and Follow_Up are only taken from an asCapable upstream port.
    fn upstream_as_capable(&self, node: usize) -> bool {
        self.nodes[node].gptp.up_pd().is_none_or(|p| p.as_capable)
    }

    /// 802.1AS MDPdelayReq: the interval timer runs on the port's LocalClock (the free-running
    /// oscillator), not on the synchronized time, so neighbours' requests drift apart.
    fn on_pdelay_timer(&mut self, now: u64, node: usize, ix: usize, q: &mut EventQueue<Ev>) {
        let pd = &mut self.nodes[node].gptp.pdelay[ix];
        let (u, r_up, interval_ns) = (pd.peer, pd.r_out, pd.interval_ns);
        if pd.outstanding {
            pd.lost += 1;
            pd.lost_run += 1;
            let (id, v) = (pd.id_lost, pd.lost as f64);
            self.obs.set(now, id, v);
            if pd.lost_run > self.spec.gptp.allowed_lost_responses {
                self.set_as_capable(now, node, ix, false);
            }
        }
        let pd = &mut self.nodes[node].gptp.pdelay[ix];
        pd.seq = pd.seq.wrapping_add(1);
        pd.outstanding = true;
        pd.t1 = None;
        pd.t4 = None;
        let seq = pd.seq;
        self.send_ptp(now, node, u, r_up, Ptp::PdelayReq { seq }, q);
        let c = &self.nodes[node].osc;
        let next = c.true_at(c.read(now) + interval_ns as f64).max(now + 1);
        let (node, ix) = (node as u32, ix as u32);
        q.schedule(SimTimeNs(next), Ev::PdelayTimer { node, ix });
    }

    /// 802.1AS syncReceiptTimeout: a slave that has had no Sync for `syncReceiptTimeout` Sync
    /// intervals leaves locking/locked for holdover. A node that never received a Sync stays
    /// unlocked; the run summary reports it (`ClockSummary::last_sync_s` is `None`).
    fn on_sync_watch(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let limit = self.spec.gptp.sync_receipt_timeout.max(1) as u64 * self.sync_interval_ns;
        let n = &mut self.nodes[node];
        let stale = match n.servo.last_sync_t {
            Some(t) => now.saturating_sub(t) > limit,
            None => false,
        };
        if stale && (n.servo.state == LOCKED || n.servo.state == LOCKING) {
            n.servo.state = HOLDOVER;
            n.servo.consecutive_in_lock = 0;
            let id = n.id_state;
            self.obs.set(now, id, HOLDOVER as f64);
        }
        q.schedule(
            SimTimeNs(now + self.sync_interval_ns),
            Ev::SyncWatch { node: node as u32 },
        );
    }

    /// `clk_in`: disciplined-clock timestamp of the Sync ingress.
    fn servo_update(
        &mut self,
        now: u64,
        node: usize,
        clk_in: f64,
        origin: f64,
        corr: f64,
        rr: f64,
    ) {
        let (mld, nrr) = self.nodes[node]
            .gptp
            .up_pd()
            .map(|p| (p.mld_ns, p.nrr))
            .unwrap_or((0.0, 1.0));
        let rr_cum = rr * nrr;
        let gm_at_rx = origin + corr + rr_cum * mld;
        let offset_ns = clk_in - gm_at_rx;
        let true_off = (self.nodes[node].clock.read(now) - self.gm_time(now)) * 1e-9;
        let n = &mut self.nodes[node];
        n.gptp.rr_cum = rr_cum;
        n.gptp.syncs += 1;
        let interval_s = n
            .servo
            .last_sync_t
            .map(|t| (now - t) as f64 * 1e-9)
            .unwrap_or(0.0);
        let sp = n.servo.spec.clone();
        let mut state = n.servo.state;
        if offset_ns.abs() * 1e-9 > sp.step_threshold_s || state == UNLOCKED {
            // Step the clock; take the frequency from the rate ratio.
            n.clock.step(now, -offset_ns);
            let adj = ((rr_cum - 1.0) * 1e6).clamp(-sp.freq_clamp_ppm, sp.freq_clamp_ppm);
            n.servo.integral_ppm = adj;
            n.clock.set_adj(now, adj);
            state = LOCKING;
            n.servo.consecutive_in_lock = 0;
        } else {
            if interval_s > 0.0 {
                let implied_ppm = offset_ns * 1e-9 / interval_s * 1e6;
                let step =
                    (-sp.ki * implied_ppm).clamp(-sp.max_freq_step_ppm, sp.max_freq_step_ppm);
                n.servo.integral_ppm =
                    (n.servo.integral_ppm + step).clamp(-sp.freq_clamp_ppm, sp.freq_clamp_ppm);
                let adj = n.servo.integral_ppm;
                n.clock.set_adj(now, adj);
            }
            n.clock.step(now, -sp.kp * offset_ns);
            if offset_ns.abs() * 1e-9 <= sp.lock_threshold_s {
                n.servo.consecutive_in_lock += 1;
                if n.servo.consecutive_in_lock >= sp.lock_count {
                    state = LOCKED;
                }
            } else {
                n.servo.consecutive_in_lock = 0;
                state = LOCKING;
            }
        }
        n.servo.state = state;
        n.servo.last_sync_t = Some(now);
        let ids = (
            n.gptp.id_meas,
            n.gptp.id_rr,
            n.gptp.id_syncs,
            n.id_state,
            n.id_adj,
            n.id_integral,
            n.id_true_off,
        );
        let vals = (
            offset_ns * 1e-9,
            rr_cum,
            n.gptp.syncs as f64,
            state as f64,
            n.clock.adj_ppm,
            n.servo.integral_ppm,
        );
        self.obs.set(now, ids.0, vals.0);
        self.obs.set(now, ids.1, vals.1);
        self.obs.set(now, ids.2, vals.2);
        self.obs.set(now, ids.3, vals.3);
        self.obs.set(now, ids.4, vals.4);
        self.obs.set(now, ids.5, vals.5);
        // True offset just before the correction (the worst instant of this interval).
        self.note_true_offset(now, node, true_off);
    }

    fn note_true_offset(&mut self, now: u64, node: usize, off_s: f64) {
        let n = &mut self.nodes[node];
        if now >= self.settle_ns && !n.gptp.is_gm && n.gptp.member {
            n.max_abs_offset_after_settle = n.max_abs_offset_after_settle.max(off_s.abs());
            n.offset_samples_after_settle += 1;
        }
        let id = n.id_true_off;
        self.obs.set(now, id, off_s);
    }

    fn on_sample(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        let gm_t = self.gm_time(now);
        let dt = self.sample_ns as f64 * 1e-9;
        for i in 0..self.nodes.len() {
            let w = self.spec.nodes[i].clock.drift_wander_ppm_per_s;
            if w > 0.0 {
                let n = &mut self.nodes[i];
                let dd = w * dt.sqrt() * n.rng.normal();
                n.clock.rebase(now);
                n.clock.drift_ppm += dd;
                n.osc.rebase(now);
                n.osc.drift_ppm += dd;
            }
            if self.gm.is_some() {
                let off = (self.nodes[i].clock.read(now) - gm_t) * 1e-9;
                self.note_true_offset(now, i, off);
            }
        }
        q.schedule(SimTimeNs(now + self.sample_ns), Ev::Sample);
    }

    // ---- results ----

    fn summary(&mut self) -> RunSummary {
        let end = self.duration_ns;
        let mut streams = Vec::new();
        for s in &self.streams {
            let mut l = s.latencies_ns.clone();
            l.sort_unstable();
            let pct = |p: f64| -> Option<f64> {
                if l.is_empty() {
                    None
                } else {
                    let i = ((l.len() as f64 - 1.0) * p).round() as usize;
                    Some(l[i] as f64 * 1e-9)
                }
            };
            let in_flight = s
                .frames
                .values()
                .filter(|f| !f.lost && f.release_t >= self.obs.stats_from_ns)
                .count() as u64;
            let mut misses = s.deadline_misses;
            if let Some(dl) = s.deadline_ns {
                // Undelivered frames already older than their deadline count as misses.
                misses += s
                    .frames
                    .values()
                    .filter(|f| {
                        let last = f
                            .group_release
                            .iter()
                            .copied()
                            .filter(|t| *t != u64::MAX)
                            .max()
                            .unwrap_or(f.release_t);
                        !f.lost && f.release_t >= self.obs.stats_from_ns && end - last > dl
                    })
                    .count() as u64;
            }
            let sp = &self.spec.streams.iter().find(|x| x.name == s.name).unwrap();
            streams.push(StreamSummary {
                multicast_group: s.mcast.map(|(g, _)| self.mcast[g as usize].name.clone()),
                name: s.name.clone(),
                talker: self.nodes[s.talker].name.clone(),
                listener: self.nodes[s.listener].name.clone(),
                criticality: sp.criticality.clone(),
                path: self.route_paths(s.route),
                frames_released: s.released_counted,
                frame_span_max_s: (s.max_span_ns > 0).then_some(s.max_span_ns as f64 * 1e-9),
                frames_delivered: s.delivered,
                frames_lost: s.lost,
                deadline_s: sp.deadline_s,
                deadline_misses: misses,
                in_flight_at_end: in_flight,
                latency_min_s: pct(0.0),
                latency_mean_s: (!l.is_empty())
                    .then(|| l.iter().map(|x| *x as f64).sum::<f64>() / l.len() as f64 * 1e-9),
                latency_p99_s: pct(0.99),
                latency_max_s: pct(1.0),
            });
        }
        let clocks = self
            .nodes
            .iter()
            .map(|n| ClockSummary {
                node: n.name.clone(),
                is_grandmaster: n.gptp.is_gm,
                gptp_member: n.gptp.member,
                drift_ppm: n.osc.drift_ppm,
                servo_state: SERVO_STATES[n.servo.state].to_string(),
                syncs_received: n.gptp.syncs,
                last_sync_s: n.servo.last_sync_t.map(|t| t as f64 * 1e-9),
                max_abs_offset_after_settle_s: n.max_abs_offset_after_settle,
                mean_link_delay_s: n.gptp.up_pd().map(|p| p.mld_ns * 1e-9),
                neighbor_rate_ratio: n.gptp.up_pd().map(|p| p.nrr),
                pdelay_lost: n.gptp.up_pd().map(|p| p.lost).unwrap_or(0),
            })
            .collect::<Vec<_>>();
        let ports = self
            .ports
            .iter()
            .enumerate()
            .map(|(pi, p)| PortSummary {
                pdelay: self.nodes[p.node]
                    .gptp
                    .pdelay
                    .iter()
                    .find(|d| d.port == pi)
                    .map(|d| PortPdelaySummary {
                        requests: d.seq,
                        mean_link_delay_s: d.mld_ns * 1e-9,
                        neighbor_rate_ratio: d.nrr,
                        lost: d.lost,
                        as_capable: d.as_capable,
                    }),
                path: p.path.clone(),
                speed_bps: p.speed_bps,
                utilization: p.busy_ns as f64 / end.max(1) as f64,
                tx_frames: p.tx_frames,
                queues: (0..8)
                    .filter_map(|qi| {
                        let ids = &p.ids[qi];
                        let (_, max) = self.obs.extremes(ids.occupancy).unwrap_or((0.0, 0.0));
                        let drops = self.obs.get(ids.drops) as u64;
                        let frames = p.tx_frames_q[qi];
                        (max > 0.0 || drops > 0 || frames > 0).then(|| QueueSummary {
                            path: format!("{}.queues[{qi}]", p.path),
                            max_occupancy_b: max,
                            frames,
                            drops,
                        })
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        let mut reqs = Vec::new();
        for r in &self.spec.requirements {
            match r {
                RequirementSpec::SyncAccuracy {
                    id,
                    max_offset_s,
                    settle_time_s,
                } => {
                    let worst = clocks
                        .iter()
                        .filter(|c| !c.is_grandmaster && c.gptp_member)
                        .max_by(|a, b| {
                            a.max_abs_offset_after_settle_s
                                .total_cmp(&b.max_abs_offset_after_settle_s)
                        });
                    let (m, who) = worst
                        .map(|c| (c.max_abs_offset_after_settle_s, c.node.clone()))
                        .unwrap_or((0.0, String::new()));
                    // A slave that never synchronized cannot meet the requirement, whatever
                    // its sampled offset happens to be.
                    let never: Vec<&str> = clocks
                        .iter()
                        .filter(|c| !c.is_grandmaster && c.gptp_member && c.last_sync_s.is_none())
                        .map(|c| c.node.as_str())
                        .collect();
                    // No offset sampled after the settle time (the run ends before it, or no
                    // clock synchronizes to a grandmaster): nothing shows the requirement met.
                    let samples: u64 = self
                        .nodes
                        .iter()
                        .filter(|n| !n.gptp.is_gm && n.gptp.member)
                        .map(|n| n.offset_samples_after_settle)
                        .sum();
                    let mut measured = if samples == 0 {
                        format!(
                            "not measured: no clock offset sampled after the {settle_time_s} s \
                             settle time (run length {} s)",
                            self.spec.sim.duration_s
                        )
                    } else {
                        format!(
                            "max |offset from GM| after {settle_time_s} s = {:.1} ns ({who}, \
                             {samples} samples)",
                            m * 1e9
                        )
                    };
                    if !never.is_empty() {
                        measured += &format!("; never synchronized: {}", never.join(", "));
                    }
                    reqs.push(RequirementVerdict {
                        id: id.clone(),
                        pass: self.gm.is_some()
                            && samples > 0
                            && m <= *max_offset_s
                            && never.is_empty(),
                        measured,
                        limit: format!("{:.1} ns", max_offset_s * 1e9),
                    });
                }
                RequirementSpec::StreamDeadline {
                    id,
                    max_loss_ratio,
                    streams: covered,
                    ..
                } => {
                    let mut released = 0u64;
                    let mut bad = 0u64;
                    let mut names = Vec::new();
                    for &i in covered {
                        let name = &self.spec.streams[i].name;
                        if let Some(s) = streams.iter().find(|s| &s.name == name) {
                            released += s.frames_released;
                            bad += s.frames_lost + s.deadline_misses;
                            names.push(name.clone());
                        }
                    }
                    let ratio = if released > 0 {
                        bad as f64 / released as f64
                    } else {
                        0.0
                    };
                    reqs.push(RequirementVerdict {
                        id: id.clone(),
                        pass: released > 0 && ratio <= *max_loss_ratio,
                        measured: format!(
                            "{bad} of {released} frames late or lost ({}) on {}",
                            ratio,
                            names.join(", ")
                        ),
                        limit: format!("{max_loss_ratio}"),
                    });
                }
            }
        }
        RunSummary {
            system: self.spec.system.clone(),
            duration_s: self.spec.sim.duration_s,
            warmup_s: self.spec.sim.warmup_s,
            seed: self.spec.sim.seed,
            trace_level: self.spec.sim.trace_level,
            events: self.events_handled,
            states: self.obs.paths().len(),
            pass: reqs.iter().all(|r| r.pass),
            streams,
            clocks,
            ports,
            requirements: reqs,
            warnings: self.warnings.clone(),
        }
    }
}

// ------------------------------------------------------------------------------------------
// packet capture
// ------------------------------------------------------------------------------------------

impl NetSim {
    /// Capture path of a port: `<system>.<node>.<port>`, what capture globs match.
    pub fn port_capture_path(&self, port: usize) -> String {
        let p = &self.ports[port];
        format!("{}.{}", self.nodes[p.node].path, p.name)
    }

    /// Capture paths of every port, in model order.
    pub fn capture_paths(&self) -> Vec<String> {
        (0..self.ports.len())
            .map(|i| self.port_capture_path(i))
            .collect()
    }

    /// Record the frames of every port whose capture path matches one of `globs` (`*` and `?`;
    /// an empty list selects every port) into `sink`, both directions, with full wire bytes
    /// ([`crate::wire`]). Egress is stamped when the destination MAC starts leaving the port,
    /// ingress when it starts arriving; a frame lost to a bit error is seen leaving, not
    /// arriving. Returns the selected capture paths. Call before [`NetSim::run`].
    pub fn capture_ports(&mut self, globs: &[String], sink: Box<dyn CaptureSink>) -> Vec<String> {
        let paths = self.capture_paths();
        let selected: Vec<bool> = paths
            .iter()
            .map(|p| globs.is_empty() || globs.iter().any(|g| crate::observe::glob_match(g, p)))
            .collect();
        // Longest frame time of any port: the largest frame (MTU + headers) at the slowest link.
        let max_frame = self.streams.iter().map(|s| s.mtu).max().unwrap_or(1500) as f64 + 64.0;
        let horizon_ns = self
            .ports
            .iter()
            .map(|p| ((max_frame + 8.0) * 8.0 * 1e9 / p.speed_bps).ceil() as u64 + p.phy_rx_ns + 1)
            .max()
            .unwrap_or(0);
        let chosen = paths
            .into_iter()
            .zip(&selected)
            .filter(|(_, s)| **s)
            .map(|(p, _)| p)
            .collect();
        self.capture = Some(CaptureRt {
            selected,
            sink,
            records: 0,
            error: None,
            pending: Default::default(),
            seq: 0,
            horizon_ns,
        });
        chosen
    }

    /// End the capture: the number of records written, or the first write error.
    pub fn finish_capture(&mut self) -> std::io::Result<u64> {
        match self.capture.take() {
            None => Ok(0),
            Some(mut c) => {
                c.release(u64::MAX);
                match c.error.take() {
                    Some(e) => Err(e),
                    None => c.sink.flush().map(|_| c.records),
                }
            }
        }
    }

    fn capture_frame(&mut self, now: u64, t: u64, port: usize, frame: &Frame, dir: Direction) {
        match &self.capture {
            Some(c) if c.selected[port] && c.error.is_none() => {}
            _ => return,
        }
        let bytes = self.frame_bytes(frame);
        let len = bytes.len() as u32;
        let rec = CaptureRecord {
            time: SimTimeNs(t),
            port: self.port_capture_path(port),
            direction: dir,
            packet: PacketBytes::new(bytes, len, PacketProvenance::Synthetic)
                .expect("stored length equals frame length"),
        };
        let c = self.capture.as_mut().unwrap();
        c.seq += 1;
        c.pending
            .push(std::cmp::Reverse(PendingRecord { t, seq: c.seq, rec }));
        // Records made from now on are stamped no earlier than now - horizon.
        let before = now.saturating_sub(c.horizon_ns);
        c.release(before);
    }

    /// Wire bytes of a frame (destination MAC to the end of the payload, no FCS).
    fn frame_bytes(&self, frame: &Frame) -> Vec<u8> {
        let b = match frame.payload {
            Payload::Data {
                stream,
                frame: k,
                dgram,
                frag,
                ..
            } => self.data_bytes(frame, stream as usize, k, dgram, frag as usize),
            Payload::Ptp { msg, from, to } => {
                self.ptp_bytes(frame, msg, from as usize, to as usize)
            }
        };
        wire::pad_to(b, frame.bytes as usize - 4)
    }

    fn data_bytes(&self, f: &Frame, si: usize, k: u32, dgram: u32, frag: usize) -> Vec<u8> {
        match &f.pkt {
            Some(p) => p.bytes(),
            None => self.data_packet(f, si, k, dgram, frag, 0).bytes(),
        }
    }

    /// The packet of fragment `frag` of datagram `dgram` of frame `k` of stream `si`.
    fn data_packet(
        &self,
        f: &Frame,
        si: usize,
        k: u32,
        dgram: u32,
        frag: usize,
        depth: usize,
    ) -> Packet {
        let payload = self.streams[si]
            .groups
            .iter()
            .flat_map(|g| g.1.iter())
            .nth(dgram as usize)
            .copied()
            .unwrap_or(0);
        let (d, eth) = self.datagram(si, k, dgram, payload, f.mcast, f.pcp);
        let wire_len = (f.bytes as usize).saturating_sub(4);
        Packet::data(eth, &d, self.streams[si].mtu, frag, wire_len, depth)
    }

    /// Datagram `dgram` (of `payload` bytes) of frame `k` of stream `si`, and its Ethernet
    /// addressing: what every fragment of it carries.
    fn datagram(
        &self,
        si: usize,
        k: u32,
        dgram: u32,
        payload: u32,
        mcast: u16,
        pcp: u8,
    ) -> (wire::Datagram, EthAddr) {
        let s = &self.streams[si];
        // The talker stamps with its own UTC clock: the local time it released the datagram's
        // group on (its schedule, so every copy of the datagram carries the same bytes) on the
        // PTP timescale, minus the TAI-UTC offset.
        let group = s.dgram_group.get(dgram as usize).copied().unwrap_or(0) as usize;
        let local = s.phase_local_ns
            + k as f64 * s.period_local_ns
            + s.groups.get(group).map_or(0.0, |g| g.0);
        let release_ns = self.utc_release_ns(local);
        let ipv6 = matches!(s.ip, IpVersion::Ipv6);
        let d = wire::Datagram {
            stream: si as u32,
            frame: k,
            dgram,
            count: k as u64 * s.dgram_count as u64 + dgram as u64 + 1,
            release_ns,
            payload,
            udp_destination_port: self.spec.streams[s.spec_ix]
                .udp_multicast_v4
                .map(|socket| socket.1),
            ipv6,
            src_ip4: check::ipv4_of(&self.spec, s.talker),
            src_ip6: check::ipv6_of(&self.spec, s.talker),
            dst_mac: check::mac_of(&self.spec, s.listener, 0),
            dst_ip4: check::ipv4_of(&self.spec, s.listener),
            dst_ip6: check::ipv6_of(&self.spec, s.listener),
            dscp: self.spec.streams[si].traffic.dscp,
        };
        let d = match mcast {
            0 => d,
            g => {
                let m = &self.mcast[g as usize - 1];
                wire::Datagram {
                    dst_mac: m.mac,
                    dst_ip4: m.ip4,
                    dst_ip6: m.ip6,
                    ..d
                }
            }
        };
        // The VID is the talker port's first VLAN (its `nativeVlan` unless `vlans` says otherwise).
        let vid = self.spec.nodes[s.talker].ports[0].vlans.first().copied();
        let tag = s.vlan.then_some((pcp, vid.unwrap_or(wire::DATA_VID)));
        let eth = EthAddr {
            dst: d.dst_mac,
            src: check::mac_of(&self.spec, s.talker, 0),
            tag,
        };
        (d, eth)
    }

    fn utc_release_ns(&self, local_ns: f64) -> u64 {
        let g = &self.spec.gptp;
        ((g.ptp_epoch_s as i128 - g.utc_offset_s as i128) * 1_000_000_000
            + local_ns.floor() as i128)
            .max(0) as u64
    }

    /// Local index of a global port at its node.
    fn local_port(&self, port: usize) -> usize {
        port - self.nodes[self.ports[port].node].port_base
    }

    fn ptp_bytes(&self, frame: &Frame, msg: Ptp, from: usize, to: usize) -> Vec<u8> {
        let route = &self.routes[frame.route as usize];
        let out = route[0] as usize;
        let src_port = self.local_port(out);
        let source = (check::clock_identity(&self.spec, from), src_port as u16 + 1);
        let requester = || {
            let last = *route.last().unwrap() as usize;
            let at = self.ports[last].peer.unwrap_or(last);
            debug_assert_eq!(self.ports[at].node, to);
            (
                check::clock_identity(&self.spec, to),
                self.local_port(at) as u16 + 1,
            )
        };
        let m = match msg {
            Ptp::Sync { .. } => wire::PtpMsg::Sync,
            Ptp::FollowUp { v, .. } => {
                let [origin, corr, rr] = self.ptp_vals[v as usize];
                wire::PtpMsg::FollowUp {
                    origin_ns: origin,
                    correction_ns: corr,
                    rate_ratio: rr,
                }
            }
            Ptp::PdelayReq { .. } => wire::PtpMsg::PdelayReq,
            Ptp::PdelayResp { v, .. } => wire::PtpMsg::PdelayResp {
                t2_ns: self.ptp_vals[v as usize][0],
                requester: requester(),
            },
            Ptp::PdelayRespFu { v, .. } => wire::PtpMsg::PdelayRespFu {
                t3_ns: self.ptp_vals[v as usize][0],
                requester: requester(),
            },
        };
        let g = &self.spec.gptp;
        let interval = match msg {
            Ptp::PdelayReq { .. } => g.log_pdelay_req_interval,
            _ => g.log_sync_interval,
        };
        let h = wire::PtpHeader {
            domain: g.domain_number,
            source,
            sequence_id: msg.seq() as u16,
            log_interval: interval as i8,
            epoch_s: g.ptp_epoch_s,
        };
        let tag = self.spec.nodes[from].ports[src_port]
            .gptp_vlan
            .map(|vid| (g.ptp_pcp, vid));
        let mut b = wire::eth_header(
            wire::GPTP_MAC,
            check::mac_of(&self.spec, from, src_port),
            tag,
            wire::ETH_PTP,
        );
        b.extend(wire::ptp_message(&m, &h));
        b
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

/// Ports to capture and where the records go (see [`NetSim::capture_ports`]).
pub struct CaptureRequest {
    /// Capture-path globs (`<system>.<node>.<port>`); empty = every port.
    pub ports: Vec<String>,
    pub sink: Box<dyn CaptureSink>,
}

/// What a capture recorded.
#[derive(Debug, Clone, Serialize)]
pub struct CaptureResult {
    /// Capture paths of the selected ports.
    pub ports: Vec<String>,
    pub records: u64,
}

/// [`simulate_to`], also capturing full frames at the requested ports.
pub fn simulate_with_capture(
    spec: NetSpec,
    out: Option<(&std::path::Path, crate::columnar::RunFormat)>,
    capture: Option<CaptureRequest>,
) -> Result<(RunSummary, Observer, Option<CaptureResult>), String> {
    let mut sim = NetSim::new(spec)?;
    if let Some((dir, fmt)) = out {
        sim.obs
            .stream_to(dir, fmt)
            .map_err(|e| format!("failed to create run directory '{}': {e}", dir.display()))?;
    }
    let ports = capture.map(|c| sim.capture_ports(&c.ports, c.sink));
    if matches!(&ports, Some(p) if p.is_empty()) {
        let all = sim.capture_paths();
        let shown: Vec<&str> = all.iter().take(4).map(String::as_str).collect();
        return Err(format!(
            "no port matches the capture globs (ports are named like {}{})",
            shown.join(", "),
            if all.len() > 4 { ", ..." } else { "" }
        ));
    }
    let summary = sim.run();
    let result = match ports {
        None => None,
        Some(ports) => {
            let records = sim
                .finish_capture()
                .map_err(|e| format!("packet capture failed: {e}"))?;
            Some(CaptureResult { ports, records })
        }
    };
    Ok((summary, sim.obs, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmentation_matches_plan_golden_numbers() {
        // Class A: 1472 B over IPv4 -> one 1522 B frame (1542 B on the wire, 4.8 % overhead).
        assert_eq!(
            fragment_sizes(1472, IpVersion::Ipv4, 1500, true),
            vec![1522]
        );
        // Class D: 64000 B over IPv4 -> 44 fragments.
        assert_eq!(fragment_sizes(64000, IpVersion::Ipv4, 1500, true).len(), 44);
        // Class B: 8192 B over IPv6 -> 6 fragments with the fragment header.
        let b = fragment_sizes(8192, IpVersion::Ipv6, 1500, true);
        assert_eq!(b.len(), 6);
        assert!(b.iter().all(|x| *x <= 1522));
        // Total IP payload is preserved.
        let ip: u32 = fragment_sizes(64000, IpVersion::Ipv4, 1500, false)
            .iter()
            .map(|f| f - 18 - 20)
            .sum();
        assert_eq!(ip, 64008);
    }

    /// One ingress capture: both clocks carry the same capture error, so their difference is
    /// exactly the difference of their quantized readings (no independent jitter).
    #[test]
    fn one_capture_has_one_jitter_on_both_clocks() {
        let jitter = Dist {
            kind: crate::spec::DistKind::Normal,
            mean: 0.0,
            spread: 4e-9,
            bound: 0.0,
        };
        let mk = |off: f64, drift: f64, adj: f64| Clock {
            base_t: 0,
            base_l: off,
            drift_ppm: drift,
            adj_ppm: adj,
            res_ns: 8.0,
            jitter,
        };
        let osc = mk(123_456.0, 30.0, 0.0);
        let clock = mk(-777.0, 30.0, -29.5);
        let mut rng = Rng::for_path(7, "test");
        let mut spread = 0.0f64;
        for k in 0..1000u64 {
            let t = 1_000_000 + k * 125_013;
            let (o, c) = capture(&osc, &clock, t, &mut rng);
            let exact = clock.stamp(t, 0.0) - osc.stamp(t, 0.0);
            assert!(
                ((c - o) - exact).abs() < 1e-6,
                "t={t}: {} vs {exact}",
                c - o
            );
            spread = spread.max((o - osc.stamp(t, 0.0)).abs());
        }
        assert!(spread > 1.0, "the jitter was not applied ({spread} ns)");
    }

    #[test]
    fn clock_true_at_inverts_read() {
        let c = Clock {
            base_t: 1000,
            base_l: 5.0e5,
            drift_ppm: 30.0,
            adj_ppm: -10.0,
            res_ns: 8.0,
            jitter: Dist::default(),
        };
        let t = c.true_at(1.0e9);
        assert!(c.read(t) >= 1.0e9 && c.read(t - 1) < 1.0e9);
    }
}
