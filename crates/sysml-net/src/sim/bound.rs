//! Burst-alignment bounds (PLAN P2): how far each egress queue can fill when the talkers'
//! bursts line up, without running the simulator.
//!
//! The analysis uses the simulator's own setup ([`NetSim::new`]): the same routes (shortest or
//! allocated), the same multicast trees and flooding, the same frame sizes after IP
//! fragmentation, the same PCP-to-queue maps, link speeds, PHY, cable and fabric latencies and
//! NIC shapers. For every egress port and queue it bounds the bytes waiting there, in two cases:
//!
//! - **modelled phases** (`backlog_b`): talkers synchronised by gPTP release on their modelled
//!   `phase`, each within the `SyncAccuracy` budget (`maxOffset`) of the grandmaster's time;
//!   one talker's streams are always locked to each other. This is the steady state.
//! - **worst alignment** (`worst_backlog_b`): every talker's clock free, so the bursts of
//!   different talkers may line up in the worst way. This covers start-up before the clocks
//!   settle, lost sync, and talkers without gPTP.
//!
//! The method is network calculus on the exact release pattern. Stream `i` releases bytes
//! `R_i(x)` (each datagram group as one step, in wire bytes: frames plus preamble and gap). At a
//! port its bytes arrive no earlier than `R_i(t - Dmin_i)` and no later than `R_i(s - Dmax_i)`,
//! where `[Dmin_i, Dmax_i]` is its delay range from the release to the queue: host transmit
//! processing, sync budget, and per upstream hop the PHY, cable and fabric latency and the
//! upstream queue's delay bound (so bounds are solved hop by hop until they settle). Bytes from
//! one ingress link also arrive no faster than that link (`C_l·τ` plus one frame) and its
//! NIC shaper, if any. The backlog of queue `q` is bounded by the backlog of all queues `>= q`:
//!
//! `B = sup_{s<=t} Σ_l min(U_l(t) - L_l(s), α_l(t-s)) - C·(t-s)` plus one lower-priority frame
//! (no preemption) and a gPTP allowance,
//!
//! with `U_l`/`L_l` the earliest/latest arrivals of the streams entering through link `l` and
//! `C` the port's rate (the shaper's rate on a shaped NIC). With modelled phases the supremum is
//! taken exactly over one hyperperiod; with free phases each talker's contribution over a
//! window `τ` is its worst window (`W(τ)`), which is the critical instant. The bound in frame
//! bytes (what the simulator's `occupancy` counts) scales the wire bytes by the largest
//! frame's share. The delay bound of a byte in queue `q` adds the higher queues' arrivals
//! while it waits.
//!
//! Not covered: credit-based and time-aware shapers in bridges (the simulator runs strict
//! priority), and multicast groups that overflow a bridge's `multicastEntries` table (flooded
//! there by the simulator, counted here only along the group's tree).

use std::collections::BTreeMap;

use super::*;
use crate::check::{Finding, Severity};
use crate::spec::PacketEdit;

