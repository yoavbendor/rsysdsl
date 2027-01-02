//! gPTP domains: each has its own grandmaster, tree and profile, and every node keeps one
//! disciplined clock per domain it takes part in, on the oscillator of the clock (its main one or
//! one tied to a port) behind the port that domain reaches it by. Nothing
//! couples the domains: a node in several records the difference between its clocks, which is
//! what merging logs offline has to go by.
//!
//! Peer delay belongs to the link, not to a domain (802.1AS-2020 11.2.17): each link end measures
//! it once, for the first domain that uses the link, and all domains use the result.

use super::*;
use crate::net::vocabulary::net_vocabulary::SyncLost;

/// A node's clock and gPTP state in one domain.
pub(super) struct NodeDomain {
    /// The node's clock it runs on (an index into `NodeRt::oscs`).
    pub clk: usize,
    pub is_gm: bool,
    /// Takes part in gPTP (end stations and time-aware bridges; not transparent bridges).
    pub member: bool,
    /// Upstream gPTP peer, and the link end facing it (an index into `NodeRt::pdelay`).
    pub upstream: Option<(usize, usize)>,
    pub downstream: Vec<Downstream>,
    /// (seq, oscillator ingress timestamp, disciplined-clock ingress timestamp).
    pub sync_in: Option<(u32, f64, f64)>,
    pub fu_in: Option<(u32, f64, f64, f64)>,
    pub rr_cum: f64,
    pub syncs: u64,
    /// The domain's time at this node: the oscillator, steered by the servo.
    pub clock: Clock,
    /// The grandmaster of an external time source: `clock` follows true time, not the oscillator.
    pub external: bool,
    pub servo: Servo,
    pub max_abs_offset_after_settle: f64,
    /// When that was.
    pub worst_offset_ns: u64,
    /// Offsets sampled (at Syncs) after the settle time.
    pub offset_samples_after_settle: u64,
    /// `None` where another domain than the main one does not reach the node.
    pub ids: Option<ClockIds>,
}

/// A downstream gPTP peer.
#[derive(Clone, Copy)]
pub(super) struct Downstream {
    pub peer: usize,
    pub route: u32,
    /// The link end facing it (an index into `NodeRt::pdelay`).
    pub pd: usize,
    /// (seq, egress timestamp) of the forwarded Sync awaiting its Follow_Up.
    pub pending: Option<(u32, f64)>,
}

/// Observed states of one node's clock in one domain.
#[derive(Clone, Copy)]
pub(super) struct ClockIds {
    pub true_off: StateId,
    pub adj: StateId,
    pub state: StateId,
    pub integral: StateId,
    pub rr: StateId,
    pub meas: StateId,
    pub syncs: StateId,
}

impl ClockIds {
    /// `between` registers the node's other states, which come in the middle of the list.
    pub fn new<T>(
        obs: &mut Observer,
        path: &str,
        offset_s: f64,
        between: impl FnOnce(&mut Observer) -> T,
    ) -> (Self, T) {
        let true_off = obs.num(format!("{path}.trueOffsetFromGm"), "s", offset_s);
        let adj = obs.num(format!("{path}.freqAdjPpm"), "ppm", 0.0);
        let state = obs.enumeration(format!("{path}.servo.servoState"), &SERVO_STATES, 0);
        let integral = obs.num(format!("{path}.servo.integralPpm"), "ppm", 0.0);
        let other = between(obs);
        let ids = Self {
            true_off,
            adj,
            state,
            integral,
            rr: obs.num(format!("{path}.rateRatio"), "1", 1.0),
            meas: obs.num(format!("{path}.measuredOffset"), "s", 0.0),
            syncs: obs.num(format!("{path}.syncCount"), "1", 0.0),
        };
        (ids, other)
    }
}

impl NodeDomain {
    pub fn new(
        clk: usize,
        clock: Clock,
        servo: &ClockServo,
        member: bool,
        ids: Option<ClockIds>,
    ) -> Self {
        Self {
            clk,
            is_gm: false,
            member,
            upstream: None,
            downstream: Vec::new(),
            sync_in: None,
            fu_in: None,
            rr_cum: 1.0,
            syncs: 0,
            clock,
            external: false,
            servo: Servo::new(servo),
            max_abs_offset_after_settle: 0.0,
            worst_offset_ns: 0,
            offset_samples_after_settle: 0,
            ids,
        }
    }

    /// The oscillator's drift changed by `delta` ppm.
    fn add_drift(&mut self, now: u64, delta: f64) {
        self.clock.rebase(now);
        self.clock.drift_ppm += delta;
        if self.external {
            self.clock.adj_ppm = -self.clock.drift_ppm;
        }
    }
}

impl NodeRt {
    /// The domain whose time this node's applications use.
    pub fn app(&self) -> &NodeDomain {
        &self.domains[self.app_domain]
    }

