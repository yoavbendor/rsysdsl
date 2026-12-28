//! Event loop, gPTP Sync/Follow_Up + Pdelay, TSN strict-priority queues, TCAM, shaper,
//! VLAN/multicast/broadcast forwarding, and requirement verdict evaluation.

use super::{
    fragment_sizes, Clock, ClockSummary, Failure, PortPdelaySummary, PortSummary, QueueSummary,
    RequirementVerdict, Rng, RunSummary, Servo, StreamSummary,
};
use crate::check::{build_adjacency, link_speed_bps, shortest_path, AdjList, HopPath};
use crate::observe::{Observer, StateId};
use crate::spec::{
    BridgeKind, ForwardingMode, NetSpec, RequirementSpec, ServoState, TcamAction, TxPattern,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use sysml_ir::Verdict;

const SYNC_BYTES: u32 = 62;
const FOLLOW_UP_BYTES: u32 = 94;
const IFG_BYTES: u32 = 20;
const MAX_LOOP_HOPS: u8 = 16;
const MAX_EVENTS: u64 = 5_000_000;

#[derive(Clone)]
struct QueuedFrame {
    bytes: u32,
    queue: u8,
    vlan: u16,
    pcp: u8,
    kind: FrameKind,
    hops_left: u8,
    hop_idx: usize,
    route_id: usize,
}

#[derive(Clone)]
enum FrameKind {
    Data {
        stream_idx: usize,
        frame_seq: u64,
        _dg_idx: u32,
        _frag_idx: u32,
        total_frags: u32,
        release_ns: u64,
    },
    Sync {
        seq: u32,
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
    },
    FollowUp {
        seq: u32,
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
    },
}

#[derive(Clone)]
enum Ev {
    Sample,
    SyncTick {
        seq: u32,
    },
    SyncTimeout {
        node: usize,
        expected_seq: u32,
    },
    PdelayTick {
        node: usize,
        port: usize,
        seq: u32,
    },
    ReleaseGroup {
        stream: usize,
        frame_seq: u64,
        dg_offset: u32,
        payloads: Vec<u32>,
        total_frags: u32,
    },
    TxDone {
        port_g: usize,
        frame: QueuedFrame,
    },
    ShaperWake {
        port_g: usize,
    },
    Arrive {
        node: usize,
        in_port: usize,
        frame: QueuedFrame,
    },
}

struct Scheduled(u64, u64, Ev);
impl PartialEq for Scheduled {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0 && self.1 == o.1
    }
}
impl Eq for Scheduled {}
impl PartialOrd for Scheduled {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Scheduled {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.cmp(&o.0).then_with(|| self.1.cmp(&o.1))
    }
}

struct EventQ {
    heap: BinaryHeap<Reverse<Scheduled>>,
    seq: u64,
}
impl EventQ {
    fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            seq: 0,
        }
    }
    fn push(&mut self, t_ns: u64, ev: Ev) {
        self.seq += 1;
        self.heap.push(Reverse(Scheduled(t_ns, self.seq, ev)));
    }
    fn pop(&mut self) -> Option<(u64, Ev)> {
        self.heap.pop().map(|Reverse(s)| (s.0, s.2))
    }
}

struct PortRt {
    node: usize,
    local_port: usize,
    link_idx: Option<usize>,
    peer_node: Option<usize>,
    peer_port: Option<usize>,
    speed_bps: f64,
    queues: [VecDeque<QueuedFrame>; 8],
    q_bytes: [u64; 8],
    q_max_bytes: [u64; 8],
    q_frames: [u64; 8],
    q_drops: [u64; 8],
    tx_busy: bool,
    tx_bytes_total: u64,
    tx_frames_total: u64,
    shaper_tokens: f64,
    shaper_last_ns: u64,
    shaper_rate_bps: Option<f64>,
    shaper_burst_b: f64,
    mld_ns: f64,
    nrr: f64,
    as_capable: bool,
    id_q_occ: [StateId; 8],
    id_q_drops: [StateId; 8],
    id_tx_busy: StateId,
    id_mld: StateId,
}

struct NodeRt {
    osc: Clock,
    clock: Clock,
    servo: Servo,
    rng: Rng,
    is_gm: bool,
    gptp_member: bool,
    drift_ppm_used: f64,
    shared_used_b: u64,
    shared_cap_b: Option<u64>,
    syncs_received: u64,
    last_sync_ns: Option<u64>,
    last_sync_seq: Option<u32>,
    max_abs_offset_s: f64,
    worst_offset_at_s: f64,
    pending_sync_rx: BTreeMap<u32, (f64, f64, u64)>,
    id_true_off: StateId,
    id_meas_off: StateId,
    id_servo: StateId,
    id_adj: StateId,
    id_syncs: StateId,
    id_shared: Option<StateId>,
}

struct StreamRt {
    route: HopPath,
    released_frames: u64,
    delivered_frames: u64,
    lost_frames: u64,
    deadline_misses: u64,
    latencies_ns: Vec<u64>,
    frame_frags_seen: BTreeMap<u64, (u32, u32, u64, bool)>,
    first_bad_at_s: Option<f64>,
    id_released: StateId,
    id_delivered: StateId,
    id_lost: StateId,
    id_misses: StateId,
    id_last_lat: StateId,
}

struct Sim {
    spec: NetSpec,
    obs: Observer,
    nodes: Vec<NodeRt>,
    ports: Vec<PortRt>,
    port_base: Vec<usize>,
    streams: Vec<StreamRt>,
    gm_node: Option<usize>,
    gptp_children: BTreeMap<usize, Vec<(usize, usize, usize)>>,
    mcast_routes: Vec<HopPath>,
    warnings: Vec<String>,
    duration_ns: u64,
    warmup_ns: u64,
    sync_interval_ns: u64,
    sample_interval_ns: u64,
    max_settle_ns: u64,
    events_run: u64,
    multicast_replicated: u64,
    multicast_dropped: u64,
    early_drops_by_node: Vec<u64>,
}

fn s_to_ns(s: f64) -> u64 {
    (s.max(0.0) * 1e9).round() as u64
}

pub fn simulate(spec: NetSpec) -> Result<(RunSummary, Observer), String> {
    let mut sim = Sim::build(spec)?;
    let mut eq = EventQ::new();
    sim.schedule_initial(&mut eq);

    while let Some((now, ev)) = eq.pop() {
        if now > sim.duration_ns || sim.events_run >= MAX_EVENTS {
            if sim.events_run >= MAX_EVENTS {
                sim.warnings.push(
                    "event cap reached (possible broadcast storm or excessive traffic)".into(),
                );
            }
            break;
        }
        sim.events_run += 1;
        sim.handle_event(now, ev, &mut eq);
    }

    let summary = sim.finish();
    Ok((summary, sim.obs))
}