/// The bounds of one egress queue.
#[derive(Debug, Clone, Serialize)]
pub struct QueueBound {
    /// `<system>.<node>.<port>`.
    pub port: String,
    pub queue: u8,
    /// The simulator's state path of the queue (`<system>.<node>.egress[<port>].queues[<q>]`).
    pub queue_path: String,
    /// Streams in this queue (a multicast group's members together).
    pub streams: Vec<String>,
    /// Ingress links (or the node itself, for a talker) that feed the queue.
    pub inputs: usize,
    /// Talkers whose streams share the queue.
    pub talkers: usize,
    /// The port's rate (the NIC shaper's rate when it has one), bit/s.
    pub rate_bps: f64,
    /// Average and active-window rates of the queue's streams on the wire, bit/s.
    pub avg_bps: f64,
    pub active_bps: f64,
    /// Backlog bound in frame bytes, modelled phases.
    pub backlog_b: f64,
    /// Delay bound through this queue (waiting plus transmission), modelled phases.
    pub delay_s: f64,
    /// Backlog bound in frame bytes, worst alignment.
    pub worst_backlog_b: f64,
    pub worst_delay_s: f64,
    /// `capacity` of the queue, if the model gives one.
    pub capacity_b: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct BurstReport {
    pub queues: Vec<QueueBound>,
    pub findings: Vec<Finding>,
    /// Assumptions the analysis had to make (unbounded distributions, skipped streams).
    pub notes: Vec<String>,
}

/// Bound every egress queue of `spec` and report overload, convergence and overflow.
pub fn burst_bounds(spec: &NetSpec) -> Result<BurstReport, String> {
    let mut quiet = spec.clone();
    quiet.sim.trace_level = TraceLevel::Summary;
    let sim = NetSim::new(quiet)?;
    Ok(sim.burst_report())
}

/// The gPTP frames a port may carry back to back: Sync and Follow_Up per domain, a Pdelay_Req, and the
/// Pdelay_Resp and Pdelay_Resp_Follow_Up answering the neighbour's.
const PTP_SYNC_FRAMES: f64 = 2.0;
const PTP_PDELAY_FRAMES: f64 = 3.0;
/// Upper bound on a gPTP frame on the wire (the largest, Follow_Up with the 802.1AS TLV, is
/// 90 B plus 20 B preamble and gap).
const PTP_FRAME_WIRE_B: f64 = 128.0;
/// Preamble, SFD and inter-frame gap.
const WIRE_EXTRA_B: f64 = 20.0;
/// Hyperperiods longer than this, or with more releases, are analysed with free phases.
const MAX_HYPERPERIOD_NS: f64 = 10e9;
const MAX_STEPS: usize = 200_000;

/// One released flow: a unicast stream, or a multicast group / broadcast released once.
struct Flow {
    names: Vec<String>,
    talker: usize,
    pcp: u8,
    period: f64,
    phase: f64,
    /// Release steps in one period: (offset ns, wire bytes).
    steps: Vec<(f64, f64)>,
    total: f64,
    active: f64,
    /// Largest frame (frame bytes, excl. preamble and gap).
    max_frame: f64,
    /// Host transmit processing range (ns).
    tx: (f64, f64),
    /// Its talker follows a gPTP domain.
    synced: bool,
    /// How far a synchronised talker may be off, when a requirement says so (ns).
    eps: Option<f64>,
    /// The gPTP domain its talker releases on.
    time_domain: usize,
    /// Egress ports, parents first: (port, the upstream egress port).
    hops: Vec<(usize, Option<usize>)>,
}

impl Flow {
    fn rate_bps(&self) -> f64 {
        self.total * 8e9 / self.period
    }
    fn wire_max(&self) -> f64 {
        self.max_frame + WIRE_EXTRA_B
    }
}

/// A queue aggregate's result for one mode.
#[derive(Clone, Copy, Default)]
struct Qb {
    wire: f64,
    frame: f64,
    delay: f64,
}

impl Qb {
    const UNBOUNDED: Qb = Qb {
        wire: f64::INFINITY,
        frame: f64::INFINITY,
        delay: f64::INFINITY,
    };
}

/// What enters one (port, queue >= q) aggregate through one input.
struct Input {
    /// Upstream egress port; `None`: released by this node.
    from: Option<usize>,
    /// (flow, Dmin, Dmax) in ns.
    flows: Vec<(usize, f64, f64)>,
}

/// Arrival limit of an input: `min(rate·τ, σ + ρ·τ) + frame`, bytes/ns.
#[derive(Clone, Copy)]
struct Alpha {
    rate: f64,
    shaper: Option<(f64, f64)>,
    frame: f64,
}

impl Alpha {
    const NONE: Alpha = Alpha {
        rate: f64::INFINITY,
        shaper: None,
        frame: 0.0,
    };
    fn at(&self, tau: f64) -> f64 {
        let mut a = self.rate * tau;
        if let Some((s, r)) = self.shaper {
            a = a.min(s + r * tau);
        }
        a + self.frame
    }
    /// Where the curve's slope changes, and where it reaches `c`.
    fn kinks(&self, c: f64, out: &mut Vec<f64>) {
        let inv = |rate: f64, base: f64| {
            if rate > 0.0 && rate.is_finite() {
                Some((c - base) / rate)
            } else {
                None
            }
        };
        out.extend(inv(self.rate, self.frame));
        if let Some((s, r)) = self.shaper {
            out.extend(inv(r, s + self.frame));
            if self.rate > r {
                out.push(s / (self.rate - r));
            }
        }
    }
}

/// Range (lo, hi) of a distribution; `None` when it has no upper bound.
fn dist_range(d: &Dist) -> Option<(f64, f64)> {
    let (lo, hi) = match d.kind {
        DistKind::Fixed => (d.mean, d.mean),
        DistKind::Uniform => ((d.mean - d.spread).max(Seconds(0.0)), d.mean + d.spread),
        DistKind::Normal | DistKind::Exponential => (Seconds(0.0), Seconds(f64::INFINITY)),
    };
    let hi = if d.bound > Seconds(0.0) {
        hi.min(d.bound)
    } else {
        hi
    };
    hi.is_finite().then_some((lo.as_ns(), hi.as_ns()))
}

/// Smallest common multiple of the periods (ns), allowing each period to be off by a part in
/// 10^4 (a 30 fps period written `0.033333 [s]` is not exactly a third of 100 ms).
fn hyperperiod(periods: &[f64]) -> Option<f64> {
    let pmax = periods.iter().cloned().fold(0.0, f64::max);
    if pmax <= 0.0 {
        return None;
    }
    let kmax = (MAX_HYPERPERIOD_NS / pmax).floor() as u64;
    (1..=kmax.max(1)).map(|k| k as f64 * pmax).find(|h| {
        periods
            .iter()
            .all(|p| (h - (h / p).round() * p).abs() <= 1e-4 * h)
    })
}

/// A period fitted to the hyperperiod `h` (`h / n`), and how far the real period slides away
/// from it over `run_ns`.
fn fit(h: f64, p: f64, run_ns: f64) -> (f64, f64) {
    let n = (h / p).round().max(1.0);
    let drift = (h - n * p).abs();
    (h / n, drift * (run_ns / h).ceil())
}

/// Piecewise-constant nondecreasing function: (x, value from x on).
struct Steps(Vec<(f64, f64)>);

impl Steps {
    /// Value at `x` (right-continuous); 0 before the first step.
    fn at(&self, x: f64) -> f64 {
        let i = self.0.partition_point(|&(t, _)| t <= x);
        if i == 0 {
            0.0
        } else {
            self.0[i - 1].1
        }
    }
}

/// Cumulative steps of `(time, bytes)` points.
fn cumulate(mut pts: Vec<(f64, f64)>) -> Steps {
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
    let mut acc = 0.0;
    for (t, b) in pts {
        acc += b;
        match out.last_mut() {
            Some(last) if last.0 == t => last.1 = acc,
            _ => out.push((t, acc)),
        }
    }
    Steps(out)
}

/// Max of `h(τ) = Σ_l min(c_l, α_l(τ)) - C·τ` over `[lo, hi]`; concave, so the ends and the
/// kinks are enough.
fn cell_max(c: &[f64], alpha: &[Alpha], rate: f64, lo: f64, hi: f64, kinks: &mut Vec<f64>) -> f64 {
    let h = |tau: f64| -> f64 {
        c.iter()
            .zip(alpha)
            .map(|(c, a)| c.min(a.at(tau)))
            .sum::<f64>()
            - rate * tau
    };
    kinks.clear();
    for (cl, a) in c.iter().zip(alpha) {
        a.kinks(*cl, kinks);
    }
    let mut best = h(lo).max(h(hi));
    for &k in kinks.iter() {
        if k > lo && k < hi {
            best = best.max(h(k));
        }
    }
    best
}

/// Whether frames may leave this bridge by another port or queue than their route and PCP say.
fn chooses_egress_or_queue(b: &Bridge) -> bool {
    b.l2.is_some()
        || b.tcam.iter().any(|r| {
            let as_it_was = |e: &PacketEdit| {
                !matches!(
                    e,
                    PacketEdit::Vlan(_)
                        | PacketEdit::Pcp(_)
                        | PacketEdit::Untag
                        | PacketEdit::Bytes { .. }
                )
            };
            !matches!(r.action, TcamAction::Drop | TcamAction::Count)
                || !r.edits.iter().all(as_it_was)
        })
}

impl NetSim {
    /// See the module documentation.
    fn burst_report(&self) -> BurstReport {
        let mut notes = Vec::new();
        // The analysis follows each stream's route and its PCP's queue. One bridge that decides
        // otherwise changes the load of every queue behind it, so no bound would be safe.
        let own: Vec<String> = self
            .spec
            .nodes
            .iter()
            .filter(|n| n.bridge.as_ref().is_some_and(chooses_egress_or_queue))
            .map(|n| format!("{}.{}", self.spec.system, n.name))
            .collect();
        if !own.is_empty() {
            return BurstReport {
                notes: vec![format!(
                    "no queue bounds: {} choose(s) the egress port or queue by L2 tables or TCAM rules, which this analysis does not follow; use the simulated queue peaks",
                    own.join(", ")
                )],
                ..Default::default()
            };
        }
        if self
            .spec
            .nodes
            .iter()
            .flat_map(|n| &n.ports)
            .any(|p| p.cell_size_b.is_some() || p.max_frames.is_some())
        {
            notes.push(
                "analytic queue backlogs are byte-exact; simulated queues apply configured cell_size_b and/or max_frames limits"
                    .into(),
            );
        }
        let flows = self.bound_flows(&mut notes);
        let steady = self.solve(&flows, false, &mut notes);
        let worst = self.solve(&flows, true, &mut notes);
        let periods: Vec<f64> = flows.iter().map(|f| f.period).collect();
        if let Some(h) = hyperperiod(&periods) {
            let hour = 3600e9;
            let worst = periods
                .iter()
                .map(|&p| fit(h, p, hour).1)
                .fold(0.0, f64::max);
            if worst > 0.0 {
                notes.push(format!(
                    "the stream periods are not exact multiples of one another: their phases slide {:.1} µs per hour against the {:.1} ms hyperperiod; the modelled-phase bounds hold for runs of sim.duration ({} s), and over long enough operation the worst alignment applies",
                    worst / 1e3,
                    h / 1e6,
                    self.spec.sim.duration_s
                ));
            }
        }
        let mut report = BurstReport {
            notes,
            ..Default::default()
        };
        let mut keys: Vec<(usize, u8)> = steady.keys().copied().collect();
        keys.sort();
        for (p, q) in keys {
            let port = &self.ports[p];
            let mine: Vec<&Flow> = flows
                .iter()
                .filter(|f| {
                    f.hops.iter().any(|h| h.0 == p) && port.pcp_to_queue[f.pcp as usize] == q
                })
                .collect();
            if mine.is_empty() {
                continue;
            }
            let mut streams: Vec<String> = mine.iter().flat_map(|f| f.names.clone()).collect();
            streams.sort();
            let mut ins: Vec<Option<usize>> = mine
                .iter()
                .filter_map(|f| f.hops.iter().find(|h| h.0 == p).map(|h| h.1))
                .collect();
            ins.sort();
            ins.dedup();
            let mut talkers: Vec<usize> = mine.iter().map(|f| f.talker).collect();
            talkers.sort();
            talkers.dedup();
            let (s, w) = (steady[&(p, q)], worst.get(&(p, q)).copied());
            let w = w.unwrap_or(Qb::UNBOUNDED);
            // The worst-alignment bound holds for any phases, the modelled ones included.
            let s = Qb {
                wire: s.wire.min(w.wire),
                frame: s.frame.min(w.frame),
                delay: s.delay.min(w.delay),
            };
            report.queues.push(QueueBound {
                port: self.model_port(p),
                queue: q,
                queue_path: format!("{}.queues[{q}]", port.path),
                streams,
                inputs: ins.len(),
                talkers: talkers.len(),
                rate_bps: self.port_rate(p) * 8e9,
                avg_bps: mine.iter().map(|f| f.rate_bps()).sum(),
                active_bps: mine.iter().map(|f| f.total * 8e9 / f.active).sum(),
                backlog_b: s.frame,
                delay_s: s.delay / 1e9,
                worst_backlog_b: w.frame,
                worst_delay_s: w.delay / 1e9,
                capacity_b: port.cap_b[q as usize].map(|c| c as f64),
            });
        }
        report.findings = self.burst_findings(&flows, &report.queues);
        report
    }