    /// The link end facing `peer` at the port `port`.
    pub fn pd_ix(&self, peer: usize, port: usize) -> Option<usize> {
        self.pdelay
            .iter()
            .position(|p| p.peer == peer && p.port == port)
    }

    /// The upstream port's measurement (what Sync is corrected with).
    pub fn up_pd(&self, dom: usize) -> Option<&PdelayRt> {
        let (_, pd) = self.domains[dom].upstream?;
        Some(&self.pdelay[pd])
    }

    /// Change the drift of clock `clk`'s oscillator, and with it the rate of every domain's time
    /// that runs on it.
    pub fn add_drift(&mut self, now: u64, clk: usize, delta: f64) {
        self.oscs[clk].rebase(now);
        self.oscs[clk].drift_ppm += delta;
        for d in self.domains.iter_mut().filter(|d| d.clk == clk) {
            d.add_drift(now, delta);
        }
    }

    /// What clock `clk` shows: its time in the domain applications use if that one runs on it,
    /// else in the first domain that does.
    pub fn shown(&self, clk: usize) -> &NodeDomain {
        let own = self.app();
        if own.clk == clk && own.ids.is_some() {
            return own;
        }
        let mut on_it = self.domains.iter().filter(|d| d.clk == clk);
        on_it.find(|d| d.ids.is_some()).unwrap_or(own)
    }
}

/// A clock that takes part in a domain besides the node's own time domain: the pair a logger on
/// that node records.
pub(super) struct CrossRt {
    pub node: usize,
    pub dom: usize,
    id: StateId,
    max_err: f64,
    last_err: f64,
    samples: u64,
}

/// One domain's run state.
pub(super) struct DomainRun {
    pub gm: Option<usize>,
    pub sync_interval_ns: u64,
    pub sync_seq: u32,
    pub settle_ns: u64,
    /// `what` ids of its message types, by [`Ptp::idx`].
    pub what: [WhatId; 5],
    id_gm_seq: Option<StateId>,
    /// The grandmaster's time steps so far: the first Sync after each, and what its Follow_Up
    /// says about it.
    steps: Vec<(u32, wire::TimeBase)>,
    id_time_base: Option<StateId>,
}

impl DomainRun {
    /// What a Follow_Up with sequence id `seq` says about the grandmaster's time base.
    pub fn time_base(&self, seq: u32) -> wire::TimeBase {
        self.steps
            .iter()
            .rev()
            .find(|(first, _)| *first <= seq)
            .map(|(_, b)| *b)
            .unwrap_or_default()
    }
}

/// Per node: (egress port, peer node, link).
pub(super) type Adjacency = Vec<Vec<(usize, usize, usize)>>;

pub(super) fn adjacency(spec: &NetSpec) -> Adjacency {
    let mut bases = Vec::with_capacity(spec.nodes.len());
    let mut base = 0;
    for n in &spec.nodes {
        bases.push(base);
        base += n.ports.len();
    }
    let mut adj = vec![Vec::new(); spec.nodes.len()];
    for (li, l) in spec.links.iter().enumerate() {
        adj[l.a.0].push((bases[l.a.0] + l.a.1, l.b.0, li));
        adj[l.b.0].push((bases[l.b.0] + l.b.1, l.a.0, li));
    }
    adj
}

/// Which nodes each domain reaches, and by which of the node's clocks (`[domain][node]`).
pub(crate) type Reach = Vec<Vec<Option<usize>>>;

pub(crate) fn reach(spec: &NetSpec) -> Reach {
    let adj = adjacency(spec);
    let one = |(d, g): (usize, &GptpSpec)| {
        let mut seen = vec![None; spec.nodes.len()];
        let Some(gm) = g.grandmaster.filter(|gm| *gm < spec.nodes.len()) else {
            return seen;
        };
        if g.sync_links.is_empty() {
            return Tree::new(spec, &adj, None, d, gm).seen;
        }
        let mut q = VecDeque::from([gm]);
        seen[gm] = Some(g.grandmaster_clock);
        while let Some(u) = q.pop_front() {
            if u != gm && !can_relay_sync_tree(spec, u) {
                continue;
            }
            for &(_port, v, link) in &adj[u] {
                let l = &spec.links[link];
                if !g
                    .sync_links
                    .iter()
                    .any(|s| s.link == l.name && s.master == spec.nodes[u].name)
                {
                    continue;
                }
                let (out, into) = if l.a.0 == u {
                    (l.a.1, l.b.1)
                } else {
                    (l.b.1, l.a.1)
                };
                let served = seen[u] == Some(spec.nodes[u].clock_of_port(out));
                let clk = spec.nodes[v].clock_of_port(into);
                if seen[v].is_none() && served && !clock_excluded(spec, &g.name, v, clk) {
                    seen[v] = Some(clk);
                    q.push_back(v);
                }
            }
        }
        seen
    };
    spec.domains().enumerate().map(one).collect()
}