impl Sim {
    fn build(spec: NetSpec) -> Result<Self, String> {
        let adj = build_adjacency(&spec);
        let mut obs = Observer::new(&spec.system, spec.trace_level);
        let duration_ns = s_to_ns(spec.duration_s);
        let warmup_ns = s_to_ns(spec.warmup_s);
        let sync_interval_ns = s_to_ns(spec.gptp.sync_interval_s()).max(1_000_000);
        let sample_interval_ns = (duration_ns / 200).clamp(1_000_000, 10_000_000);
        let max_settle_ns = spec
            .requirements
            .iter()
            .filter_map(|r| match r {
                RequirementSpec::SyncAccuracy { settle_time_s, .. } => {
                    Some(s_to_ns(*settle_time_s))
                }
                _ => None,
            })
            .min()
            .unwrap_or(duration_ns / 2);

        let mut warnings = Vec::new();
        if spec.gptp.bmca_enabled {
            warnings.push("BMCA is not simulated; using modelled grandmaster".into());
        }

        let gm_node = spec
            .gptp
            .grandmaster
            .as_deref()
            .and_then(|g| spec.node_idx(g))
            .or_else(|| spec.nodes.iter().position(|n| n.grandmaster_capable))
            .or_else(|| (!spec.nodes.is_empty()).then_some(0));

        let mut nodes = Vec::new();
        let mut ports = Vec::new();
        let mut port_base = Vec::new();

        for (ni, nspec) in spec.nodes.iter().enumerate() {
            let path = format!("{}.{}", spec.system, nspec.name);
            let mut rng = Rng::for_path(spec.seed, &path);
            let osc = Clock::from_spec(&nspec.clock, &mut rng);
            let clock = osc.clone();
            let is_gm = gm_node == Some(ni);
            let is_transparent = nspec
                .bridge
                .as_ref()
                .is_some_and(|b| b.kind == BridgeKind::Transparent);
            let mut servo = Servo::new(spec.gptp.servo.clone());
            if is_gm {
                servo.state = ServoState::Locked;
            }
            let id_true_off = obs.register_num(format!("{path}.clock.trueOffsetFromGm"), "s");
            let id_meas_off = obs.register_num(format!("{path}.clock.measuredOffset"), "s");
            let id_servo =
                obs.register_enum(format!("{path}.clock.servo.servoState"), &ServoState::NAMES);
            let id_adj = obs.register_num(format!("{path}.clock.freqAdjPpm"), "ppm");
            let id_syncs = obs.register_num(format!("{path}.clock.syncCount"), "");
            let id_shared = nspec
                .bridge
                .as_ref()
                .map(|_| obs.register_num(format!("{path}.sharedBufferUsed"), "B"));
            obs.set(0, id_servo, servo.state as usize as f64);

            port_base.push(ports.len());
            for (pi, pspec) in nspec.ports.iter().enumerate() {
                let ppath = format!("{path}.{}", pspec.name);
                let link_match = adj[ni].iter().find(|&&(_, lp, _, _)| lp == pi).copied();
                let speed = link_match
                    .map(|(_, _, _, li)| link_speed_bps(&spec, li))
                    .unwrap_or(pspec.link_speed_bps);
                let mut id_q_occ = [0; 8];
                let mut id_q_drops = [0; 8];
                for q in 0..8 {
                    id_q_occ[q] = obs.register_num(
                        format!("{path}.egress[{}].queues[{q}].occupancy", pspec.name),
                        "B",
                    );
                    id_q_drops[q] = obs.register_num(
                        format!("{path}.egress[{}].queues[{q}].drops", pspec.name),
                        "",
                    );
                }
                let id_tx_busy =
                    obs.register_num(format!("{path}.egress[{}].txBusy", pspec.name), "");
                let id_mld = obs.register_num(format!("{ppath}.meanLinkDelay"), "s");
                let (shaper_rate_bps, shaper_burst_b) = nspec
                    .egress_shaper
                    .as_ref()
                    .map(|s| (Some(s.rate_bps), s.burst_b))
                    .unwrap_or((None, 0.0));
                ports.push(PortRt {
                    node: ni,
                    local_port: pi,
                    link_idx: link_match.map(|x| x.3),
                    peer_node: link_match.map(|x| x.0),
                    peer_port: link_match.map(|x| x.2),
                    speed_bps: speed,
                    queues: std::array::from_fn(|_| VecDeque::new()),
                    q_bytes: [0; 8],
                    q_max_bytes: [0; 8],
                    q_frames: [0; 8],
                    q_drops: [0; 8],
                    tx_busy: false,
                    tx_bytes_total: 0,
                    tx_frames_total: 0,
                    shaper_tokens: shaper_burst_b,
                    shaper_last_ns: 0,
                    shaper_rate_bps,
                    shaper_burst_b,
                    mld_ns: 0.0,
                    nrr: 1.0,
                    as_capable: spec.gptp.as_capable_static,
                    id_q_occ,
                    id_q_drops,
                    id_tx_busy,
                    id_mld,
                });
            }

            nodes.push(NodeRt {
                drift_ppm_used: osc.drift_ppm,
                osc,
                clock,
                servo,
                rng,
                is_gm,
                gptp_member: !is_transparent,
                shared_used_b: 0,
                shared_cap_b: nspec
                    .bridge
                    .as_ref()
                    .and_then(|b| b.shared_buffer_b)
                    .map(|v| v.round() as u64),
                syncs_received: 0,
                last_sync_ns: None,
                last_sync_seq: None,
                max_abs_offset_s: 0.0,
                worst_offset_at_s: 0.0,
                pending_sync_rx: BTreeMap::new(),
                id_true_off,
                id_meas_off,
                id_servo,
                id_adj,
                id_syncs,
                id_shared,
            });
        }

        let gptp_children = build_gptp_tree(&spec, &adj, gm_node);
        let mut streams = Vec::new();
        let mut mcast_routes = Vec::new();
        for sspec in &spec.streams {
            let spath = format!("{}.{}", spec.system, sspec.name);
            let route = match (
                spec.node_idx(&sspec.from_node),
                spec.node_idx(&sspec.to_node),
            ) {
                (Some(sn), Some(dn)) => {
                    match (
                        spec.nodes[sn].port(&sspec.from_port),
                        spec.nodes[dn].port(&sspec.to_port),
                    ) {
                        (Some((sp, _)), Some(_)) => {
                            shortest_path(&spec, &adj, sn, sp, dn, sspec.vlan, true)
                                .unwrap_or_default()
                        }
                        _ => Vec::new(),
                    }
                }
                _ => Vec::new(),
            };
            mcast_routes.push(route.clone());
            streams.push(StreamRt {
                route,
                released_frames: 0,
                delivered_frames: 0,
                lost_frames: 0,
                deadline_misses: 0,
                latencies_ns: Vec::new(),
                frame_frags_seen: BTreeMap::new(),
                first_bad_at_s: None,
                id_released: obs.register_num(format!("{spath}.framesReleased"), ""),
                id_delivered: obs.register_num(format!("{spath}.framesDelivered"), ""),
                id_lost: obs.register_num(format!("{spath}.framesLost"), ""),
                id_misses: obs.register_num(format!("{spath}.deadlineMisses"), ""),
                id_last_lat: obs.register_num(format!("{spath}.lastLatency"), "s"),
            });
        }

        let early_drops_by_node = vec![0; nodes.len()];
        Ok(Self {
            spec,
            obs,
            nodes,
            ports,
            port_base,
            streams,
            gm_node,
            gptp_children,
            mcast_routes,
            warnings,
            duration_ns,
            warmup_ns,
            sync_interval_ns,
            sample_interval_ns,
            max_settle_ns,
            events_run: 0,
            multicast_replicated: 0,
            multicast_dropped: 0,
            early_drops_by_node,
        })
    }