    fn model_port(&self, p: usize) -> String {
        let port = &self.ports[p];
        format!(
            "{}.{}.{}",
            self.spec.system, self.nodes[port.node].name, port.name
        )
    }

    /// The port's service rate (bytes/ns): the link, or the NIC shaper's rate below it.
    fn port_rate(&self, p: usize) -> f64 {
        let port = &self.ports[p];
        let link = port.speed_bps / 8e9;
        match &port.shaper {
            Some(s) => link.min(s.rate_bps / 8e9),
            None => link,
        }
    }

    /// gPTP frames' long-term rate on a port (bytes/ns).
    fn ptp_rate(&self) -> f64 {
        let per_sync: f64 = self
            .gptp
            .domains
            .iter()
            .map(|d| PTP_SYNC_FRAMES * PTP_FRAME_WIRE_B / d.sync_interval_ns.max(1) as f64)
            .sum();
        let interval = self
            .nodes
            .iter()
            .flat_map(|n| &n.pdelay)
            .map(|p| p.interval_ns)
            .min()
            .unwrap_or_else(|| {
                s_to_ns(Seconds(
                    2f64.powi(self.spec.gptp.profile.log_pdelay_req_interval),
                ))
                .max(1)
            });
        let per_pdelay = 3.0 * PTP_FRAME_WIRE_B / interval as f64;
        per_sync + per_pdelay
    }

    /// How far clocks of the domain may be apart (ns), when a requirement limits it.
    fn sync_budget(&self, dom: usize) -> Option<f64> {
        self.spec
            .requirements
            .iter()
            .filter_map(|r| match r {
                RequirementSpec::SyncAccuracy {
                    max_offset_s,
                    domain,
                    ..
                } if *domain == dom => Some(max_offset_s.as_ns()),
                _ => None,
            })
            .reduce(f64::max)
    }

    fn bound_flows(&self, notes: &mut Vec<String>) -> Vec<Flow> {
        let mut out = Vec::new();
        for (si, s) in self.streams.iter().enumerate() {
            if matches!(s.mcast, Some((_, false))) {
                continue;
            }
            let Some(hops) = self.flow_hops(si) else {
                notes.push(format!(
                    "{}.{}: flooded into a loop; its load is unbounded and not counted",
                    self.spec.system, s.name
                ));
                continue;
            };
            let (steps, max_frame) = wire_steps(s);
            let total = steps.iter().map(|x| x.1).sum();
            let host = &self.nodes[s.talker].host;
            let tx = dist_range(&host.tx_processing).unwrap_or_else(|| {
                notes.push(format!(
                    "{}.{}.host.txProcessing has no bound; the analysis used its mean",
                    self.spec.system, self.nodes[s.talker].name
                ));
                let m = host.tx_processing.mean * 1e9;
                (m.0, m.0)
            });
            let t = &self.spec.streams[s.spec_ix].traffic;
            let talker = &self.nodes[s.talker];
            out.push(Flow {
                names: self
                    .members(si)
                    .iter()
                    .map(|&m| self.streams[m].name.clone())
                    .collect(),
                talker: s.talker,
                pcp: s.pcp,
                period: s.period_local_ns,
                phase: s.phase_local_ns,
                steps,
                total,
                active: (s.period_local_ns * t.active_fraction).max(1.0),
                max_frame: max_frame as f64,
                tx,
                synced: talker.app().member,
                eps: self
                    .sync_budget(talker.app_domain)
                    .filter(|_| talker.app().member),
                time_domain: talker.app_domain,
                hops,
            });
        }
        out
    }