/// The domain each node's applications take their time from: the one the node names, else the
/// first that reaches it (the main domain when none does).
pub(crate) fn time_domains(spec: &NetSpec, reach: &Reach) -> Result<Vec<usize>, String> {
    let of = |(i, n): (usize, &NodeSpec)| {
        let Some(name) = &n.time_domain else {
            return Ok(reach.iter().position(|r| r[i].is_some()).unwrap_or(0));
        };
        let path = format!("{}.{}.timeDomain", spec.system, n.name);
        let d = spec
            .domain_index(name)
            .ok_or_else(|| format!("{path}: no gPTP domain `{name}`"))?;
        if reach[d][i].is_none() {
            return Err(format!(
                "{path}: the gPTP domain `{name}` does not reach it"
            ));
        }
        Ok(d)
    };
    spec.nodes.iter().enumerate().map(of).collect()
}

/// Where the run records the time of domain `d` on clock `clk` of a node: `<node>.<clock>` for
/// the main domain, `<node>.<clock>.domains[<name>]` for another.
pub(crate) fn clock_path(spec: &NetSpec, node: usize, clk: usize, d: usize) -> String {
    let n = &spec.nodes[node];
    let base = format!("{}.{}.{}", spec.system, n.name, n.clock_name(clk));
    match d {
        0 => base,
        _ => format!("{base}.domains[{}]", spec.domain(d).name),
    }
}

/// Per node: the domain its main clock shows (see [`NodeRt::shown`]).
pub(crate) fn main_clock_domains(spec: &NetSpec) -> Vec<usize> {
    let reach = reach(spec);
    let app = time_domains(spec, &reach).unwrap_or_else(|_| vec![0; spec.nodes.len()]);
    app.into_iter()
        .enumerate()
        .map(|(i, own)| {
            if reach[own][i] == Some(0) {
                return own;
            }
            reach.iter().position(|r| r[i] == Some(0)).unwrap_or(0)
        })
        .collect()
}

/// The clocks of every node that more than one domain reaches, except its own time domain's.
pub(super) fn cross_clocks(
    spec: &NetSpec,
    reach: &Reach,
    app: &[usize],
    obs: &mut Observer,
) -> Vec<CrossRt> {
    let mut out = Vec::new();
    for (node, &own) in app.iter().enumerate() {
        if reach[own][node].is_none() || !gptp_capable(spec, node) {
            continue;
        }
        for dom in (0..reach.len()).filter(|&d| d != own && reach[d][node].is_some()) {
            out.push(CrossRt {
                node,
                dom,
                id: obs.num(
                    format!(
                        "{}.{}.crossOffset[{}]",
                        spec.system,
                        spec.nodes[node].name,
                        spec.domain(dom).name
                    ),
                    "s",
                    0.0,
                ),
                max_err: 0.0,
                last_err: 0.0,
                samples: 0,
            });
        }
    }
    out
}

/// Names and numbers tell domains apart, in the model and on the wire.
pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    if spec.nodes.len() >= 1 << 24 {
        return Err("more nodes than the simulator can address (2^24)".into());
    }
    let all: Vec<_> = spec.domains().collect();
    for (i, d) in all.iter().enumerate() {
        let path = format!("{}.{}", spec.system, d.name);
        let number = d.profile.domain_number;
        if number > 127 {
            return Err(format!(
                "{path}: domainNumber {number} is above 127, the largest gPTP allows"
            ));
        }
        if let Some(e) = all[..i].iter().find(|e| e.name == d.name) {
            return Err(format!("{path}: two gPTP domains are called `{}`", e.name));
        }
        if let Some(e) = all[..i].iter().find(|e| e.profile.domain_number == number) {
            return Err(format!(
                "{path}: domainNumber {number} is already used by `{}`",
                e.name
            ));
        }
        if d.time_steps
            .iter()
            .any(|s| !s.at_s.is_finite() || s.at_s < Seconds(0.0) || !s.by_s.is_finite())
        {
            return Err(format!(
                "{path}: a time step needs a time from 0 and a finite size"
            ));
        }
    }
    validate_clocks(spec)
}

