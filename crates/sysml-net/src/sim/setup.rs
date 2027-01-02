//! From a [`NetSpec`] to a simulator that is ready to run.

use super::*;
use crate::net::Bytes;

/// Ethernet frame sizes (bytes, excl. preamble/IFG) of one UDP datagram after IP fragmentation.
pub fn fragment_sizes(payload: u32, ip: IpVersion, mtu: u32, vlan: bool) -> Vec<u32> {
    let l2 = 14 + if vlan { 4 } else { 0 } + 4;
    let (iph, fragh) = ip_headers(ip);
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

/// Bytes of the IP header, and of what a fragment adds to it.
fn ip_headers(ip: IpVersion) -> (u32, u32) {
    match ip {
        IpVersion::Ipv4 => (20, 0),
        IpVersion::Ipv6 => (40, 8),
    }
}

/// The smallest MTU that carries data: a fragment holds 8 bytes or a multiple of them.
pub(super) fn smallest_mtu(ip: IpVersion) -> u32 {
    let (iph, fragh) = ip_headers(ip);
    iph + fragh + 8
}

/// Datagram release groups of one frame: (offset in local ns, datagram payloads).
pub(super) fn release_groups(t: &TrafficSpec) -> Vec<(f64, Vec<u32>)> {
    let bytes = t.bytes_per_frame.0.round().max(1.0) as u64;
    let pay = t.udp_payload_b.0.round().max(1.0) as u64;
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
                .map(|(i, p)| (i as f64 * window.0 / n, vec![p]))
                .collect()
        }
        TxPattern::PerLineBurst => {
            let lines = t.lines_per_frame.max(1) as u64;
            // The bytes that are left over go to the first lines: with fewer bytes than lines,
            // the others have nothing to send.
            (0..lines.min(bytes))
                .map(|j| {
                    let lb = bytes / lines + u64::from(j < bytes % lines);
                    (j as f64 * window.0 / lines as f64, split(lb))
                })
                .collect()
        }
    }
}

/// What the setup builds up, node by node, link by link, stream by stream. The order in which
/// states are registered is the order of the outputs.
struct Setup<'a> {
    spec: &'a NetSpec,
    /// Which clock of each node each gPTP domain reaches.
    reach: domains::Reach,
    app_domains: Vec<usize>,
    obs: Observer,
    warnings: Vec<String>,
    nodes: Vec<NodeRt>,
    ports: Vec<PortRt>,
}

/// Each distinct route once.
#[derive(Default)]
struct Routes {
    list: Vec<Vec<u32>>,
    index: HashMap<Vec<u32>, u32>,
}

impl Routes {
    fn intern(&mut self, route: Vec<u32>) -> u32 {
        if let Some(i) = self.index.get(&route) {
            return *i;
        }
        let i = self.list.len() as u32;
        self.index.insert(route.clone(), i);
        self.list.push(route);
        i
    }
}

impl NetSim {
    pub fn new(spec: NetSpec) -> Result<Self, String> {
        validate(&spec)?;
        let reach = domains::reach(&spec);
        let mut setup = Setup {
            app_domains: domains::time_domains(&spec, &reach)?,
            reach,
            obs: Observer::new(spec.sim.trace_level, s_to_ns(spec.sim.warmup_s)),
            warnings: spec.warnings.clone(),
            nodes: Vec::new(),
            ports: Vec::new(),
            spec: &spec,
        };
        for n in &spec.nodes {
            setup.node(n)?;
        }
        setup.links();
        let adj = domains::adjacency(&spec);
        let mut routes = Routes::default();
        let streams = setup.streams(&adj, &mut routes)?;
        let domains = setup.domains(&adj, &mut routes)?;
        domains::warn_idle_clocks(&spec, &setup.reach, &mut setup.warnings);
        runnable::warn_coarse_clocks(&spec, &mut setup.warnings);
        let cross = domains::cross_clocks(&spec, &setup.reach, &setup.app_domains, &mut setup.obs);
        let external_what = setup.obs.what("external");
        let Setup {
            obs,
            warnings,
            nodes,
            ports,
            ..
        } = setup;
        let mut sim = NetSim {
            time: Timeline::new(&spec.sim),
            nodes,
            ports,
            streams,
            routes: routes.list,
            gptp: Gptp {
                domains,
                cross,
                in_flight: PtpValues::default(),
            },
            multicast: Multicast::default(),
            startup: None,
            discovery: None,
            copies: None,
            pipelines: Pipelines::default(),
            external: External::new(external_what),
            capture: None,
            traffic: None,
            window_depth: 0,
            any_tcam: false,
            warnings,
            obs,
            spec,
        };
        sim.prepare();
        Ok(sim)
    }