    /// The egress ports a flow's frames pass, parents first; `None` if flooding loops.
    fn flow_hops(&self, si: usize) -> Option<Vec<(usize, Option<usize>)>> {
        let s = &self.streams[si];
        let Some((g, _)) = s.mcast else {
            let r = &self.routes[s.route as usize];
            return Some(
                r.iter()
                    .enumerate()
                    .map(|(i, &p)| (p as usize, (i > 0).then(|| r[i - 1] as usize)))
                    .collect(),
            );
        };
        let m = &self.multicast.groups[g as usize];
        let mut out: Vec<(usize, Option<usize>)> =
            m.first_ports.iter().map(|&p| (p as usize, None)).collect();
        let mut seen: Vec<usize> = vec![s.talker];
        let mut i = 0;
        while i < out.len() {
            let e = out[i].0;
            i += 1;
            let Some(peer) = self.ports[e].peer else {
                continue;
            };
            let n = self.ports[peer].node;
            if self.nodes[n].bridge.is_none() {
                continue;
            }
            if seen.contains(&n) {
                if m.flood {
                    return None;
                }
                continue;
            }
            seen.push(n);
            let base = self.nodes[n].port_base;
            let count = self.spec.nodes[n].ports.len();
            for (y, port) in self.ports.iter().enumerate().skip(base).take(count) {
                let wanted = if m.flood {
                    y != peer && port.peer.is_some()
                } else {
                    m.below.contains_key(&(y as u32))
                };
                if wanted {
                    out.push((y, Some(e)));
                }
            }
        }
        Some(out)
    }

    /// Fixed point of the per-queue bounds: delays feed the downstream delay ranges.
    fn solve(
        &self,
        flows: &[Flow],
        worst: bool,
        notes: &mut Vec<String>,
    ) -> HashMap<(usize, u8), Qb> {
        let mut res: HashMap<(usize, u8), Qb> = HashMap::new();
        // What a queue's bound was computed from, in the round before.
        let mut last: HashMap<(usize, u8), Vec<(f64, f64)>> = HashMap::new();
        for pass in 0..12 {
            let ranges = self.delay_ranges(flows, &res, worst);
            let mut next = HashMap::new();
            let mut keys: Vec<(usize, u8)> = Vec::new();
            for f in flows {
                for &(p, _) in &f.hops {
                    keys.push((p, self.ports[p].pcp_to_queue[f.pcp as usize]));
                }
            }
            keys.sort();
            keys.dedup();
            for (p, q) in keys {
                let from: Vec<(f64, f64)> = (0..flows.len())
                    .filter_map(|fi| ranges.get(&(fi, p)).copied())
                    .collect();
                let bound = match res.get(&(p, q)) {
                    Some(b) if last.get(&(p, q)) == Some(&from) => Some(*b),
                    _ => self.queue_bound(flows, &ranges, p, q, worst),
                };
                if let Some(b) = bound {
                    next.insert((p, q), b);
                    last.insert((p, q), from);
                }
            }
            let settled = next.len() == res.len()
                && next.iter().all(|(k, b)| {
                    res.get(k).is_some_and(|o| {
                        (o.delay - b.delay).abs() <= 1.0 && (o.wire - b.wire).abs() <= 1.0
                    })
                });
            res = next;
            if settled {
                return res;
            }
            if pass == 11 {
                notes.push(format!(
                    "the {} bounds did not settle (cyclic dependency between queues); reported after 12 rounds",
                    if worst { "worst-alignment" } else { "modelled-phase" }
                ));
            }
        }
        res
    }

    /// (flow, port) -> (Dmin, Dmax) in ns, from release to the port's queue.
    fn delay_ranges(
        &self,
        flows: &[Flow],
        res: &HashMap<(usize, u8), Qb>,
        worst: bool,
    ) -> HashMap<(usize, usize), (f64, f64)> {
        let mut out = HashMap::new();
        for (fi, f) in flows.iter().enumerate() {
            let e = if worst { 0.0 } else { f.eps.unwrap_or(0.0) };
            for &(p, parent) in &f.hops {
                let r = match parent {
                    None => (f.tx.0 - e, f.tx.1 + e),
                    Some(u) => {
                        let (lo, hi) = out[&(fi, u)];
                        let up = &self.ports[u];
                        let peer = up.peer.expect("hop over a cabled port");
                        let lat = (up.phy_tx_ns + up.prop_ns + self.ports[peer].phy_rx_ns) as f64;
                        let fab = self.nodes[self.ports[p].node]
                            .bridge
                            .as_ref()
                            .map(|b| {
                                dist_range(&b.fabric_latency).unwrap_or((
                                    b.fabric_latency.mean.as_ns(),
                                    b.fabric_latency.mean.as_ns(),
                                ))
                            })
                            .unwrap_or((0.0, 0.0));
                        let q = up.pcp_to_queue[f.pcp as usize];
                        let d = res.get(&(u, q)).map_or(0.0, |b| b.delay);
                        (lo + lat + fab.0, hi + d + lat + fab.1 + 2.0)
                    }
                };
                out.insert((fi, p), r);
            }
        }
        out
    }