    fn port_global(&self, node: usize, local: usize) -> usize {
        self.port_base[node] + local
    }

    fn gm_time_ns(&self, now: u64) -> f64 {
        self.gm_node
            .map(|g| self.nodes[g].osc.read(now))
            .unwrap_or(now as f64)
    }

    fn schedule_initial(&mut self, eq: &mut EventQ) {
        eq.push(0, Ev::Sample);
        if self.gm_node.is_some() {
            eq.push(1_000_000, Ev::SyncTick { seq: 1 });
        }
        let pd_int = s_to_ns(self.spec.gptp.pdelay_interval_s()).max(10_000_000);
        for (pg, port) in self.ports.iter().enumerate() {
            if port.peer_node.is_some() {
                let first = (pg as u64 * 173_000) % pd_int.min(50_000_000);
                eq.push(
                    first,
                    Ev::PdelayTick {
                        node: port.node,
                        port: port.local_port,
                        seq: 1,
                    },
                );
            }
        }
        for si in 0..self.spec.streams.len() {
            if self.streams[si].route.is_empty() {
                self.warnings.push(format!(
                    "stream `{}` has no VLAN-valid route",
                    self.spec.streams[si].name
                ));
                continue;
            }
            let s = &self.spec.streams[si];
            let period_ns = s_to_ns(s.period_s).max(1_000);
            let phase_ns = s_to_ns(s.phase_s);
            let mut t = phase_ns;
            let mut seq = 1u64;
            while t <= self.duration_ns {
                let groups = release_groups(s);
                let total_frags: u32 = groups
                    .iter()
                    .flat_map(|(_, dgs)| dgs.iter())
                    .map(|&p| fragment_sizes(p, s.ip, s.mtu, true).len() as u32)
                    .sum();
                let mut dg_offset = 0u32;
                for (off_ns, payloads) in groups {
                    let count = payloads.len() as u32;
                    let rt = t + off_ns;
                    if rt <= self.duration_ns {
                        eq.push(
                            rt,
                            Ev::ReleaseGroup {
                                stream: si,
                                frame_seq: seq,
                                dg_offset,
                                payloads,
                                total_frags,
                            },
                        );
                    }
                    dg_offset += count;
                }
                t += period_ns;
                seq += 1;
            }
        }
    }

    fn handle_event(&mut self, now: u64, ev: Ev, eq: &mut EventQ) {
        match ev {
            Ev::Sample => self.on_sample(now, eq),
            Ev::SyncTick { seq } => self.on_sync_tick(now, seq, eq),
            Ev::SyncTimeout { node, expected_seq } => {
                if self.nodes[node].last_sync_seq.unwrap_or(0) < expected_seq
                    && !self.nodes[node].is_gm
                {
                    self.nodes[node].servo.on_timeout();
                    self.obs.set(
                        now,
                        self.nodes[node].id_servo,
                        self.nodes[node].servo.state as usize as f64,
                    );
                }
            }
            Ev::PdelayTick { node, port, seq } => self.on_pdelay(now, node, port, seq, eq),
            Ev::ReleaseGroup {
                stream,
                frame_seq,
                dg_offset,
                payloads,
                total_frags,
            } => {
                self.on_release_group(now, stream, frame_seq, dg_offset, payloads, total_frags, eq);
            }
            Ev::TxDone { port_g, frame } => self.on_tx_done(now, port_g, frame, eq),
            Ev::ShaperWake { port_g } => self.try_start_tx(now, port_g, eq),
            Ev::Arrive {
                node,
                in_port,
                frame,
            } => self.on_arrive(now, node, in_port, frame, eq),
        }
    }

    fn on_sample(&mut self, now: u64, eq: &mut EventQ) {
        let gm_t = self.gm_time_ns(now);
        for ni in 0..self.nodes.len() {
            let off = (self.nodes[ni].clock.read(now) - gm_t) * 1e-9;
            self.note_offset(now, ni, off);
        }
        eq.push(now + self.sample_interval_ns, Ev::Sample);
    }

    fn note_offset(&mut self, now: u64, ni: usize, off_s: f64) {
        self.obs.set(now, self.nodes[ni].id_true_off, off_s);
        if now >= self.max_settle_ns && off_s.abs() > self.nodes[ni].max_abs_offset_s {
            self.nodes[ni].max_abs_offset_s = off_s.abs();
            self.nodes[ni].worst_offset_at_s = now as f64 * 1e-9;
        }
    }

    fn on_pdelay(&mut self, now: u64, node: usize, port: usize, seq: u32, eq: &mut EventQ) {
        let pg = self.port_global(node, port);
        if let (Some(peer), Some(pp), Some(li)) = (
            self.ports[pg].peer_node,
            self.ports[pg].peer_port,
            self.ports[pg].link_idx,
        ) {
            let link = &self.spec.links[li];
            let forward = link.a_node == self.spec.nodes[node].name
                && link.a_port == self.spec.nodes[node].ports[port].name;
            let d_ab = s_to_ns(link.delay_ab_s) as f64;
            let d_ba = s_to_ns(link.delay_ba_s) as f64;
            let (d1, d2) = if forward { (d_ab, d_ba) } else { (d_ba, d_ab) };
            let mean_ns = 0.5 * (d1 + d2);
            let nrr = self.nodes[peer].osc.rate() / self.nodes[node].osc.rate();
            self.ports[pg].mld_ns = mean_ns;
            self.ports[pg].nrr = nrr;
            self.ports[pg].as_capable = self.spec.gptp.as_capable_static
                || (mean_ns * 1e-9 <= self.spec.gptp.neighbor_prop_delay_thresh_s);
            let id_mld = self.ports[pg].id_mld;
            self.obs.set(now, id_mld, mean_ns * 1e-9);
            let _ = pp;
        }
        let next = s_to_ns(self.spec.gptp.pdelay_interval_s()).max(10_000_000);
        eq.push(
            now + next,
            Ev::PdelayTick {
                node,
                port,
                seq: seq + 1,
            },
        );
    }

    fn on_sync_tick(&mut self, now: u64, seq: u32, eq: &mut EventQ) {
        let Some(gm) = self.gm_node else { return };
        let origin_ns = self.nodes[gm].osc.read(now);
        self.send_sync_from(now, gm, seq, origin_ns, 0.0, 1.0, eq);
        eq.push(now + self.sync_interval_ns, Ev::SyncTick { seq: seq + 1 });
    }