    /// What follows from the whole network: how it comes up, header depth, multicast groups and
    /// pipelines.
    fn prepare(&mut self) {
        let ports = self.ports.len();
        self.startup = startup::Startup::new(&self.spec, &self.nodes, ports, &mut self.obs);
        self.discovery = discovery::Discovery::new(&self.spec, &self.streams, &mut self.obs);
        self.window_depth = self
            .spec
            .nodes
            .iter()
            .filter_map(|n| n.bridge.as_ref().map(|b| b.parser_depth_b as usize))
            .max()
            .unwrap_or(crate::net::packet::DEFAULT_WINDOW);
        self.any_tcam = self
            .nodes
            .iter()
            .any(|n| n.bridge.as_ref().is_some_and(|b| !b.tcam.is_empty()));
        self.build_multicast();
        self.copies = (self.nodes.iter().any(|n| n.l2.is_some())
            || !self.multicast.groups.is_empty())
        .then(copies::CopyTracker::default);
        self.build_pipelines();
    }
}

impl Setup<'_> {
    fn node(&mut self, n: &NodeSpec) -> Result<(), String> {
        classify::validate_queue_maps(n)?;
        classify::validate(n)?;
        mcu::validate(n)?;
        let sys = &self.spec.system;
        let seed = self.spec.sim.seed;
        let path = format!("{sys}.{}", n.name);
        let (oscs, drawn_drifts) = oscillators(n, &path, seed);
        let port_base = self.ports.len();
        let l2 = l2::L2Runtime::new(n, port_base)?;
        for (pi, p) in n.ports.iter().enumerate() {
            self.port(n, pi, p, &path)?;
        }
        let bridge = n.bridge.as_ref();
        let id_shared = bridge.map(|_| self.obs.num(format!("{path}.sharedBufferUsed"), "B", 0.0));
        let (tcam_ids, tcam_counters) = self.tcam_states(n, &path);
        let (domains, (id_reasm, id_reasm_drops)) = self.node_domains(n, &path, &oscs);
        let rx_sink = self.rx_sink(n, &path);
        let (mcu, cpu) = self.processors(n, &path);
        let node = NodeRt {
            cpu,
            name: n.name.clone(),
            mcu,
            oscs,
            drawn_drifts,
            domains,
            app_domain: self.app_domains[self.nodes.len()],
            pdelay: Vec::new(),
            id_reasm,
            id_reasm_drops,
            id_shared,
            loc: self.obs.loc(&path),
            loc_stack: self.obs.loc(&format!("{path}.stack")),
            path,
            rng: Rng::for_path(seed, &format!("{sys}.{}", n.name)),
            port_base,
            shared_cap: n
                .bridge
                .as_ref()
                .and_then(|b| b.shared_buffer_b)
                .map(|b| b.0 as u64),
            bridge: n.bridge.clone(),
            l2,
            shared_used: 0,
            shared_cell_size_b: n.ports.iter().find_map(|p| p.cell_size_b),
            shared_slots: Vec::new(),
            free_shared_slots: Vec::new(),
            host: n.host.clone(),
            rx_sink,
            reasm: HashMap::new(),
            reasm_used: 0,
            egress_rules: bridge.is_some_and(classify::has_egress_rules),
            tcam_ids,
            tcam_counters,
        };
        self.nodes.push(node);
        Ok(())
    }

    /// A switch's management controller, or a station's CPU and RAM.
    fn processors(
        &mut self,
        n: &NodeSpec,
        path: &str,
    ) -> (Option<Box<mcu::McuRt>>, Option<Box<cpu::CpuRt>>) {
        let seed = self.spec.sim.seed;
        let mcu = n.bridge.as_ref().and_then(|b| {
            let m = b.management.as_ref()?;
            let rt = mcu::McuRt::new(m, &b.tcam, path, seed, &mut self.obs);
            Some(Box::new(rt))
        });
        let cpu = n.processor.as_ref().map(|_| {
            let rt = cpu::CpuRt::new(n.cores, path, seed, &mut self.obs);
            Box::new(rt)
        });
        (mcu, cpu)
    }

    fn port(&mut self, n: &NodeSpec, pi: usize, p: &PortSpec, path: &str) -> Result<(), String> {
        check_port(p, &format!("{path}.{}", p.name))?;
        let ppath = format!("{path}.egress[{}]", p.name);
        let ids = (0..8)
            .map(|q| QueueIds {
                occupancy: self
                    .obs
                    .num(format!("{ppath}.queues[{q}].occupancy"), "B", 0.0),
                frames: self
                    .obs
                    .num(format!("{ppath}.queues[{q}].frames"), "1", 0.0),
                drops: self.obs.num(format!("{ppath}.queues[{q}].drops"), "1", 0.0),
            })
            .collect();
        let mut cap = [None; 8];
        for (q, c) in p.queue_capacity_b.iter().enumerate() {
            cap[q] = c.map(|b| b.0 as u64);
        }
        let clock = n.clock_of_port(pi);
        let port = PortRt {
            node: self.nodes.len(),
            name: p.name.clone(),
            id_busy: self.obs.num(format!("{ppath}.txBusy"), "1", 0.0),
            id_link_drops: self.obs.num(format!("{ppath}.linkErrors"), "1", 0.0),
            loc: self.obs.loc(&ppath),
            path: ppath,
            peer: None,
            speed_bps: p.link_speed_bps.0,
            prop_ns: 0,
            phy_tx_ns: s_to_ns(p.phy_tx_latency_s),
            phy_rx_ns: s_to_ns(p.phy_rx_latency_s),
            clock,
            ts_at_phy: n
                .clocks()
                .nth(clock)
                .is_some_and(|c| c.timestamp_point == TimestampPoint::Phy),
            ber: 0.0,
            pcp_to_queue: p.queue_map(),
            cap_b: cap,
            cell_size_b: p.cell_size_b,
            max_frames: p.max_frames,
            frame_size_limits: p.frame_size_limits,
            queues: Default::default(),
            q_bytes: [0; 8],
            queue_peaks_b: [0; 8],
            busy: false,
            busy_ns: 0,
            tx_holding: None,
            tx_frames: 0,
            tx_frames_q: [0; 8],
            ids,
            shaper: shaper(n),
            external_replace_tx: false,
            external_ptp_channel: false,
        };
        self.ports.push(port);
        Ok(())
    }

    /// The hit counts of the bridge's TCAM rules and the counters that rules share.
    fn tcam_states(&mut self, n: &NodeSpec, path: &str) -> (Vec<StateId>, BTreeMap<u16, StateId>) {
        let rules = || n.bridge.iter().flat_map(|b| b.tcam.iter());
        let hits = rules()
            .map(|r| {
                self.obs
                    .num(format!("{path}.tcam[{}].hits", r.name), "1", 0.0)
            })
            .collect();
        let shared: BTreeSet<u16> = rules().filter_map(|r| r.counter).collect();
        let counters = shared
            .into_iter()
            .map(|c| {
                let name = format!("{path}.tcamCounters[{c}]");
                (c, self.obs.num(name, "1", 0.0))
            })
            .collect();
        (hits, counters)
    }

    /// The node's clock in every gPTP domain, and the two states of its stack that are
    /// registered in the middle of the first one's.
    fn node_domains(
        &mut self,
        n: &NodeSpec,
        path: &str,
        oscs: &[Clock],
    ) -> (Vec<domains::NodeDomain>, (StateId, StateId)) {
        let (spec, reach, ni) = (self.spec, &self.reach, self.nodes.len());
        let first = reach[0][ni].unwrap_or(0);
        let (ids, stack) = domains::ClockIds::new(
            &mut self.obs,
            &domains::clock_path(spec, ni, first, 0),
            oscs[first].base_l * 1e-9,
            |obs| {
                (
                    obs.num(format!("{path}.stack.reassemblyBytes"), "B", 0.0),
                    obs.num(format!("{path}.stack.reassemblyDrops"), "1", 0.0),
                )
            },
        );
        let gptp_capable = n
            .bridge
            .as_ref()
            .is_none_or(|b| b.kind == BridgeKind::TimeAware);
        let node_domains = (0..reach.len())
            .map(|d| {
                let clk = reach[d][ni].unwrap_or(0);
                let reached = reach[d][ni].is_some() && gptp_capable;
                // One domain: every gPTP node is expected to follow it.
                let g = spec.domain(d);
                let member = gptp_capable
                    && (reach.len() == 1 || reached || domains::names_domain(n, &g.name));
                let ids = match d {
                    0 => Some(ids),
                    _ => reached.then(|| {
                        let path = domains::clock_path(spec, ni, clk, d);
                        let off = oscs[clk].base_l * 1e-9;
                        domains::ClockIds::new(&mut self.obs, &path, off, |_| ()).0
                    }),
                };
                let servo = &n.clocks().nth(clk).unwrap_or(&n.clock).servo;
                domains::NodeDomain::new(clk, oscs[clk].clone(), servo, member, ids)
            })
            .collect();
        (node_domains, stack)
    }

    fn rx_sink(&mut self, n: &NodeSpec, path: &str) -> Option<pipeline::RxSinkRt> {
        let rate_bps = n.host.rx_sink_rate_bps.filter(|_| n.bridge.is_none())?;
        Some(pipeline::RxSinkRt {
            rate_bps: rate_bps.0,
            buffer_b: n.host.rx_sink_buffer_b.unwrap_or(Bytes(1e6)).0,
            queued_b: 0.0,
            last_ns: 0,
            drops: 0,
            id_drops: self.obs.num(format!("{path}.stack.storageDrops"), "1", 0.0),
        })
    }

    fn links(&mut self) {
        for l in &self.spec.links {
            let pa = self.nodes[l.a.0].port_base + l.a.1;
            let pb = self.nodes[l.b.0].port_base + l.b.1;
            for (x, y, sign) in [(pa, pb, 1.0), (pb, pa, -1.0)] {
                let p = &mut self.ports[x];
                if p.peer.is_some() {
                    let twice = format!("{}: port is cabled twice; last link wins", p.path);
                    self.warnings.push(twice);
                }
                p.peer = Some(y);
                p.speed_bps = l.speed_bps.0;
                p.prop_ns = s_to_ns(l.propagation_delay_s + sign * l.delay_asymmetry_s / 2.0);
                p.ber = l.bit_error_rate;
            }
        }
    }

    fn streams(
        &mut self,
        adj: &domains::Adjacency,
        routes: &mut Routes,
    ) -> Result<Vec<StreamRt>, String> {
        let mut streams = Vec::new();
        for (spec_ix, s) in self.spec.streams.iter().enumerate() {
            let path = format!("{}.{}", self.spec.system, s.name);
            check_stream(s, &path)?;
            match self.stream_route(s, &path, adj) {
                Some(r) => {
                    let route = routes.intern(r);
                    streams.push(self.stream(spec_ix, s, &path, route));
                }
                None => self
                    .warnings
                    .push(format!("{path}: no route; stream not simulated")),
            }
        }
        Ok(streams)
    }

    /// Along the links the stream is allocated to, else the shortest way.
    fn stream_route(
        &mut self,
        s: &StreamSpec,
        path: &str,
        adj: &domains::Adjacency,
    ) -> Option<Vec<u32>> {
        if s.allocated_links.is_empty() {
            return self.shortest(s, None, adj);
        }
        let r = self.shortest(s, Some(&s.allocated_links), adj);
        if r.as_ref()
            .is_some_and(|r| r.len() == s.allocated_links.len())
        {
            return r;
        }
        self.warnings.push(format!(
            "{path}: allocated links do not form a path {} -> {}{}; using the shortest path",
            self.spec.nodes[s.talker].name,
            self.spec.nodes[s.listener].name,
            if r.is_some() {
                " (some allocations unused)"
            } else {
                ""
            }
        ));
        self.shortest(s, None, adj)
    }

    /// Breadth first over the allowed links. What lies between must be bridges, and the ends'
    /// ports the ones the stream names.
    fn shortest(
        &self,
        s: &StreamSpec,
        allowed: Option<&[usize]>,
        adj: &domains::Adjacency,
    ) -> Option<Vec<u32>> {
        let (src, dst) = (s.talker, s.listener);
        let named = |port: usize, of: usize, want: Option<usize>| {
            want.is_none_or(|p| port == self.nodes[of].port_base + p)
        };
        let mut prev: Vec<Option<(usize, usize)>> = vec![None; self.nodes.len()];
        let mut seen = vec![false; self.nodes.len()];
        let mut q = VecDeque::from([src]);
        seen[src] = true;
        while let Some(u) = q.pop_front() {
            if u == dst {
                break;
            }
            if u != src && self.spec.nodes[u].kind != NodeKind::Bridge {
                continue;
            }
            for &(port, v, li) in &adj[u] {
                if allowed.is_some_and(|a| !a.contains(&li)) || seen[v] {
                    continue;
                }
                let into = self.ports[port].peer;
                if (u == src && !named(port, src, s.talker_port))
                    || (v == dst && into.is_some_and(|p| !named(p, dst, s.listener_port)))
                {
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
    }

    fn stream(&mut self, spec_ix: usize, s: &StreamSpec, path: &str, route: u32) -> StreamRt {
        let seed = self.spec.sim.seed;
        let sizes = FrameSizes::new(&s.traffic, path, seed, &mut self.obs);
        StreamRt {
            name: s.name.clone(),
            spec_ix,
            mcast: None,
            pipeline_triggered: false,
            next_k: 0,
            what: self.obs.what(&s.name),
            talker: s.talker,
            listener: s.listener,
            route,
            pcp: s.traffic.pcp,
            period_local_ns: s.traffic.period_s.as_ns(),
            load_multiplier: None,
            phase_local_ns: s.traffic.phase_s.as_ns(),
            plan: Arc::new(FramePlan::new(&s.traffic)),
            sizes,
            ip: s.traffic.ip_version,
            mtu: s.traffic.mtu_b.0 as u32,
            vlan: s.traffic.vlan_tagged || s.traffic.vid.is_some(),
            deadline_ns: s.deadline_s.map(s_to_ns),
            frames: HashMap::new(),
            released: 0,
            released_counted: 0,
            delivered: 0,
            lost: 0,
            deadline_misses: 0,
            first_bad: None,
            latencies_ns: Vec::new(),
            e2e_latencies_ns: Vec::new(),
            max_latency_ns: None,
            max_span_ns: 0,
            id_released: self.obs.num(format!("{path}.framesReleased"), "1", 0.0),
            id_delivered: self.obs.num(format!("{path}.framesDelivered"), "1", 0.0),
            id_lost: self.obs.num(format!("{path}.framesLost"), "1", 0.0),
            id_misses: self.obs.num(format!("{path}.deadlineMisses"), "1", 0.0),
            id_latency: self.obs.num(format!("{path}.lastLatency"), "s", 0.0),
        }
    }

    fn domains(
        &mut self,
        adj: &domains::Adjacency,
        routes: &mut Routes,
    ) -> Result<Vec<domains::DomainRun>, String> {
        let topo = domains::Topology {
            spec: self.spec,
            ports: &self.ports,
            adj,
        };
        let mut intern = |r| routes.intern(r);
        (0..self.reach.len())
            .map(|d| {
                let (nodes, obs, warnings) = (&mut self.nodes, &mut self.obs, &mut self.warnings);
                domains::build(d, &topo, nodes, &mut intern, obs, warnings)
            })
            .collect()
    }
}

/// The node's oscillators, the main one first, with the drift drawn for each.
fn oscillators(n: &NodeSpec, path: &str, seed: u64) -> (Vec<Clock>, Vec<f64>) {
    let main = ("clock", &n.clock);
    let others = n.other_clocks.iter().map(|c| (c.name.as_str(), &c.clock));
    std::iter::once(main)
        .chain(others)
        .map(|(name, clock)| {
            let mut rng = Rng::for_path(seed, &format!("{path}.{name}"));
            oscillator(clock, &mut rng)
        })
        .unzip()
}

/// An end station's token bucket, full at the start.
fn shaper(n: &NodeSpec) -> Option<ShaperRt> {
    let sh = n.egress_shaper.filter(|_| n.bridge.is_none())?;
    Some(ShaperRt {
        rate_bps: sh.rate_bps.0,
        burst_bits: sh.burst_b.bits(),
        tokens: sh.burst_b.bits(),
        at: 0,
        wake: None,
    })
}

fn validate(spec: &NetSpec) -> Result<(), String> {
    domains::validate(spec)?;
    runnable::validate(spec)?;
    pipeline::validate(spec)?;
    cpu::validate(spec)?;
    startup::validate(spec)?;
    igmp::validate(spec)
}

fn check_port(p: &PortSpec, path: &str) -> Result<(), String> {
    if p.gptp_vlan.is_some_and(|vid| !is_vlan_id(vid)) {
        return Err(format!("{path}: invalid gPTP VLAN"));
    }
    let smallest = |l: FrameSizeLimits| l.rx_untagged.min(l.rx_tagged).min(l.tx);
    if p.frame_size_limits.is_some_and(|l| smallest(l) < 64) {
        return Err(format!(
            "{path}: Ethernet frame limits must be at least 64 bytes"
        ));
    }
    if p.cell_size_b == Some(0) {
        return Err(format!("{path}: buffer cell size must be positive"));
    }
    Ok(())
}

fn check_stream(s: &StreamSpec, path: &str) -> Result<(), String> {
    runnable::traffic(&s.traffic, path)?;
    if let Some(vid) = s.traffic.vid.filter(|vid| !is_vlan_tag(*vid)) {
        return Err(format!("{path}: invalid VLAN ID {vid}"));
    }
    let group = s.group.as_deref().is_some_and(|g| !g.is_empty()) && !s.broadcast;
    if s.udp_multicast_v4.is_some_and(|(ip, port)| {
        !group
            || !(224..=239).contains(&ip[0])
            || port == 0
            || !matches!(s.traffic.ip_version, IpVersion::Ipv4)
    }) {
        return Err(format!("{path}: invalid IPv4 multicast UDP socket"));
    }
    if s.group_mac
        .is_some_and(|mac| !group || mac[0] & 1 == 0 || mac == [0xff; 6])
    {
        return Err(format!("{path}: invalid multicast group MAC binding"));
    }
    Ok(())
}