/// Every clock is tied to a port of its own and follows domains that exist.
fn validate_clocks(spec: &NetSpec) -> Result<(), String> {
    for n in &spec.nodes {
        for (i, c) in n.other_clocks.iter().enumerate() {
            let path = format!("{}.{}.{}", spec.system, n.name, c.name);
            if !n.ports.iter().any(|p| p.name == c.port) {
                return Err(format!("{path}: it is tied to `{}`, not a port", c.port));
            }
            let before = &n.other_clocks[..i];
            if c.name == "clock" || before.iter().any(|b| b.name == c.name) {
                return Err(format!("{path}: two clocks have this name"));
            }
            if before.iter().any(|b| b.port == c.port) {
                return Err(format!("{path}: port `{}` has two clocks", c.port));
            }
        }
        for (k, c) in n.clocks().enumerate() {
            if let Some(d) = c.domains.iter().find(|d| spec.domain_index(d).is_none()) {
                let name = n.clock_name(k);
                return Err(format!(
                    "{}.{}.{name}.domains: no gPTP domain `{d}`",
                    spec.system, n.name
                ));
            }
        }
    }
    for g in spec.domains() {
        let Some(gm) = g.grandmaster.and_then(|i| spec.nodes.get(i)) else {
            continue;
        };
        let path = format!("{}.{}", spec.system, g.name);
        let Some(clock) = gm.clocks().nth(g.grandmaster_clock) else {
            return Err(format!(
                "{path}: the grandmaster `{}` has no such clock",
                gm.name
            ));
        };
        if !clock.domains.is_empty() && !clock.domains.contains(&g.name) {
            return Err(format!(
                "{path}: its grandmaster `{}` does not follow it (`domains`)",
                gm.name
            ));
        }
    }
    Ok(())
}

/// Whether a node's clocks name domain `name`: it is then expected to reach the node.
pub(super) fn names_domain(n: &NodeSpec, name: &str) -> bool {
    n.clocks().any(|c| c.domains.iter().any(|d| d == name))
}

/// Warn about further clocks that no domain reaches.
pub(super) fn warn_idle_clocks(spec: &NetSpec, reach: &Reach, warnings: &mut Vec<String>) {
    for (i, n) in spec.nodes.iter().enumerate() {
        for (k, c) in n.other_clocks.iter().enumerate() {
            if !reach.iter().any(|r| r[i] == Some(k + 1)) {
                warnings.push(format!(
                    "{}.{}.{}: no gPTP domain reaches it through port `{}`; free-running",
                    spec.system, n.name, c.name, c.port
                ));
            }
        }
    }
}

/// The network as the domain set-up reads it.
pub(super) struct Topology<'a> {
    pub spec: &'a NetSpec,
    pub ports: &'a [PortRt],
    pub adj: &'a Adjacency,
}

/// Set up domain `d`: its grandmaster, its tree and the link ends it needs measured.
pub(super) fn build(
    d: usize,
    topo: &Topology,
    nodes: &mut [NodeRt],
    intern: &mut dyn FnMut(Vec<u32>) -> u32,
    obs: &mut Observer,
    warnings: &mut Vec<String>,
) -> Result<DomainRun, String> {
    let Topology { spec, ports, adj } = *topo;
    let g = spec.domain(d);
    // One domain: messages as they always were. Several: say which one.
    let in_domain = if spec.other_domains.is_empty() {
        String::new()
    } else {
        format!(" (domain {})", g.name)
    };
    let suffix = match d {
        0 => String::new(),
        _ => format!("@{}", g.name),
    };
    let what = Ptp::NAMES.map(|n| obs.what(&format!("{n}{suffix}")));
    let timing = timing_tree::TimingTree::from_model(spec, d, nodes, ports)?;
    let settle_ns = spec
        .requirements
        .iter()
        .filter_map(|r| match r {
            RequirementSpec::SyncAccuracy {
                settle_time_s,
                domain,
                ..
            } if *domain == d => Some(s_to_ns(*settle_time_s)),
            _ => None,
        })
        .max()
        .unwrap_or(s_to_ns(spec.sim.warmup_s));
    let mut run = DomainRun {
        gm: g.grandmaster,
        sync_interval_ns: s_to_ns(Seconds(2f64.powi(g.profile.log_sync_interval))).max(1),
        sync_seq: 0,
        settle_ns,
        what,
        id_gm_seq: None,
        steps: Vec::new(),
        id_time_base: None,
    };
    match g.grandmaster {
        Some(gm) if gm >= nodes.len() => {
            return Err(format!(
                "{}.{}: the grandmaster is not a node",
                spec.system, g.name
            ))
        }
        Some(gm) => {
            start_grandmaster(d, spec, gm, &mut nodes[gm], &mut run, obs);
            let tree = Tree::new(spec, adj, timing.as_ref(), d, gm);
            if let Some(timing) = &timing {
                timing.check_reachable(spec, d, &tree.seen)?;
                for (i, node) in nodes.iter_mut().enumerate() {
                    node.domains[d].member = tree.seen[i].is_some();
                }
            }
            for (i, node) in spec.nodes.iter().enumerate() {
                // With several domains a node may well be in some of them only.
                let expected = match spec.other_domains.is_empty() {
                    true => true,
                    false => names_domain(node, &g.name),
                };
                if tree.seen[i].is_none() && expected {
                    warnings.push(format!(
                        "{}.{}: not reachable from the grandmaster; free-running{in_domain}",
                        spec.system, node.name
                    ));
                }
            }
            tree.connect(d, topo, timing.as_ref(), nodes, intern, obs);
        }
        None => warnings.push(format!(
            "{}: no grandmaster (set `ref :>> grandmaster` or isGrandmasterCapable); clocks free-run{in_domain}",
            spec.system
        )),
    }
    Ok(run)
}