    #[allow(clippy::too_many_arguments)]
    fn send_sync_from(
        &mut self,
        now: u64,
        node: usize,
        seq: u32,
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
        eq: &mut EventQ,
    ) {
        let Some(children) = self.gptp_children.get(&node).cloned() else {
            return;
        };
        for (lp, _child, _li) in children {
            let pg = self.port_global(node, lp);
            if !self.ports[pg].as_capable {
                continue;
            }
            let sync = QueuedFrame {
                bytes: SYNC_BYTES,
                queue: 7,
                vlan: 0,
                pcp: 7,
                kind: FrameKind::Sync {
                    seq,
                    origin_ns,
                    correction_ns,
                    rate_ratio,
                },
                hops_left: MAX_LOOP_HOPS,
                hop_idx: 0,
                route_id: usize::MAX,
            };
            self.enqueue(now, pg, sync, eq);
            let fu = QueuedFrame {
                bytes: FOLLOW_UP_BYTES,
                queue: 7,
                vlan: 0,
                pcp: 7,
                kind: FrameKind::FollowUp {
                    seq,
                    origin_ns,
                    correction_ns,
                    rate_ratio,
                },
                hops_left: MAX_LOOP_HOPS,
                hop_idx: 0,
                route_id: usize::MAX,
            };
            self.enqueue(now, pg, fu, eq);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_release_group(
        &mut self,
        now: u64,
        si: usize,
        frame_seq: u64,
        dg_offset: u32,
        payloads: Vec<u32>,
        total_frags: u32,
        eq: &mut EventQ,
    ) {
        let s = self.spec.streams[si].clone();
        if self.streams[si].route.is_empty() {
            return;
        }
        if dg_offset == 0 && now >= self.warmup_ns {
            self.streams[si].released_frames += 1;
            self.obs.set(
                now,
                self.streams[si].id_released,
                self.streams[si].released_frames as f64,
            );
        }
        let (src_node, src_port, _, _, _) = self.streams[si].route[0];
        let pg = self.port_global(src_node, src_port);
        let q =
            self.spec.nodes[src_node].ports[src_port].pcp_to_queue[(s.pcp as usize).min(7)].min(7);
        for (i, payload) in payloads.into_iter().enumerate() {
            let frags = fragment_sizes(payload, s.ip, s.mtu, true);
            for (fi, fsz) in frags.into_iter().enumerate() {
                let frame = QueuedFrame {
                    bytes: fsz,
                    queue: q,
                    vlan: s.vlan,
                    pcp: s.pcp,
                    kind: FrameKind::Data {
                        stream_idx: si,
                        frame_seq,
                        _dg_idx: dg_offset + i as u32,
                        _frag_idx: fi as u32,
                        total_frags,
                        release_ns: now,
                    },
                    hops_left: MAX_LOOP_HOPS,
                    hop_idx: 0,
                    route_id: si,
                };
                self.enqueue(now, pg, frame, eq);
            }
        }
    }

    fn enqueue(&mut self, now: u64, pg: usize, frame: QueuedFrame, eq: &mut EventQ) {
        let ni = self.ports[pg].node;
        let lp = self.ports[pg].local_port;
        let q = (frame.queue as usize).min(7);
        let is_ptp = !matches!(frame.kind, FrameKind::Data { .. });
        let fbytes = frame.bytes as u64;

        if !is_ptp {
            let qcap = self.spec.nodes[ni].ports[lp].queue_capacity_b[q].map(|v| v.round() as u64);
            let q_full = qcap.is_some_and(|c| self.ports[pg].q_bytes[q] + fbytes > c);
            let s_full = self.nodes[ni]
                .shared_cap_b
                .is_some_and(|c| self.nodes[ni].shared_used_b + fbytes > c);
            if q_full || s_full {
                self.ports[pg].q_drops[q] += 1;
                self.obs.set(
                    now,
                    self.ports[pg].id_q_drops[q],
                    self.ports[pg].q_drops[q] as f64,
                );
                if let FrameKind::Data {
                    stream_idx,
                    frame_seq,
                    total_frags,
                    release_ns,
                    ..
                } = frame.kind
                {
                    self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
                }
                return;
            }
            self.nodes[ni].shared_used_b += fbytes;
            if let Some(id_s) = self.nodes[ni].id_shared {
                self.obs.set(now, id_s, self.nodes[ni].shared_used_b as f64);
            }
        }

        self.ports[pg].q_bytes[q] += fbytes;
        self.ports[pg].q_max_bytes[q] =
            self.ports[pg].q_max_bytes[q].max(self.ports[pg].q_bytes[q]);
        self.ports[pg].queues[q].push_back(frame);
        self.obs.set(
            now,
            self.ports[pg].id_q_occ[q],
            self.ports[pg].q_bytes[q] as f64,
        );
        self.try_start_tx(now, pg, eq);
    }

    fn try_start_tx(&mut self, now: u64, pg: usize, eq: &mut EventQ) {
        if self.ports[pg].tx_busy {
            return;
        }
        // Strict priority: check queue 7 (including gPTP) down to 0.
        let mut pick = None;
        for q in (0..8).rev() {
            if let Some(front) = self.ports[pg].queues[q].front() {
                let is_ptp = !matches!(front.kind, FrameKind::Data { .. });
                if !is_ptp && !self.shaper_allows(now, pg, front.bytes + IFG_BYTES, eq) {
                    continue;
                }
                pick = Some(q);
                break;
            }
        }
        let Some(q) = pick else { return };
        let frame = self.ports[pg].queues[q].pop_front().unwrap();
        let fbytes = frame.bytes as u64;
        self.ports[pg].q_bytes[q] = self.ports[pg].q_bytes[q].saturating_sub(fbytes);
        self.ports[pg].q_frames[q] += 1;
        let is_ptp = !matches!(frame.kind, FrameKind::Data { .. });
        if !is_ptp {
            let ni = self.ports[pg].node;
            self.nodes[ni].shared_used_b = self.nodes[ni].shared_used_b.saturating_sub(fbytes);
            if let Some(id_s) = self.nodes[ni].id_shared {
                self.obs.set(now, id_s, self.nodes[ni].shared_used_b as f64);
            }
            if let Some(rate) = self.ports[pg].shaper_rate_bps {
                let wire = (frame.bytes + IFG_BYTES) as f64;
                self.ports[pg].shaper_tokens = (self.ports[pg].shaper_tokens - wire).max(0.0);
                let _ = rate;
            }
        }
        self.ports[pg].tx_busy = true;
        self.ports[pg].tx_bytes_total += (frame.bytes + IFG_BYTES) as u64;
        self.ports[pg].tx_frames_total += 1;
        self.obs.set(
            now,
            self.ports[pg].id_q_occ[q],
            self.ports[pg].q_bytes[q] as f64,
        );
        self.obs.set(now, self.ports[pg].id_tx_busy, 1.0);

        let wire_bits = (frame.bytes + IFG_BYTES) as f64 * 8.0;
        let ser_ns = (wire_bits / self.ports[pg].speed_bps.max(1.0) * 1e9).ceil() as u64;
        let tx_end = now + ser_ns;
        eq.push(
            tx_end,
            Ev::TxDone {
                port_g: pg,
                frame: frame.clone(),
            },
        );

        if let (Some(peer), Some(pp), Some(li)) = (
            self.ports[pg].peer_node,
            self.ports[pg].peer_port,
            self.ports[pg].link_idx,
        ) {
            let ni = self.ports[pg].node;
            let lp = self.ports[pg].local_port;
            let link = &self.spec.links[li];
            let forward = link.a_node == self.spec.nodes[ni].name
                && link.a_port == self.spec.nodes[ni].ports[lp].name;
            let prop_s = if forward {
                link.delay_ab_s
            } else {
                link.delay_ba_s
            };
            let phy_s = self.spec.nodes[ni].ports[lp].phy_tx_latency_s
                + self.spec.nodes[peer].ports[pp].phy_rx_latency_s;
            let is_cut = !is_ptp
                && self.spec.nodes[ni]
                    .bridge
                    .as_ref()
                    .is_some_and(|b| b.forwarding == ForwardingMode::CutThrough);
            let arrival_base = if is_cut {
                now + ((64.0 * 8.0 / self.ports[pg].speed_bps.max(1.0)) * 1e9).ceil() as u64
            } else {
                tx_end
            };
            let arrive_ns = arrival_base + s_to_ns(prop_s + phy_s);

            if !is_ptp && link.bit_error_rate > 0.0 {
                let p_err = 1.0 - (1.0 - link.bit_error_rate).powf(wire_bits);
                if self.nodes[ni].rng.unit() < p_err {
                    if let FrameKind::Data {
                        stream_idx,
                        frame_seq,
                        total_frags,
                        release_ns,
                        ..
                    } = frame.kind
                    {
                        self.mark_frag_lost(tx_end, stream_idx, frame_seq, total_frags, release_ns);
                    }
                    return;
                }
            }
            eq.push(
                arrive_ns,
                Ev::Arrive {
                    node: peer,
                    in_port: pp,
                    frame,
                },
            );
        }
    }

    fn shaper_allows(&mut self, now: u64, pg: usize, wire_bytes: u32, eq: &mut EventQ) -> bool {
        let Some(rate_bps) = self.ports[pg].shaper_rate_bps else {
            return true;
        };
        let dt_s = now.saturating_sub(self.ports[pg].shaper_last_ns) as f64 * 1e-9;
        self.ports[pg].shaper_last_ns = now;
        let refill = dt_s * rate_bps / 8.0;
        self.ports[pg].shaper_tokens =
            (self.ports[pg].shaper_tokens + refill).min(self.ports[pg].shaper_burst_b);
        let need = wire_bytes as f64;
        if self.ports[pg].shaper_tokens >= need {
            true
        } else {
            let wait_s = (need - self.ports[pg].shaper_tokens) * 8.0 / rate_bps.max(1.0);
            eq.push(now + s_to_ns(wait_s).max(1), Ev::ShaperWake { port_g: pg });
            false
        }
    }

    fn on_tx_done(&mut self, now: u64, pg: usize, _frame: QueuedFrame, eq: &mut EventQ) {
        self.ports[pg].tx_busy = false;
        self.obs.set(now, self.ports[pg].id_tx_busy, 0.0);
        self.try_start_tx(now, pg, eq);
    }

    fn on_arrive(
        &mut self,
        now: u64,
        node: usize,
        in_port: usize,
        mut frame: QueuedFrame,
        eq: &mut EventQ,
    ) {
        if now < s_to_ns(self.spec.nodes[node].ready_at_s()) {
            self.early_drops_by_node[node] += 1;
            if let FrameKind::Data {
                stream_idx,
                frame_seq,
                total_frags,
                release_ns,
                ..
            } = frame.kind
            {
                self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
            }
            return;
        }
        if frame.hops_left == 0 {
            if let FrameKind::Data {
                stream_idx,
                frame_seq,
                total_frags,
                release_ns,
                ..
            } = frame.kind
            {
                self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
            }
            return;
        }
        frame.hops_left -= 1;
        match frame.kind {
            FrameKind::Sync {
                seq,
                origin_ns,
                correction_ns,
                rate_ratio,
                ..
            } => {
                self.on_sync_arrive(
                    now,
                    node,
                    in_port,
                    seq,
                    origin_ns,
                    correction_ns,
                    rate_ratio,
                    eq,
                );
            }
            FrameKind::FollowUp {
                seq,
                origin_ns,
                correction_ns,
                rate_ratio,
            } => {
                self.on_follow_up_arrive(
                    now,
                    node,
                    in_port,
                    seq,
                    origin_ns,
                    correction_ns,
                    rate_ratio,
                    eq,
                );
            }
            FrameKind::Data {
                stream_idx,
                frame_seq,
                total_frags,
                release_ns,
                ..
            } => {
                if self.spec.nodes[node].bridge.is_some() {
                    self.forward_bridge(now, node, in_port, frame, eq);
                } else {
                    self.deliver_data(now, node, stream_idx, frame_seq, total_frags, release_ns);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_sync_arrive(
        &mut self,
        now: u64,
        node: usize,
        in_port: usize,
        seq: u32,
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
        eq: &mut EventQ,
    ) {
        let is_transparent = !self.nodes[node].gptp_member;
        if is_transparent {
            let fabric = s_to_ns(
                self.spec.nodes[node]
                    .bridge
                    .as_ref()
                    .map_or(0.0, |b| b.fabric_latency_s),
            );
            let _ = fabric;
            self.send_sync_from(now, node, seq, origin_ns, correction_ns, rate_ratio, eq);
            return;
        }
        let pg = self.port_global(node, in_port);
        let ser_ns = ((SYNC_BYTES + IFG_BYTES) as f64 * 8.0 / self.ports[pg].speed_bps.max(1.0)
            * 1e9)
            .round() as u64;
        let rx_sfd = now.saturating_sub(ser_ns);
        let nd = &mut self.nodes[node];
        let osc_in = nd.osc.stamp(rx_sfd, &mut nd.rng);
        let clk_in = nd.clock.stamp(rx_sfd, &mut nd.rng);
        nd.pending_sync_rx.insert(seq, (osc_in, clk_in, rx_sfd));
        let timeout_ns =
            self.sync_interval_ns * (self.spec.gptp.sync_receipt_timeout.max(1) as u64);
        eq.push(
            now + timeout_ns,
            Ev::SyncTimeout {
                node,
                expected_seq: seq,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn on_follow_up_arrive(
        &mut self,
        now: u64,
        node: usize,
        in_port: usize,
        seq: u32,
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
        eq: &mut EventQ,
    ) {
        if !self.nodes[node].gptp_member || self.nodes[node].is_gm {
            return;
        }
        let Some((_osc_in, clk_in, rx_sfd)) = self.nodes[node].pending_sync_rx.remove(&seq) else {
            return;
        };
        let pg = self.port_global(node, in_port);
        let (mld_ns, nrr) = (self.ports[pg].mld_ns, self.ports[pg].nrr);
        let rr_cum = rate_ratio * nrr;
        let gm_at_rx = origin_ns + correction_ns + rr_cum * mld_ns;
        let offset_ns = clk_in - gm_at_rx;
        let true_off_s = (self.nodes[node].clock.read(now) - self.gm_time_ns(now)) * 1e-9;

        self.nodes[node].syncs_received += 1;
        self.nodes[node].last_sync_ns = Some(now);
        self.nodes[node].last_sync_seq = Some(seq);
        self.nodes[node]
            .servo
            .on_sync(now, offset_ns * 1e-9, rr_cum);
        let step_frac = self.nodes[node].servo.offset_removed;
        let integral_ppm = self.nodes[node].servo.integral_ppm;
        self.nodes[node].clock.step(now, -step_frac * offset_ns);
        self.nodes[node].clock.set_adj(now, integral_ppm);

        self.obs
            .set(now, self.nodes[node].id_meas_off, offset_ns * 1e-9);
        self.obs.set(
            now,
            self.nodes[node].id_servo,
            self.nodes[node].servo.state as usize as f64,
        );
        self.obs.set(now, self.nodes[node].id_adj, integral_ppm);
        self.obs.set(
            now,
            self.nodes[node].id_syncs,
            self.nodes[node].syncs_received as f64,
        );
        self.note_offset(now, node, true_off_s);

        // Time-aware bridge forwards Sync/Follow_Up with exact residence-time correction.
        if self.spec.nodes[node].bridge.is_some() {
            let fabric_ns = s_to_ns(
                self.spec.nodes[node]
                    .bridge
                    .as_ref()
                    .map_or(0.0, |b| b.fabric_latency_s),
            );
            let tx_ns = now + fabric_ns;
            let res_ns = tx_ns.saturating_sub(rx_sfd) as f64;
            let new_corr = correction_ns + rr_cum * mld_ns + rr_cum * res_ns;
            self.send_sync_from(tx_ns, node, seq, origin_ns, new_corr, rr_cum, eq);
        }
    }

    fn forward_bridge(
        &mut self,
        now: u64,
        node: usize,
        in_port: usize,
        mut frame: QueuedFrame,
        eq: &mut EventQ,
    ) {
        let Some(b) = self.spec.nodes[node].bridge.clone() else {
            return;
        };
        let in_name = self.spec.nodes[node].ports[in_port].name.clone();
        let mut redirect_port: Option<usize> = None;
        for rule in &b.tcam_rules {
            if !rule.on_ports.is_empty() && !rule.on_ports.contains(&in_name) {
                continue;
            }
            if rule.vlan.is_some_and(|v| v != frame.vlan) {
                continue;
            }
            if rule.pcp.is_some_and(|p| p != frame.pcp) {
                continue;
            }
            match &rule.action {
                TcamAction::Drop => {
                    if let FrameKind::Data {
                        stream_idx,
                        frame_seq,
                        total_frags,
                        release_ns,
                        ..
                    } = frame.kind
                    {
                        self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
                    }
                    return;
                }
                TcamAction::Redirect { port } => {
                    if let Some((op, _)) = self.spec.nodes[node].port(port) {
                        redirect_port = Some(op);
                    }
                }
                TcamAction::Requeue { queue } => frame.queue = (*queue).min(7),
            }
        }
        let fabric_ns = s_to_ns(b.fabric_latency_s);
        if redirect_port.is_none() {
            if let FrameKind::Data {
                stream_idx,
                frame_seq,
                total_frags,
                release_ns,
                ..
            } = frame.kind
            {
                if let Some(decision) = crate::sim::mcast::resolve_bridge_fanout(
                    &self.spec.nodes[node],
                    &b,
                    in_port,
                    &self.spec.streams[stream_idx],
                ) {
                    self.multicast_replicated += decision.replicated;
                    self.multicast_dropped += decision.dropped;
                    if decision.egress_ports.is_empty() {
                        self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
                        return;
                    }
                    for op in decision.egress_ports {
                        let pg = self.port_global(node, op);
                        let mut fcopy = frame.clone();
                        fcopy.hop_idx += 1;
                        self.enqueue(now + fabric_ns, pg, fcopy, eq);
                    }
                    return;
                }
            }
        }
        let out_port = if let Some(rp) = redirect_port {
            rp
        } else if let Some(hop) = self
            .mcast_routes
            .get(frame.route_id)
            .and_then(|r| r.get(frame.hop_idx + 1))
        {
            frame.hop_idx += 1;
            hop.1
        } else {
            return;
        };
        if !self.spec.nodes[node].ports[out_port]
            .vlans
            .contains(&frame.vlan)
        {
            if let FrameKind::Data {
                stream_idx,
                frame_seq,
                total_frags,
                release_ns,
                ..
            } = frame.kind
            {
                self.mark_frag_lost(now, stream_idx, frame_seq, total_frags, release_ns);
            }
            return;
        }
        let pg = self.port_global(node, out_port);
        self.enqueue(now + fabric_ns, pg, frame, eq);
    }

    fn deliver_data(
        &mut self,
        now: u64,
        node: usize,
        si: usize,
        frame_seq: u64,
        total_frags: u32,
        release_ns: u64,
    ) {
        if release_ns < self.warmup_ns {
            return;
        }
        let rx_ns = s_to_ns(self.spec.nodes[node].rx_processing_s);
        let done_ns = now + rx_ns;
        let lat_ns = done_ns.saturating_sub(release_ns);
        let entry = self.streams[si]
            .frame_frags_seen
            .entry(frame_seq)
            .or_insert((0, total_frags, 0, false));
        entry.0 += 1;
        entry.2 = entry.2.max(lat_ns);
        if entry.0 >= entry.1 && !entry.3 {
            let max_lat = entry.2;
            self.streams[si].delivered_frames += 1;
            self.streams[si].latencies_ns.push(max_lat);
            self.obs.set(
                done_ns,
                self.streams[si].id_delivered,
                self.streams[si].delivered_frames as f64,
            );
            self.obs
                .set(done_ns, self.streams[si].id_last_lat, max_lat as f64 * 1e-9);
            if let Some(dl) = self.spec.streams[si].deadline_s {
                if max_lat > s_to_ns(dl) {
                    self.streams[si].deadline_misses += 1;
                    self.streams[si]
                        .first_bad_at_s
                        .get_or_insert(done_ns as f64 * 1e-9);
                    self.obs.set(
                        done_ns,
                        self.streams[si].id_misses,
                        self.streams[si].deadline_misses as f64,
                    );
                }
            }
            self.obs.record_event(
                done_ns,
                "frameDone",
                format!("{}.{}", self.spec.system, self.spec.nodes[node].name),
                &self.spec.streams[si].name,
                0,
                Some(format!("lat_ns={max_lat}")),
            );
            self.streams[si].frame_frags_seen.remove(&frame_seq);
        }
    }

    fn mark_frag_lost(
        &mut self,
        now: u64,
        si: usize,
        frame_seq: u64,
        total_frags: u32,
        release_ns: u64,
    ) {
        if release_ns < self.warmup_ns {
            return;
        }
        let entry = self.streams[si]
            .frame_frags_seen
            .entry(frame_seq)
            .or_insert((0, total_frags, 0, false));
        if !entry.3 {
            entry.3 = true;
            self.streams[si].lost_frames += 1;
            self.streams[si]
                .first_bad_at_s
                .get_or_insert(now as f64 * 1e-9);
            self.obs.set(
                now,
                self.streams[si].id_lost,
                self.streams[si].lost_frames as f64,
            );
        }
    }

    fn finish(&self) -> RunSummary {
        let streams: Vec<StreamSummary> = self
            .spec
            .streams
            .iter()
            .zip(&self.streams)
            .map(|(s, rt)| {
                let mut lats = rt.latencies_ns.clone();
                lats.sort_unstable();
                let (min_s, mean_s, p99_s, max_s) = if lats.is_empty() {
                    (None, None, None, None)
                } else {
                    let sum: u128 = lats.iter().map(|&v| v as u128).sum();
                    let p99_idx = ((lats.len() - 1) * 99) / 100;
                    (
                        Some(lats[0] as f64 * 1e-9),
                        Some((sum as f64 / lats.len() as f64) * 1e-9),
                        Some(lats[p99_idx] as f64 * 1e-9),
                        Some(*lats.last().unwrap() as f64 * 1e-9),
                    )
                };
                let path = rt
                    .route
                    .iter()
                    .map(|&(u, lp, _, _, _)| {
                        format!(
                            "{}.{}",
                            self.spec.nodes[u].name, self.spec.nodes[u].ports[lp].name
                        )
                    })
                    .collect();
                StreamSummary {
                    name: s.name.clone(),
                    talker: s.from_node.clone(),
                    listener: s.to_node.clone(),
                    path,
                    frames_released: rt.released_frames,
                    frames_delivered: rt.delivered_frames,
                    frames_lost: rt.lost_frames,
                    deadline_s: s.deadline_s,
                    deadline_misses: rt.deadline_misses,
                    latency_min_s: min_s,
                    latency_mean_s: mean_s,
                    latency_p99_s: p99_s,
                    latency_max_s: max_s,
                    multicast_group: s.group.clone(),
                }
            })
            .collect();

        let clocks: Vec<ClockSummary> = self
            .spec
            .nodes
            .iter()
            .zip(&self.nodes)
            .enumerate()
            .map(|(ni, (ns, rt))| {
                let first_pg = (!ns.ports.is_empty()).then_some(self.port_base[ni]);
                ClockSummary {
                    node: ns.name.clone(),
                    is_grandmaster: rt.is_gm,
                    gptp_member: rt.gptp_member,
                    drift_ppm: rt.drift_ppm_used,
                    servo_state: rt.servo.state.as_str().into(),
                    syncs_received: rt.syncs_received,
                    last_sync_s: rt.last_sync_ns.map(|t| t as f64 * 1e-9),
                    max_abs_offset_after_settle_s: rt.max_abs_offset_s,
                    mean_link_delay_s: first_pg.map(|pg| self.ports[pg].mld_ns * 1e-9),
                    neighbor_rate_ratio: first_pg.map(|pg| self.ports[pg].nrr),
                    pdelay_lost: 0,
                }
            })
            .collect();

        let ports: Vec<PortSummary> = self
            .ports
            .iter()
            .map(|p| {
                let ns = &self.spec.nodes[p.node];
                let ps = &ns.ports[p.local_port];
                let path = format!("{}.{}.{}", self.spec.system, ns.name, ps.name);
                let util = if self.spec.duration_s > 0.0 && p.speed_bps > 0.0 {
                    (p.tx_bytes_total as f64 * 8.0) / (self.spec.duration_s * p.speed_bps)
                } else {
                    0.0
                };
                let queues = (0..8)
                    .map(|q| QueueSummary {
                        path: format!("{path}.q{q}"),
                        max_occupancy_b: p.q_max_bytes[q] as f64,
                        frames: p.q_frames[q],
                        drops: p.q_drops[q],
                    })
                    .collect();
                PortSummary {
                    path,
                    speed_bps: p.speed_bps,
                    utilization: util,
                    tx_frames: p.tx_frames_total,
                    queues,
                    pdelay: p.peer_node.map(|_| PortPdelaySummary {
                        mean_link_delay_s: p.mld_ns * 1e-9,
                        neighbor_rate_ratio: p.nrr,
                        as_capable: p.as_capable,
                    }),
                }
            })
            .collect();

        let settle_s = self.max_settle_ns as f64 * 1e-9;
        let (domain_clocks, cross_domain) =
            crate::sim::domains::simulate_multi_domain(&self.spec, settle_s);
        let management = crate::sim::mcu::simulate_management_cpus(&self.spec);
        let (mipi_channels, pipelines) =
            crate::sim::pipeline::simulate_mipi_and_pipelines(&self.spec);
        let startup =
            crate::sim::lifecycle::summarize_startup(&self.spec, &self.early_drops_by_node);
        let services = crate::sim::lifecycle::simulate_someip_services(&self.spec);

        let mut requirements = Vec::new();
        let mut all_pass = true;
        for req in &self.spec.requirements {
            match req {
                RequirementSpec::SyncAccuracy {
                    id, max_offset_s, ..
                } => {
                    let worst = self
                        .nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, n)| n.gptp_member)
                        .max_by(|a, b| a.1.max_abs_offset_s.total_cmp(&b.1.max_abs_offset_s));
                    let (val, fail) = match worst {
                        Some((ni, n)) if n.max_abs_offset_s > *max_offset_s => (
                            n.max_abs_offset_s,
                            Some(Failure {
                                state: format!(
                                    "{}.{}.clock.trueOffsetFromGm",
                                    self.spec.system, self.spec.nodes[ni].name
                                ),
                                at_s: n.worst_offset_at_s,
                            }),
                        ),
                        Some((_, n)) => (n.max_abs_offset_s, None),
                        None => (0.0, None),
                    };
                    let status = if fail.is_none() {
                        Verdict::Pass
                    } else {
                        all_pass = false;
                        Verdict::Fail
                    };
                    requirements.push(RequirementVerdict {
                        id: id.clone(),
                        status,
                        measured: format!("{:.3} us", val * 1e6),
                        limit: format!("{:.3} us", max_offset_s * 1e6),
                        failure: fail,
                    });
                }
                RequirementSpec::DomainSyncAccuracy {
                    id,
                    domain,
                    max_offset_s,
                    ..
                } => {
                    let worst =
                        domain_clocks
                            .iter()
                            .filter(|d| d.domain == *domain)
                            .max_by(|a, b| {
                                a.max_abs_offset_after_settle_s
                                    .total_cmp(&b.max_abs_offset_after_settle_s)
                            });
                    let val = worst.map_or(0.0, |w| w.max_abs_offset_after_settle_s);
                    let ok = val <= *max_offset_s;
                    if !ok {
                        all_pass = false;
                    }
                    requirements.push(RequirementVerdict {
                        id: id.clone(),
                        status: if ok { Verdict::Pass } else { Verdict::Fail },
                        measured: format!("{:.3} us ({domain})", val * 1e6),
                        limit: format!("{:.3} us", max_offset_s * 1e6),
                        failure: (!ok).then(|| Failure {
                            state: format!("{}.{domain}.trueOffsetFromGm", self.spec.system),
                            at_s: self.spec.duration_s,
                        }),
                    });
                }
                RequirementSpec::CrossDomainAccuracy {
                    id,
                    node,
                    from_domain,
                    to_domain,
                    max_error_s,
                    ..
                } => {
                    let hit = cross_domain
                        .iter()
                        .find(|c| c.node == *node && c.from == *from_domain && c.to == *to_domain);
                    let val = hit.map_or(f64::INFINITY, |c| c.max_abs_error_after_settle_s);
                    let ok = val <= *max_error_s;
                    if !ok {
                        all_pass = false;
                    }
                    requirements.push(RequirementVerdict {
                        id: id.clone(),
                        status: if ok { Verdict::Pass } else { Verdict::Fail },
                        measured: format!("{:.3} us", val * 1e6),
                        limit: format!("{:.3} us", max_error_s * 1e6),
                        failure: (!ok).then(|| Failure {
                            state: format!(
                                "{}.{node}.{from_domain}_to_{to_domain}",
                                self.spec.system
                            ),
                            at_s: self.spec.duration_s,
                        }),
                    });
                }
                RequirementSpec::StreamDeadline {
                    id,
                    stream,
                    max_loss_ratio,
                } => {
                    let idx = self.spec.streams.iter().position(|s| &s.name == stream);
                    let Some(si) = idx else {
                        all_pass = false;
                        requirements.push(RequirementVerdict {
                            id: id.clone(),
                            status: Verdict::Fail,
                            measured: "missing stream".into(),
                            limit: format!("loss <= {max_loss_ratio}"),
                            failure: None,
                        });
                        continue;
                    };
                    let rt = &self.streams[si];
                    let loss_ratio = if rt.released_frames > 0 {
                        rt.lost_frames as f64 / rt.released_frames as f64
                    } else {
                        0.0
                    };
                    let ok = rt.deadline_misses == 0 && loss_ratio <= *max_loss_ratio;
                    if !ok {
                        all_pass = false;
                    }
                    requirements.push(RequirementVerdict {
                        id: id.clone(),
                        status: if ok { Verdict::Pass } else { Verdict::Fail },
                        measured: format!("lost={}, misses={}", rt.lost_frames, rt.deadline_misses),
                        limit: format!(
                            "loss <= {max_loss_ratio}, deadline {}",
                            self.spec.streams[si]
                                .deadline_s
                                .map_or("none".into(), |d| format!("{:.3} ms", d * 1e3))
                        ),
                        failure: (!ok).then(|| Failure {
                            state: format!("{}.{stream}.framesLost", self.spec.system),
                            at_s: rt.first_bad_at_s.unwrap_or(self.spec.duration_s),
                        }),
                    });
                }
                RequirementSpec::PipelineDeadline {
                    id,
                    pipeline,
                    max_overrun_drops,
                } => {
                    let hit = pipelines.iter().find(|p| p.name == *pipeline);
                    let drops = hit.map_or(u64::MAX, |p| p.overrun_drops);
                    let ok = hit.is_some() && drops <= *max_overrun_drops;
                    if !ok {
                        all_pass = false;
                    }
                    requirements.push(RequirementVerdict {
                        id: id.clone(),
                        status: if ok { Verdict::Pass } else { Verdict::Fail },
                        measured: format!("overrun_drops={drops}"),
                        limit: format!("overrun_drops <= {max_overrun_drops}"),
                        failure: (!ok).then(|| Failure {
                            state: format!("{}.{pipeline}.overrunDrops", self.spec.system),
                            at_s: self.spec.duration_s,
                        }),
                    });
                }
            }
        }

        RunSummary {
            system: self.spec.system.clone(),
            duration_s: self.spec.duration_s,
            warmup_s: self.spec.warmup_s,
            seed: self.spec.seed,
            trace_level: self.spec.trace_level,
            events: self.events_run,
            states: self.obs.states.len(),
            streams,
            clocks,
            cross_domain,
            ports,
            management,
            mipi_channels,
            pipelines,
            startup,
            services,
            multicast_replicated: self.multicast_replicated,
            multicast_dropped: self.multicast_dropped,
            requirements,
            status: if all_pass {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
            warnings: self.warnings.clone(),
        }
    }
}

fn build_gptp_tree(
    _spec: &NetSpec,
    adj: &AdjList,
    gm: Option<usize>,
) -> BTreeMap<usize, Vec<(usize, usize, usize)>> {
    let mut children: BTreeMap<usize, Vec<(usize, usize, usize)>> = BTreeMap::new();
    let Some(root) = gm else { return children };
    let mut visited = BTreeSet::new();
    let mut q = VecDeque::new();
    visited.insert(root);
    q.push_back(root);
    while let Some(u) = q.pop_front() {
        for &(v, lp, _rp, li) in &adj[u] {
            if visited.insert(v) {
                children.entry(u).or_default().push((lp, v, li));
                q.push_back(v);
            }
        }
    }
    children
}

fn release_groups(s: &crate::spec::StreamSpec) -> Vec<(u64, Vec<u32>)> {
    let bytes = s.bytes_per_frame.round().max(1.0) as u64;
    let pay = s.udp_payload_b.round().max(1.0) as u64;
    let window_ns = s.period_s * s.active_fraction * 1e9;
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
    match s.pattern {
        TxPattern::SingleBurst => vec![(0, split(bytes))],
        TxPattern::Paced => {
            let d = split(bytes);
            let n = d.len().max(1) as f64;
            d.into_iter()
                .enumerate()
                .map(|(i, p)| ((i as f64 * window_ns / n).round() as u64, vec![p]))
                .collect()
        }
        TxPattern::PerLineBurst => {
            let lines = s.lines_per_frame.max(1) as u64;
            (0..lines)
                .map(|j| {
                    let lb = bytes / lines + u64::from(j < bytes % lines);
                    (
                        (j as f64 * window_ns / lines as f64).round() as u64,
                        split(lb),
                    )
                })
                .filter(|(_, d)| !d.is_empty())
                .collect()
        }
    }
}