    /// The bound of queue `q` at port `p` (all queues >= q together).
    fn queue_bound(
        &self,
        flows: &[Flow],
        ranges: &HashMap<(usize, usize), (f64, f64)>,
        p: usize,
        q: u8,
        worst: bool,
    ) -> Option<Qb> {
        let port = &self.ports[p];
        let qof = |f: &Flow| port.pcp_to_queue[f.pcp as usize];
        let at_port = |f: &Flow| f.hops.iter().find(|h| h.0 == p).map(|h| h.1);
        let mut inputs: BTreeMap<Option<usize>, Input> = BTreeMap::new();
        let (mut blocking, mut max_frame) = (0.0f64, 0.0f64);
        let (mut hi_sigma, mut hi_rate) = (0.0, 0.0);
        for (fi, f) in flows.iter().enumerate() {
            let Some(from) = at_port(f) else { continue };
            let fq = qof(f);
            if fq < q {
                blocking = blocking.max(f.wire_max());
                continue;
            }
            let (lo, hi) = ranges[&(fi, p)];
            if !hi.is_finite() {
                return Some(Qb::UNBOUNDED);
            }
            if fq > q {
                hi_sigma += f.total + f.rate_bps() / 8e9 * (hi - lo);
                hi_rate += f.rate_bps() / 8e9;
            }
            max_frame = max_frame.max(f.max_frame);
            inputs
                .entry(from)
                .or_insert_with(|| Input {
                    from,
                    flows: Vec::new(),
                })
                .flows
                .push((fi, lo, hi));
        }
        if inputs.is_empty() {
            return None;
        }
        let ptp_rate = self.ptp_rate();
        let rate = self.port_rate(p) - ptp_rate;
        let rho: f64 = inputs
            .values()
            .flat_map(|i| &i.flows)
            .map(|&(fi, ..)| flows[fi].rate_bps() / 8e9)
            .sum();
        if rho >= rate {
            return Some(Qb::UNBOUNDED);
        }
        let ins: Vec<&Input> = inputs.values().collect();
        let alpha: Vec<Alpha> = ins.iter().map(|i| self.input_alpha(flows, i)).collect();
        // One lower-priority frame in transmission; a shaped NIC also holds a frame back until
        // the bucket has its tokens.
        let shaped = if port.shaper.is_some() {
            max_frame + WIRE_EXTRA_B
        } else {
            0.0
        };
        let ptp_frames = PTP_SYNC_FRAMES * self.gptp.domains.len() as f64 + PTP_PDELAY_FRAMES;
        let extra = blocking + shaped + ptp_frames * PTP_FRAME_WIRE_B;
        // Busy period bound: every flow at most one period's bytes plus its rate over τ + jitter.
        let sigma: f64 = ins
            .iter()
            .flat_map(|i| &i.flows)
            .map(|&(fi, lo, hi)| flows[fi].total + flows[fi].rate_bps() / 8e9 * (hi - lo))
            .sum();
        let horizon = (sigma + extra) / (rate - rho) + 1.0;
        // Independent clocks: one per talker; in the steady state one per gPTP domain.
        let domain = |f: &Flow| -> usize {
            if !worst && f.eps.is_some() {
                usize::MAX - f.time_domain
            } else {
                f.talker
            }
        };
        let mut doms: Vec<usize> = ins
            .iter()
            .flat_map(|i| &i.flows)
            .map(|&(fi, ..)| domain(&flows[fi]))
            .collect();
        doms.sort();
        doms.dedup();
        let locked = if doms.len() == 1 {
            self.locked_backlog(flows, &ins, &alpha, rate, horizon)
        } else {
            None
        };
        let wire = locked
            .unwrap_or_else(|| self.free_backlog(flows, &ins, &alpha, rate, horizon, &domain))
            + extra;
        let frame = wire * max_frame / (max_frame + WIRE_EXTRA_B);
        let delay = if hi_rate < rate {
            (wire + hi_sigma) / (rate - hi_rate)
        } else {
            f64::INFINITY
        };
        Some(Qb { wire, frame, delay })
    }

    /// Arrival limit of an input: the upstream link and its NIC shaper.
    fn input_alpha(&self, flows: &[Flow], i: &Input) -> Alpha {
        let Some(u) = i.from else {
            return Alpha::NONE;
        };
        let up = &self.ports[u];
        let frame = flows
            .iter()
            .filter(|f| f.hops.iter().any(|h| h.0 == u))
            .map(|f| f.wire_max())
            .fold(PTP_FRAME_WIRE_B, f64::max);
        Alpha {
            rate: up.speed_bps / 8e9,
            shaper: up
                .shaper
                .as_ref()
                .map(|s| (s.burst_bits / 8.0, s.rate_bps / 8e9)),
            frame,
        }
    }

    /// Modelled phases: the exact supremum over one hyperperiod. `None` when the hyperperiod
    /// is too long to enumerate.
    fn locked_backlog(
        &self,
        flows: &[Flow],
        ins: &[&Input],
        alpha: &[Alpha],
        rate: f64,
        horizon: f64,
    ) -> Option<f64> {
        let periods: Vec<f64> = ins
            .iter()
            .flat_map(|i| &i.flows)
            .map(|&(fi, ..)| flows[fi].period)
            .collect();
        let h = hyperperiod(&periods)?;
        let run = self.spec.sim.duration_s * 1e9;
        let dmax = ins
            .iter()
            .flat_map(|i| &i.flows)
            .map(|x| x.2.abs().max(x.1.abs()))
            .fold(0.0, f64::max);
        let pmax = periods.iter().cloned().fold(0.0, f64::max);
        let w0 = ((dmax + pmax) / h).ceil() * h + h;
        let (from, to) = (w0 - h - dmax - 2.0 * pmax, w0 + h + horizon + pmax);
        let mut count = 0usize;
        let mut ups = Vec::new();
        let mut lows = Vec::new();
        for i in ins {
            let (mut u, mut l) = (Vec::new(), Vec::new());
            for &(fi, lo, hi) in &i.flows {
                let f = &flows[fi];
                let (period, slide) = fit(h, f.period, run.0);
                let k0 = ((from - f.phase) / period).floor() as i64;
                let k1 = ((to - f.phase) / period).ceil() as i64;
                for k in k0..=k1 {
                    for &(off, b) in &f.steps {
                        let x = f.phase + k as f64 * period + off;
                        u.push((x + lo - slide, b));
                        l.push((x + hi + slide, b));
                    }
                }
                count += 2 * f.steps.len() * (k1 - k0 + 1).max(0) as usize;
            }
            if count > MAX_STEPS {
                return None;
            }
            ups.push(cumulate(u));
            lows.push(cumulate(l));
        }
        // Earliest arrivals, limited by each input's link: ramps, not steps.
        let ramps: Vec<Ramp> = ups
            .iter()
            .zip(alpha)
            .map(|(u, a)| ramp(u, a.rate, a.frame))
            .collect();
        Some(largest_backlog(
            &ramps,
            &lows,
            alpha,
            rate,
            (w0, w0 + h),
            horizon,
        ))
    }

    /// Free phases between clock domains: each (input, domain) contributes its worst window.
    fn free_backlog(
        &self,
        flows: &[Flow],
        ins: &[&Input],
        alpha: &[Alpha],
        rate: f64,
        horizon: f64,
        domain: &dyn Fn(&Flow) -> usize,
    ) -> f64 {
        // W per input: the sum of its domains' worst windows, as steps over τ.
        let mut ws: Vec<Steps> = Vec::new();
        for i in ins {
            let mut by_dom: BTreeMap<usize, Vec<(usize, f64, f64)>> = BTreeMap::new();
            for &x in &i.flows {
                by_dom.entry(domain(&flows[x.0])).or_default().push(x);
            }
            let run = self.spec.sim.duration_s * 1e9;
            let parts: Vec<Steps> = by_dom
                .values()
                .map(|fs| worst_window(flows, fs, horizon, run.0))
                .collect();
            ws.push(sum_steps(parts));
        }
        let mut xs: Vec<f64> = ws.iter().flat_map(|s| s.0.iter().map(|p| p.0)).collect();
        xs.push(0.0);
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        xs.retain(|&x| x <= horizon);
        let mut best = 0.0f64;
        let mut c = vec![0.0; ins.len()];
        let mut kinks = Vec::new();
        for (j, &t0) in xs.iter().enumerate() {
            let t1 = xs.get(j + 1).copied().unwrap_or(horizon);
            for (ci, w) in ws.iter().enumerate() {
                c[ci] = w.at(t0);
            }
            best = best.max(cell_max(&c, alpha, rate, t0, t1, &mut kinks));
        }
        best
    }