fn start_grandmaster(
    d: usize,
    spec: &NetSpec,
    gm: usize,
    node: &mut NodeRt,
    run: &mut DomainRun,
    obs: &mut Observer,
) {
    let path = clock_path(spec, gm, spec.domain(d).grandmaster_clock, d);
    let nd = &mut node.domains[d];
    nd.is_gm = true;
    nd.servo.is_reference();
    if let Some(ids) = nd.ids {
        obs.set(0, ids.state, nd.servo.state() as usize as f64);
    }
    run.id_gm_seq = Some(obs.num(format!("{path}.syncSequence"), "1", 0.0));
    if spec.domain(d).time_source == TimeSource::External {
        nd.external = true;
        nd.clock.base_l = 0.0;
        nd.clock.adj_ppm = -nd.clock.drift_ppm;
        if let Some(ids) = nd.ids {
            obs.set(0, ids.true_off, 0.0);
        }
    }
    if !spec.domain(d).time_steps.is_empty() {
        run.id_time_base = Some(obs.num(format!("{path}.timeBaseIndicator"), "1", 0.0));
    }
}

pub(crate) fn gptp_capable(spec: &NetSpec, i: usize) -> bool {
    spec.nodes[i]
        .bridge
        .as_ref()
        .is_none_or(|b| b.kind == BridgeKind::TimeAware)
}

fn can_relay(spec: &NetSpec, i: usize) -> bool {
    spec.nodes[i].kind == NodeKind::Bridge || spec.nodes[i].gptp_relay
}

fn can_relay_sync_tree(spec: &NetSpec, i: usize) -> bool {
    spec.nodes[i]
        .bridge
        .as_ref()
        .map_or(spec.nodes[i].gptp_relay, |b| {
            b.kind == BridgeKind::TimeAware
        })
}

// A gPTP clock outside the domain does not pass its Sync on; a transparent bridge does.
fn clock_excluded(spec: &NetSpec, d_name: &str, v: usize, clk: usize) -> bool {
    let only = spec.nodes[v].clocks().nth(clk).map(|c| &c.domains);
    gptp_capable(spec, v) && only.is_some_and(|o| !o.is_empty() && !o.iter().any(|x| x == d_name))
}

/// A domain's tree: shortest paths from the grandmaster, through bridges and `gptp_relay` stations.
struct Tree {
    gm: usize,
    /// (parent node, egress port parent -> child).
    parent: Vec<Option<(usize, usize)>>,
    /// Reached, and by which of the node's clocks.
    seen: Vec<Option<usize>>,
    order: Vec<usize>,
}

impl Tree {
    fn new(
        spec: &NetSpec,
        adj: &[Vec<(usize, usize, usize)>],
        timing: Option<&timing_tree::TimingTree>,
        d: usize,
        gm: usize,
    ) -> Self {
        let n = spec.nodes.len();
        let g = spec.domain(d);
        // The local ports of a link at `u` and at `v`.
        let ends = |link: usize, u: usize| {
            let l = &spec.links[link];
            if l.a.0 == u {
                (l.a.1, l.b.1)
            } else {
                (l.b.1, l.a.1)
            }
        };
        let mut tree = Self {
            gm,
            parent: vec![None; n],
            seen: vec![None; n],
            order: Vec::new(),
        };
        let mut q = VecDeque::from([gm]);
        tree.seen[gm] = Some(g.grandmaster_clock);
        while let Some(u) = q.pop_front() {
            tree.order.push(u);
            if u != gm && !can_relay(spec, u) {
                continue;
            }
            for &(port, v, link) in &adj[u] {
                let (out, into) = ends(link, u);
                let clk = spec.nodes[v].clock_of_port(into);
                // Only ports driven by the clock reaching `u` (or the GM clock) relay downstream.
                let served = tree.seen[u] == Some(spec.nodes[u].clock_of_port(out));
                if tree.seen[v].is_none()
                    && served
                    && !clock_excluded(spec, &g.name, v, clk)
                    && timing.is_none_or(|t| t.is_master(link, u))
                {
                    tree.seen[v] = Some(clk);
                    tree.parent[v] = Some((u, port));
                    q.push_back(v);
                }
            }
        }
        tree
    }

    /// Egress ports from the first gPTP-capable ancestor of `x` down to `x`, and the ancestor.
    fn hop(&self, spec: &NetSpec, x: usize) -> Option<(usize, Vec<u32>)> {
        let mut down = Vec::new();
        let mut cur = x;
        loop {
            let (p, port) = self.parent[cur]?;
            down.push(port as u32);
            if gptp_capable(spec, p) {
                down.reverse();
                return Some((p, down));
            }
            cur = p;
        }
    }

