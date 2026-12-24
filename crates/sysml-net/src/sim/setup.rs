//! From a [`NetSpec`] to a simulator that is ready to run.

use super::*;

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
pub(super) fn release_groups(t: &TrafficSpec) -> Vec<(f64, Vec<u32>)> {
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

impl NetSim {
    pub fn new(spec: NetSpec) -> Result<Self, String> {
        let sys = spec.system.clone();
        let seed = spec.sim.seed;
        domains::validate(&spec)?;
        pipeline::validate(&spec)?;
        let reach = domains::reach(&spec);
        let app_domains = domains::time_domains(&spec, &reach)?;
        let mut obs = Observer::new(spec.sim.trace_level, s_to_ns(spec.sim.warmup_s));
        let mut warnings = spec.warnings.clone();

        // ---- nodes and ports ----
        let mut nodes = Vec::new();
        let mut ports: Vec<PortRt> = Vec::new();
        for n in &spec.nodes {
            classify::validate_queue_maps(n)?;
            classify::validate(n)?;
            mcu::validate(n)?;
            let path = format!("{sys}.{}", n.name);
            let mut rng = Rng::for_path(seed, &format!("{path}.clock"));
            let (osc0, drawn0) = oscillator(&n.clock, &mut rng);
            let mut oscs = vec![osc0];
            let mut drawn_drifts = vec![drawn0];
            for c in &n.other_clocks {
                let mut rng = Rng::for_path(seed, &format!("{path}.{}", c.name));
                let (osc, drawn) = oscillator(&c.clock, &mut rng);
                oscs.push(osc);
                drawn_drifts.push(drawn);
            }
            let port_base = ports.len();
            let l2 = l2::L2Runtime::new(n, port_base)?;
            for (pi, p) in n.ports.iter().enumerate() {
                if p.gptp_vlan.is_some_and(|vid| !is_vlan_id(vid)) {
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
                if p.cell_size_b == Some(0) {
                    return Err(format!(
                        "{path}.{}: buffer cell size must be positive",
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
                    clock: n.clock_of_port(pi),
                    ts_at_phy: n
                        .clocks()
                        .nth(n.clock_of_port(pi))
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
                    external_replace_tx: false,
                    external_ptp_channel: false,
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
            let ni = nodes.len();
            let (ids, (id_reasm, id_reasm_drops)) = domains::ClockIds::new(
                &mut obs,
                &domains::clock_path(&spec, ni, reach[0][ni].unwrap_or(0), 0),
                oscs[reach[0][ni].unwrap_or(0)].base_l * 1e-9,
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
                            let path = domains::clock_path(&spec, ni, clk, d);
                            let off = oscs[clk].base_l * 1e-9;
                            domains::ClockIds::new(&mut obs, &path, off, |_| ()).0
                        }),
                    };
                    let servo = &n.clocks().nth(clk).unwrap_or(&n.clock).servo;
                    domains::NodeDomain::new(clk, oscs[clk].clone(), servo, member, ids)
                })
                .collect();
            let rx_sink = (n.bridge.is_none())
                .then_some(n.host.rx_sink_rate_bps)
                .flatten()
                .map(|rate_bps| pipeline::RxSinkRt {
                    rate_bps,
                    buffer_b: n.host.rx_sink_buffer_b.unwrap_or(1_000_000.0),
                    queued_b: 0.0,
                    last_ns: 0,
                    drops: 0,
                    id_drops: obs.num(format!("{path}.stack.storageDrops"), "1", 0.0),
                });
            let mcu = n.bridge.as_ref().and_then(|b| {
                let m = b.management.as_ref()?;
                let rt = mcu::McuRt::new(m, &b.tcam, &path, seed, &mut obs);
                Some(Box::new(rt))
            });
            nodes.push(NodeRt {
                name: n.name.clone(),
                mcu,
                oscs,
                drawn_drifts,
                domains: node_domains,
                app_domain: app_domains[ni],
                pdelay: Vec::new(),
                id_reasm,
                id_reasm_drops,
                id_shared,
                loc: obs.loc(&path),
                loc_stack: obs.loc(&format!("{path}.stack")),
                path,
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
                shared_cell_size_b: n.ports.iter().find_map(|p| p.cell_size_b),
                shared_slots: Vec::new(),
                free_shared_slots: Vec::new(),
                host: n.host.clone(),
                rx_sink,
                reasm: HashMap::new(),
                reasm_used: 0,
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
        let adj = domains::adjacency(&spec);
        let is_bridge = |i: usize| spec.nodes[i].kind == NodeKind::Bridge;
        // BFS over allowed links; intermediates must be bridges, and the ends' ports the ones a
        // stream names.
        let bfs = |s: &StreamSpec, allowed: Option<&[usize]>| -> Option<Vec<u32>> {
            let (src, dst) = (s.talker, s.listener);
            let named = |port: usize, of: usize, want: Option<usize>| {
                want.is_none_or(|p| port == nodes[of].port_base + p)
            };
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
                    let into = ports[port].peer;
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
            if let Some(vid) = s.traffic.vid {
                if !is_vlan_tag(vid) {
                    return Err(format!("{sys}.{}: invalid VLAN ID {vid}", s.name));
                }
            }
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
                bfs(s, None)
            } else {
                match bfs(s, Some(&s.allocated_links)) {
                    Some(r) if r.len() == s.allocated_links.len() => Some(r),
                    other => {
                        warnings.push(format!(
                            "{path}: allocated links do not form a path {} -> {}{}; using the shortest path",
                            spec.nodes[s.talker].name,
                            spec.nodes[s.listener].name,
                            if other.is_some() { " (some allocations unused)" } else { "" }
                        ));
                        bfs(s, None)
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
                pipeline_triggered: false,
                next_k: 0,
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
                vlan: s.traffic.vlan_tagged || s.traffic.vid.is_some(),
                deadline_ns: s.deadline_s.map(s_to_ns),
                frames: HashMap::new(),
                released: 0,
                released_counted: 0,
                delivered: 0,
                lost: 0,
                deadline_misses: 0,
                latencies_ns: Vec::new(),
                e2e_latencies_ns: Vec::new(),
                max_latency_ns: None,
                max_span_ns: 0,
                id_released: obs.num(format!("{path}.framesReleased"), "1", 0.0),
                id_delivered: obs.num(format!("{path}.framesDelivered"), "1", 0.0),
                id_lost: obs.num(format!("{path}.framesLost"), "1", 0.0),
                id_misses: obs.num(format!("{path}.deadlineMisses"), "1", 0.0),
                id_latency: obs.num(format!("{path}.lastLatency"), "s", 0.0),
            });
        }

        // ---- gPTP domains ----
        let topo = domains::Topology {
            spec: &spec,
            ports: &ports,
            adj: &adj,
        };
        let domain_runs = (0..reach.len())
            .map(|d| domains::build(d, &topo, &mut nodes, &mut intern, &mut obs, &mut warnings))
            .collect::<Result<Vec<_>, _>>()?;
        let any_wander = spec
            .nodes
            .iter()
            .flat_map(NodeSpec::clocks)
            .any(|c| c.drift_wander_ppm_per_s > 0.0);
        domains::warn_idle_clocks(&spec, &reach, &mut warnings);
        let cross = domains::cross_clocks(&spec, &reach, &app_domains, &mut obs);

        let sample_ns = s_to_ns(spec.sim.trace_sample_interval_s).max(1_000);
        let external_what = obs.what("external");
        let mut sim = NetSim {
            capture: None,
            count_traffic: false,
            forwarding: HashMap::new(),
            timing_activity: HashMap::new(),
            wire_activity: HashMap::new(),
            mcast: Vec::new(),
            mdb: Vec::new(),
            copies: None,
            duration_ns: s_to_ns(spec.sim.duration_s),
            sample_ns,
            spec,
            obs,
            nodes,
            ports,
            streams,
            routes,
            domains: domain_runs,
            any_wander,
            cross,
            events_handled: 0,
            warnings,
            queue: None,
            now_ns: 0,
            window_depth: 0,
            any_tcam: false,
            ptp_vals: Vec::new(),
            free_ptp_vals: Vec::new(),
            external_what,
            next_external_id: 1,
            pending_external: Vec::new(),
            external_delivered: 0,
            external_dropped: 0,
            external_rx: None,
            external_ptp_tx: None,
            mipi_channels: Vec::new(),
            mipi_fifo_ports: Vec::new(),
            pipelines: Vec::new(),
            mipi_to_pipelines: Vec::new(),
            stream_to_pipelines: Vec::new(),
            mipi_to_inputs: Vec::new(),
            stream_to_inputs: Vec::new(),
        };
        sim.window_depth = sim
            .spec
            .nodes
            .iter()
            .filter_map(|n| n.bridge.as_ref().map(|b| b.parser_depth_b as usize))
            .max()
            .unwrap_or(crate::net::packet::DEFAULT_WINDOW);
        sim.any_tcam = sim
            .nodes
            .iter()
            .any(|n| n.bridge.as_ref().is_some_and(|b| !b.tcam.is_empty()));
        sim.build_multicast();
        sim.copies = (sim.nodes.iter().any(|n| n.l2.is_some()) || !sim.mcast.is_empty())
            .then(copies::CopyTracker::default);
        sim.build_pipelines();
        Ok(sim)
    }
}