    fn burst_findings(&self, flows: &[Flow], queues: &[QueueBound]) -> Vec<Finding> {
        let unused_phases = phases_note(flows);
        let mut out = self.overloads(flows);
        for q in queues.iter().filter(|q| q.backlog_b.is_finite()) {
            out.extend(self.convergence(q));
            out.extend(self.queue_overflow(q, unused_phases));
        }
        for n in 0..self.nodes.len() {
            out.extend(self.shared_overflow(n, queues, unused_phases));
        }
        out
    }

    /// The port with this model path.
    fn port_at(&self, path: &str) -> usize {
        (0..self.ports.len())
            .find(|&x| self.model_port(x) == path)
            .unwrap_or(0)
    }

    /// `link_overload`: ports asked for more than their rate, over all their queues.
    fn overloads(&self, flows: &[Flow]) -> Vec<Finding> {
        let mut out = Vec::new();
        let mut ports: Vec<usize> = flows
            .iter()
            .flat_map(|f| f.hops.iter().map(|h| h.0))
            .collect();
        ports.sort();
        ports.dedup();
        for p in ports {
            let avg: f64 = flows
                .iter()
                .filter(|f| f.hops.iter().any(|h| h.0 == p))
                .map(|f| f.rate_bps())
                .sum::<f64>()
                + self.ptp_rate() * 8e9;
            let cap = self.port_rate(p) * 8e9;
            if avg >= cap {
                out.push(self.burst_finding(
                    "link_overload",
                    Severity::Error,
                    p,
                    format!(
                        "{} sends {:.1} Mbit/s on average into {:.1} Mbit/s: the queues grow without bound",
                        self.model_port(p),
                        avg / 1e6,
                        cap / 1e6
                    ),
                ));
            }
        }
        out
    }

    /// `coherent_burst_backlog`: streams meet in this queue, and what that costs at most.
    fn convergence(&self, q: &QueueBound) -> Option<Finding> {
        (q.inputs > 1 || q.talkers > 1).then(|| {
            self.burst_finding(
                    "coherent_burst_backlog",
                    Severity::Info,
                    self.port_at(&q.port),
                    format!(
                        "{} queue {}: {} ({} inputs) converge; backlog <= {:.1} kB, delay <= {:.3} ms (worst alignment {:.1} kB, {:.3} ms)",
                        q.port,
                        q.queue,
                        q.streams.join(", "),
                        q.inputs,
                        q.backlog_b / 1e3,
                        q.delay_s * 1e3,
                        q.worst_backlog_b / 1e3,
                        q.worst_delay_s * 1e3
                    ),
            )
        })
    }

    /// `buffer_overflow_risk` of a queue with a limit of its own.
    fn queue_overflow(&self, q: &QueueBound, unused_phases: &str) -> Option<Finding> {
        let cap = q.capacity_b?;
        let (sev, what) = if q.backlog_b > cap {
            (
                Severity::Error,
                format!("backlog bound {:.1} kB{unused_phases}", q.backlog_b / 1e3),
            )
        } else if q.worst_backlog_b > cap {
            (
                        Severity::Warning,
                        format!(
                            "with the bursts aligned the worst way (start-up, lost sync) the bound is {:.1} kB",
                            q.worst_backlog_b / 1e3
                        ),
                    )
        } else {
            return None;
        };
        Some(self.burst_finding(
            "buffer_overflow_risk",
            sev,
            self.port_at(&q.port),
            format!(
                "{} queue {} holds {:.1} kB; {what} ({})",
                q.port,
                q.queue,
                cap / 1e3,
                q.streams.join(", ")
            ),
        ))
    }

    /// The largest (backlog, worst-case backlog) of each port of a node.
    fn port_backlogs<'q>(
        &self,
        n: usize,
        queues: &'q [QueueBound],
    ) -> BTreeMap<&'q str, (f64, f64)> {
        let mut per_port: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
        for q in queues
            .iter()
            .filter(|q| self.ports[self.port_at(&q.port)].node == n)
        {
            let e = per_port.entry(&q.port).or_insert((0.0, 0.0));
            e.0 = e.0.max(q.backlog_b);
            e.1 = e.1.max(q.worst_backlog_b);
        }
        per_port
    }

    /// `buffer_overflow_risk` of the buffer that a node's ports share. Per port, the bound of its
    /// lowest data queue covers all of them.
    fn shared_overflow(
        &self,
        n: usize,
        queues: &[QueueBound],
        unused_phases: &str,
    ) -> Option<Finding> {
        let (sys, node) = (&self.spec.system, &self.nodes[n]);
        let cap = node.shared_cap? as f64;
        let per_port = self.port_backlogs(n, queues);
        let one = per_port.values().map(|v| v.0).fold(0.0, f64::max);
        let sum: f64 = per_port.values().map(|v| v.0).sum();
        let wsum: f64 = per_port.values().map(|v| v.1).sum();
        let (sev, what) = if one > cap {
            (
                Severity::Error,
                format!(
                    "one port's backlog bound is {:.1} kB{unused_phases}",
                    one / 1e3
                ),
            )
        } else if sum > cap {
            (
                Severity::Warning,
                format!(
                    "the ports' backlog bounds add up to {:.1} kB if they peak together",
                    sum / 1e3
                ),
            )
        } else if wsum > cap {
            (
                    Severity::Warning,
                    format!(
                        "with the bursts aligned the worst way (start-up, lost sync) the ports' bounds add up to {:.1} kB",
                        wsum / 1e3
                    ),
                )
        } else {
            return None;
        };
        let elements = vec![format!("{sys}.{}", node.name)];
        let allowed = node
            .bridge
            .as_ref()
            .and_then(|b| b.allow.iter().find(|a| a.check == "buffer_overflow_risk"))
            .map(|a| a.reason.clone());
        Some(Finding {
            check: "buffer_overflow_risk".into(),
            message: format!(
                "{sys}.{}: shared buffer {:.1} kB; {what}",
                node.name,
                cap / 1e3
            ),
            elements,
            allowed,
            severity: sev,
        })
    }

    /// A finding on an egress port; the port, its bridge or its link may allow the check.
    fn burst_finding(&self, check: &str, severity: Severity, p: usize, message: String) -> Finding {
        let port = &self.ports[p];
        let node = &self.spec.nodes[port.node];
        let pspec = &node.ports[p - self.nodes[port.node].port_base];
        let link = self.spec.links.iter().find(|l| {
            let here = (port.node, p - self.nodes[port.node].port_base);
            l.a == here || l.b == here
        });
        let mut elements = vec![self.model_port(p)];
        if let Some(l) = link {
            elements.push(format!("{}.{}", self.spec.system, l.name));
        }
        if node.bridge.is_some() {
            elements.push(format!("{}.{}", self.spec.system, node.name));
        }
        let allowed = pspec
            .allow
            .iter()
            .chain(node.bridge.iter().flat_map(|b| b.allow.iter()))
            .chain(link.into_iter().flat_map(|l| l.allow.iter()))
            .find(|a| a.check == check)
            .map(|a| a.reason.clone());
        Finding {
            check: check.into(),
            message,
            elements,
            allowed,
            severity,
        }
    }
}