    /// Join every gPTP node to its upstream peer and have both link ends measured.
    fn connect(
        &self,
        d: usize,
        topo: &Topology,
        timing: Option<&timing_tree::TimingTree>,
        nodes: &mut [NodeRt],
        intern: &mut dyn FnMut(Vec<u32>) -> u32,
        obs: &mut Observer,
    ) {
        let Topology { spec, ports, .. } = *topo;
        for &x in &self.order {
            if x == self.gm || !gptp_capable(spec, x) {
                continue;
            }
            let Some((u, down_ports)) = self.hop(spec, x) else {
                continue;
            };
            // x -> u: the reverse ports (peer of each down port), in reverse order.
            let up_ports: Vec<u32> = down_ports
                .iter()
                .rev()
                .map(|p| ports[*p as usize].peer.unwrap() as u32)
                .collect();
            let (first_up, first_down) = (up_ports[0] as usize, down_ports[0] as usize);
            let down = intern(down_ports);
            let up = intern(up_ports);
            let mut end = |node: usize, peer: usize, route: u32, port: usize| {
                let link = LinkEnd {
                    peer,
                    route,
                    port,
                    port_path: format!("{}.{}", nodes[node].path, ports[port].name),
                };
                let interval = timing.and_then(|t| t.pdelay(port));
                link_end(d, spec, &mut nodes[node], link, interval, obs)
            };
            let up_pd = end(x, u, up, first_up);
            let down_pd = end(u, x, down, first_down);
            nodes[x].domains[d].upstream = Some((u, up_pd));
            nodes[u].domains[d].downstream.push(Downstream {
                peer: x,
                route: down,
                pd: down_pd,
                pending: None,
            });
        }
    }
}

struct LinkEnd {
    peer: usize,
    route: u32,
    port: usize,
    port_path: String,
}

/// The measurement of a link end for domain `d`: the one an earlier domain set up, or a new one
/// with this domain's Pdelay settings. Returns its index.
fn link_end(
    d: usize,
    spec: &NetSpec,
    node: &mut NodeRt,
    end: LinkEnd,
    interval_ns: Option<u64>,
    obs: &mut Observer,
) -> usize {
    let g = spec.domain(d);
    // Behind transparent bridges one port measures several peers: the first has the port's own
    // states, the others are told apart by name.
    let path = match node.pdelay.iter().find(|p| p.port == end.port) {
        Some(p) if p.peer != end.peer => {
            format!("{}.peers[{}]", end.port_path, spec.nodes[end.peer].name)
        }
        _ => end.port_path,
    };
    let as_capable = AsCapable {
        domain: d,
        // 802.1AS: not asCapable until Pdelay has measured the link.
        on: g.profile.as_capable_static,
        nrr: 1.0,
        id: (!g.profile.as_capable_static).then(|| {
            let within = match d {
                0 => String::new(),
                _ => format!(".domains[{}]", g.name),
            };
            obs.num(format!("{path}{within}.asCapable"), "1", 0.0)
        }),
    };
    if let Some(i) = node.pd_ix(end.peer, end.port) {
        node.pdelay[i].as_capable.push(as_capable);
        return i;
    }
    let interval_ns = interval_ns
        .unwrap_or_else(|| s_to_ns(Seconds(2f64.powi(g.profile.log_pdelay_req_interval))))
        .max(1);
    node.pdelay.push(PdelayRt {
        domain: d,
        peer: end.peer,
        r_out: end.route,
        port: end.port,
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
        as_capable: vec![as_capable],
        id_mld: obs.num(format!("{path}.meanLinkDelay"), "s", 0.0),
        id_nrr: obs.num(format!("{path}.neighborRateRatio"), "1", 1.0),
        id_lost: obs.num(format!("{path}.pdelayLost"), "1", 0.0),
    });
    node.pdelay.len() - 1
}

impl NetSim {
    pub(super) fn initial_gptp_events(&self, q: &mut EventQueue<Ev>) {
        for (d, run) in self.gptp.domains.iter().enumerate() {
            if run.gm.is_some() {
                q.schedule(SimTimeNs(0), Ev::SyncTimer { dom: d as u8 });
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            for (ix, pd) in n.pdelay.iter().enumerate() {
                // Each port's first request at a deterministic point of the first interval,
                // drawn from (seed, port path).
                let path = &self.ports[pd.port].path;
                let mut rng = Rng::for_path(self.spec.sim.seed, &format!("{path}.pdelay"));
                let off = rng.next_u64() % pd.interval_ns;
                let (node, ix) = (i as u32, ix as u32);
                q.schedule(SimTimeNs(off), Ev::PdelayTimer { node, ix });
            }
            for (d, nd) in n.domains.iter().enumerate() {
                if nd.upstream.is_some() {
                    let (node, dom) = (i as u32, d as u8);
                    let at = SimTimeNs(self.gptp.domains[d].sync_interval_ns);
                    q.schedule(at, Ev::SyncWatch { node, dom });
                }
            }
        }
        for (d, g) in self.spec.domains().enumerate() {
            for (ix, s) in g.time_steps.iter().enumerate() {
                let (dom, ix) = (d as u8, ix as u32);
                q.schedule(SimTimeNs(s_to_ns(s.at_s)), Ev::TimeStep { dom, ix });
            }
        }
    }

    /// A domain's time: what its grandmaster's clock reads.
    pub(super) fn gm_time(&self, dom: usize, t: u64) -> f64 {
        match self.gptp.domains[dom].gm {
            Some(g) => self.nodes[g].domains[dom].clock.read(t),
            None => t as f64,
        }
    }

    /// The PTP time (ns since the PTP epoch, TAI) a node's clock shows now in a gPTP domain;
    /// `None` for an unknown node or domain, or a domain that does not reach the node.
    pub fn ptp_time_ns(&self, node: &str, domain: &str) -> Option<i128> {
        let n = self.spec.node_index(node)?;
        let d = self.spec.domain_index(domain)?;
        let nd = &self.nodes[n].domains[d];
        nd.ids?;
        let local = nd.clock.read(self.time.now_ns);
        Some(self.spec.domain(d).ptp_epoch_s as i128 * 1_000_000_000 + local.floor() as i128)
    }

    /// Grandmaster TAI time (ns since PTP epoch, clamped to `i64`) and frequency rate ratio for
    /// domain `dom` at the current simulation time.
    pub fn domain_gm_sync_info(&self, dom: usize) -> Option<(i64, f64)> {
        let run = self.gptp.domains.get(dom)?;
        let g = self.spec.domains().nth(dom)?;
        let local = self.gm_time(dom, self.time.now_ns);
        let tai = g.ptp_epoch_s as i128 * 1_000_000_000 + local.floor() as i128;
        let tai_i64 = tai.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        let rate = run
            .gm
            .map_or(1.0, |gm| self.nodes[gm].domains[dom].clock.rate());
        Some((tai_i64, rate))
    }

    /// The grandmaster's time jumps (a GPS correction, a manual set).
    pub(super) fn on_time_step(&mut self, now: u64, dom: usize, ix: usize) {
        let by_ns = self.spec.domain(dom).time_steps[ix].by_s * 1e9;
        let run = &mut self.gptp.domains[dom];
        let Some(gm) = run.gm else { return };
        self.nodes[gm].domains[dom].clock.step(now, by_ns.0);
        let indicator = run.steps.last().map_or(0, |s| s.1.indicator);
        let base = wire::TimeBase {
            indicator: indicator.wrapping_add(1),
            last_phase_change_ns: by_ns.0,
        };
        run.steps.push((run.sync_seq + 1, base));
        if let Some(id) = run.id_time_base {
            self.obs.set(now, id, base.indicator as f64);
        }
    }

    pub(super) fn on_sync_timer(&mut self, now: u64, dom: usize, q: &mut EventQueue<Ev>) {
        let run = &mut self.gptp.domains[dom];
        let g = run.gm.unwrap();
        run.sync_seq = run.sync_seq.wrapping_add(1);
        let (seq, interval) = (run.sync_seq, run.sync_interval_ns);
        if let Some(id) = run.id_gm_seq {
            self.obs.set(now, id, seq as f64);
        }
        let down = match self.gptp_stopped(g) {
            true => Vec::new(),
            false => self.nodes[g].domains[dom].downstream.clone(),
        };
        for down in down {
            // 802.1AS: a master port sends Sync and Follow_Up only while it is asCapable.
            let out_port = self.routes[down.route as usize][0] as usize;
            if self.ports[out_port].external_ptp_channel {
                continue;
            }
            if self.nodes[g].pdelay[down.pd].capable(dom) {
                let frame = self.ptp_frame(g, down.peer, dom, down.route, Ptp::Sync { seq });
                self.send_ptp(now, frame, q);
            }
        }
        let c = &self.nodes[g].domains[dom].clock;
        let next = c.true_at(c.read(now) + interval as f64).max(now + 1);
        q.schedule(SimTimeNs(next), Ev::SyncTimer { dom: dom as u8 });
    }

    /// 802.1AS syncReceiptTimeout: a slave that has had no Sync for `syncReceiptTimeout` Sync
    /// intervals leaves locking/locked for holdover. A node that never received a Sync stays
    /// unlocked; the run summary reports it (`ClockSummary::last_sync_s` is `None`).
    pub(super) fn on_sync_watch(
        &mut self,
        now: u64,
        node: usize,
        dom: usize,
        q: &mut EventQueue<Ev>,
    ) {
        let interval = self.gptp.domains[dom].sync_interval_ns;
        let timeout = self.spec.domain(dom).profile.sync_receipt_timeout;
        let limit = timeout.max(1) as u64 * interval;
        let external_up = self.nodes[node].domains[dom]
            .upstream
            .is_some_and(|(_, pd)| {
                self.ports[self.nodes[node].pdelay[pd].port].external_ptp_channel
            });
        if external_up {
            let (node, dom) = (node as u32, dom as u8);
            q.schedule(SimTimeNs(now + interval), Ev::SyncWatch { node, dom });
            return;
        }
        let nd = &mut self.nodes[node].domains[dom];
        let stale = nd
            .servo
            .last_sync_t
            .is_some_and(|t| now.saturating_sub(t) > limit);
        if stale && nd.servo.react(now, &SyncLost {}) {
            if let Some(ids) = nd.ids {
                self.obs
                    .set(now, ids.state, nd.servo.state() as usize as f64);
            }
        }
        let (node, dom) = (node as u32, dom as u8);
        q.schedule(SimTimeNs(now + interval), Ev::SyncWatch { node, dom });
    }

    /// Record a clock's true offset from its domain's grandmaster.
    pub(super) fn note_true_offset(&mut self, now: u64, node: usize, dom: usize, off_s: f64) {
        let Some(started_ns) = self.started_ns(node) else {
            return;
        };
        let settled_ns = self.gptp.domains[dom].settle_ns + started_ns;
        let nd = &mut self.nodes[node].domains[dom];
        if now >= settled_ns && !nd.is_gm && nd.member {
            if off_s.abs() > nd.max_abs_offset_after_settle {
                nd.max_abs_offset_after_settle = off_s.abs();
                nd.worst_offset_ns = now;
            }
            nd.offset_samples_after_settle += 1;
        }
        if let Some(ids) = nd.ids {
            self.obs.set(now, ids.true_off, off_s);
        }
    }

    /// Sample every logger's pair of clocks: what it records, and how far converting between the
    /// two domains by that record is off the grandmasters' own difference.
    pub(super) fn sample_cross_clocks(&mut self, now: u64) {
        for i in 0..self.gptp.cross.len() {
            let (node, dom) = (self.gptp.cross[i].node, self.gptp.cross[i].dom);
            if !self.runs(node) {
                continue;
            }
            let started_ns = self.started_ns(node).unwrap_or(0);
            let own = self.nodes[node].app_domain;
            let read = |d: usize| self.nodes[node].domains[d].clock.read(now);
            let recorded = read(dom) - read(own);
            let truth = self.gm_time(dom, now) - self.gm_time(own, now);
            let settled = self.gptp.domains[dom]
                .settle_ns
                .max(self.gptp.domains[own].settle_ns)
                + started_ns;
            let c = &mut self.gptp.cross[i];
            c.last_err = (recorded - truth) * 1e-9;
            if now >= settled {
                c.max_err = c.max_err.max(c.last_err.abs());
                c.samples += 1;
            }
            let id = c.id;
            self.obs.set(now, id, recorded * 1e-9);
        }
    }

    pub(super) fn cross_summaries(&self) -> Vec<CrossDomainSummary> {
        let name = |d: usize| self.spec.domain(d).name.clone();
        self.gptp
            .cross
            .iter()
            .map(|c| CrossDomainSummary {
                node: self.nodes[c.node].name.clone(),
                from: name(self.nodes[c.node].app_domain),
                to: name(c.dom),
                samples: c.samples,
                max_abs_error_after_settle_s: c.max_err,
                last_error_s: c.last_err,
            })
            .collect()
    }

    /// One row per node for the main domain, then one per node that takes part in each other
    /// domain.
    pub(super) fn clock_summaries(&self) -> Vec<ClockSummary> {
        let several = !self.spec.other_domains.is_empty();
        let mut out = Vec::new();
        for (dom, g) in self.spec.domains().enumerate() {
            for (i, n) in self.nodes.iter().enumerate() {
                let nd = &n.domains[dom];
                if dom > 0 && nd.ids.is_none() {
                    continue;
                }
                let pd = n.up_pd(dom);
                out.push(ClockSummary {
                    node: n.name.clone(),
                    domain: several.then(|| g.name.clone()),
                    clock: (nd.clk > 0).then(|| self.spec.nodes[i].clock_name(nd.clk).into()),
                    is_grandmaster: nd.is_gm,
                    gptp_member: nd.member,
                    drift_ppm: n.oscs[nd.clk].drift_ppm,
                    servo_state: SERVO_STATES[nd.servo.state() as usize].to_string(),
                    syncs_received: nd.syncs,
                    last_sync_s: nd.servo.last_sync_t.map(|t| t as f64 * 1e-9),
                    max_abs_offset_after_settle_s: nd.max_abs_offset_after_settle,
                    mean_link_delay_s: pd.map(|p| p.mld_ns * 1e-9),
                    neighbor_rate_ratio: pd.map(|p| p.nrr_for(dom)),
                    pdelay_lost: pd.map(|p| p.lost).unwrap_or(0),
                });
            }
        }
        out
    }
}