/// The most bytes of `fs` (one clock domain, one input) that can arrive within any window of
/// length τ, as steps over τ up to `horizon`.
fn worst_window(flows: &[Flow], fs: &[(usize, f64, f64)], horizon: f64, run_ns: f64) -> Steps {
    // One talker's flows on one input: earliest and latest arrival offsets over all of them.
    let lo = fs.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
    let mut jit = fs.iter().map(|x| x.2).fold(f64::NEG_INFINITY, f64::max) - lo;
    // Releases over one domain hyperperiod plus the horizon; without one, each flow on its own.
    let periods: Vec<f64> = fs.iter().map(|x| flows[x.0].period).collect();
    let Some(span) = hyperperiod(&periods) else {
        return sum_steps(
            fs.iter()
                .map(|x| worst_window(flows, &[*x], horizon, run_ns))
                .collect(),
        );
    };
    let mut rel: Vec<(f64, f64)> = Vec::new();
    for &(fi, ..) in fs {
        let f = &flows[fi];
        let (period, slide) = fit(span, f.period, run_ns);
        jit = jit.max(fs.iter().map(|x| x.2).fold(f64::NEG_INFINITY, f64::max) - lo + 2.0 * slide);
        let n = ((span + horizon + jit) / period).ceil() as i64 + 1;
        for k in 0..n {
            for &(off, b) in &f.steps {
                rel.push((f.phase.rem_euclid(period) + k as f64 * period + off, b));
            }
        }
        if rel.len() > MAX_STEPS {
            break;
        }
    }
    rel.sort_by(|a, b| a.0.total_cmp(&b.0));
    // (window needed, bytes) for each start within one span and each later release.
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let starts = rel.partition_point(|r| r.0 < rel.first().map_or(0.0, |r| r.0) + span);
    for a in 0..starts {
        let mut acc = 0.0;
        for r in &rel[a..] {
            let need = (r.0 - rel[a].0 - jit).max(0.0);
            if need > horizon {
                break;
            }
            acc += r.1;
            pts.push((need, acc));
        }
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (x, v) in pts {
        match out.last_mut() {
            Some(last) if v <= last.1 => {}
            Some(last) if last.0 == x => last.1 = v,
            _ => out.push((x, v)),
        }
    }
    Steps(out)
}

/// Pointwise sum of step functions.
fn sum_steps(parts: Vec<Steps>) -> Steps {
    let mut xs: Vec<f64> = parts.iter().flat_map(|s| s.0.iter().map(|p| p.0)).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    Steps(
        xs.iter()
            .map(|&x| (x, parts.iter().map(|s| s.at(x)).sum()))
            .collect(),
    )
}

/// Piecewise-linear nondecreasing function: segments (start, value at start, slope).
struct Ramp(Vec<(f64, f64, f64)>);

impl Ramp {
    /// (value, slope) at `t`; 0 before the first segment.
    fn at(&self, t: f64) -> (f64, f64) {
        let i = self.0.partition_point(|s| s.0 <= t);
        if i == 0 {
            return (0.0, 0.0);
        }
        let (x, v, g) = self.0[i - 1];
        (v + g * (t - x), g)
    }
}

/// The earliest arrivals `U` through a link of `rate` bytes/ns (plus one frame in flight):
/// `Ū(t) = min(U(t), min_{x_k <= t} U(x_k-) + frame + rate·(t - x_k))`. A burst released at
/// once reaches the next queue no faster than the link carries it.
fn ramp(u: &Steps, rate: f64, frame: f64) -> Ramp {
    if !rate.is_finite() {
        return Ramp(u.0.iter().map(|&(x, v)| (x, v, 0.0)).collect());
    }
    let mut out = Vec::with_capacity(u.0.len() * 2);
    let mut m = f64::INFINITY; // min over jumps so far of U(x_k-) - rate·x_k
    let mut prev = 0.0;
    for (k, &(x, v)) in u.0.iter().enumerate() {
        m = m.min(prev - rate * x);
        let start = (frame + rate * x + m).min(v);
        if start < v {
            out.push((x, start, rate));
            let end = (v - frame - m) / rate;
            let next = u.0.get(k + 1).map_or(f64::INFINITY, |n| n.0);
            if end < next {
                out.push((end, v, 0.0));
            }
        } else {
            out.push((x, v, 0.0));
        }
        prev = v;
    }
    Ramp(out)
}

#[derive(Clone, Copy)]
struct Rect {
    s0: f64,
    s1: f64,
    t0: f64,
    t1: f64,
}

impl Rect {
    /// More than [`rect_max`] can give here: the inputs' own limits are left out. Up to `s1` the
    /// arrivals only add; after it the backlog drains, along a convex curve.
    fn at_most(&self, a: &[f64], g: &[f64], lv: &[f64], rate: f64) -> f64 {
        let at = |t: f64| {
            let arrived = (0..a.len()).map(|l| (a[l] + g[l] * (t - self.t0) - lv[l]).max(0.0));
            arrived.sum::<f64>() - rate * (t - self.s1).max(0.0)
        };
        at(self.t1).max(at(self.s1.clamp(self.t0, self.t1)))
    }
}

/// The largest backlog of a busy period that starts between `w0` and `w1`: over all starts `s`
/// and ends `t`, what may have arrived by `t` less what surely had by `s`, less what was sent.
fn largest_backlog(
    ramps: &[Ramp],
    lows: &[Steps],
    alpha: &[Alpha],
    rate: f64,
    (w0, w1): (f64, f64),
    horizon: f64,
) -> f64 {
    // s cells: between consecutive L jumps within [w0, w1).
    let jumps = lows.iter().flat_map(|s| s.0.iter().map(|p| p.0));
    let inside = jumps.filter(|&x| x >= w0 && x < w1);
    let sx = sorted(inside.chain([w0, w1]));
    // t cells: between breakpoints of any ramp.
    let breaks = ramps.iter().flat_map(|r| r.0.iter().map(|p| p.0));
    let tx = sorted(breaks.filter(|&x| x >= w0 && x <= w1 + horizon));
    let arrivals = |t: f64| {
        ramps
            .iter()
            .map(move |r| r.at(t))
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    // The arrivals of every input at every breakpoint, looked up once.
    let (at_tx, slope_tx): (Vec<Vec<f64>>, Vec<Vec<f64>>) = tx.iter().map(|&t| arrivals(t)).unzip();
    let utot = |t: f64| arrivals(t).0.iter().sum::<f64>();
    // Suffix max of Ū_tot(t) - C·t over the breakpoints, to skip s cells that cannot win.
    let mut suffix = vec![f64::NEG_INFINITY; tx.len() + 1];
    for k in (0..tx.len()).rev() {
        suffix[k] = suffix[k + 1].max(at_tx[k].iter().sum::<f64>() - rate * tx[k]);
    }
    let mut lines = Vec::new();
    let mut best = 0.0f64;
    for w in sx.windows(2) {
        let (a, b) = (w[0], w[1]);
        let lval: Vec<f64> = lows.iter().map(|l| l.at(a)).collect();
        let ltot: f64 = lval.iter().sum();
        let k = tx.partition_point(|&x| x < b);
        if utot(b).max(suffix[k] + rate * b) - ltot <= best {
            continue;
        }
        let first = tx.partition_point(|&x| x <= a);
        let last = first + tx[first..].partition_point(|&x| x < b + horizon);
        let end = utot(b + horizon) - rate * horizon;
        let (av, gv) = arrivals(a);
        let cells = (first..last).map(|k| (tx[k], &at_tx[k], &slope_tx[k]));
        for (j, (t0, av, gv)) in std::iter::once((a, &av, &gv)).chain(cells).enumerate() {
            let next = first + j;
            // No later end can win either.
            if t0 >= b && j > 0 && end.max(suffix[next - 1] + rate * b) - ltot < best - 1e-3 {
                break;
            }
            let t1 = if next < last { tx[next] } else { b + horizon };
            let cell = Rect {
                s0: a,
                s1: b,
                t0,
                t1,
            };
            if cell.at_most(av, gv, &lval, rate) < best - 1e-3 {
                continue;
            }
            best = best.max(rect_max(av, gv, &lval, alpha, rate, cell, &mut lines));
        }
    }
    best
}

/// Max over `s` in `[s0, s1]`, `t` in `[t0, t1]`, `s <= t` of
/// `Σ_l min(a_l + g_l·(t - t0) - L_l, α_l(t - s)) - C·(t - s)`. The function is concave and
/// piecewise linear, so its maximum is at a vertex: an intersection of two of the lines where
/// a piece changes, or of such a line and the cell's edges.
fn rect_max(
    a: &[f64],
    g: &[f64],
    lv: &[f64],
    alpha: &[Alpha],
    rate: f64,
    r: Rect,
    lines: &mut Vec<(f64, f64, f64)>,
) -> f64 {
    let h = |s: f64, t: f64| -> f64 {
        let tau = t - s;
        (0..a.len())
            .map(|l| {
                (a[l] + g[l] * (t - r.t0) - lv[l])
                    .max(0.0)
                    .min(alpha[l].at(tau))
            })
            .sum::<f64>()
            - rate * tau
    };
    // Lines A·s + B·t = D.
    lines.clear();
    lines.extend([
        (1.0, 0.0, r.s0),
        (1.0, 0.0, r.s1),
        (0.0, 1.0, r.t0),
        (0.0, 1.0, r.t1),
        (-1.0, 1.0, 0.0),
    ]);
    for l in 0..a.len() {
        let al = alpha[l];
        if !al.rate.is_finite() {
            continue;
        }
        let base = a[l] - g[l] * r.t0 - lv[l];
        lines.push((al.rate, g[l] - al.rate, al.frame - base));
        lines.push((0.0, g[l], -base)); // where the arrivals reach L
        if let Some((sig, rho)) = al.shaper {
            lines.push((rho, g[l] - rho, sig + al.frame - base));
            if al.rate > rho {
                lines.push((-1.0, 1.0, sig / (al.rate - rho)));
            }
        }
    }
    let eps = 1e-6;
    let mut best = f64::NEG_INFINITY;
    for i in 0..lines.len() {
        for j in i + 1..lines.len() {
            let (a1, b1, d1) = lines[i];
            let (a2, b2, d2) = lines[j];
            let det = a1 * b2 - a2 * b1;
            if det.abs() < 1e-12 {
                continue;
            }
            let s = (d1 * b2 - d2 * b1) / det;
            let t = (a1 * d2 - a2 * d1) / det;
            if s < r.s0 - eps || s > r.s1 + eps || t < r.t0 - eps || t > r.t1 + eps || s > t + eps {
                continue;
            }
            let (s, t) = (s.clamp(r.s0, r.s1), t.clamp(r.t0, r.t1));
            best = best.max(h(s.min(t), t));
        }
    }
    best
}

/// In order, each once.
fn sorted(points: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut points: Vec<f64> = points.collect();
    points.sort_by(f64::total_cmp);
    points.dedup();
    points
}

/// What a stream puts on the wire: (offset, bytes) of each group of datagrams, and its largest frame.
fn wire_steps(s: &super::StreamRt) -> (Vec<(f64, f64)>, u32) {
    let mut steps = Vec::new();
    let mut max_frame = 0u32;
    for (off, dgrams) in &s.plan.groups {
        let mut wire = 0.0;
        for &pay in dgrams {
            for f in fragment_sizes(pay, s.ip, s.mtu, s.vlan) {
                wire += f as f64 + WIRE_EXTRA_B;
                max_frame = max_frame.max(f);
            }
        }
        steps.push((*off, wire));
    }
    (steps, max_frame)
}

/// What to add to a finding when the phases would matter but may not be used.
fn phases_note(flows: &[Flow]) -> &'static str {
    if phases_unused(flows) {
        "; the streams' phases do not count here, because no SyncAccuracy requirement limits \
             how far the clocks are apart"
    } else {
        ""
    }
}

/// Whether talkers on gPTP time have different phases that no sync budget lets the bound use.
fn phases_unused(flows: &[Flow]) -> bool {
    let mut free = flows.iter().filter(|f| f.synced && f.eps.is_none());
    let first = free.next().map(|f| f.phase);
    free.any(|f| Some(f.phase) != first)
}
