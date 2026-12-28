//! Configuration and burst-bound checks matching all 9 checks of `sysml-net::check::CHECKS`.

use crate::spec::{Allow, LoopProtection, NetSpec, NodeKind, StreamSpec, TxPattern};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
pub use sysml_ir::Severity;

/// All 9 checks matching `sysml-net::check::CHECKS`.
pub const CHECKS: [&str; 9] = [
    "shared_port",
    "mac_clash",
    "ip_clash",
    "l2_loop",
    "vlan_mismatch",
    "link_overload",
    "coherent_burst_backlog",
    "buffer_overflow_risk",
    "management_overload",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub check: String,
    pub message: String,
    pub elements: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<String>,
    #[serde(default)]
    pub severity: Severity,
}

impl Finding {
    pub fn is_error(&self) -> bool {
        self.allowed.is_none() && self.severity == Severity::Error
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueBound {
    pub node: String,
    pub port: String,
    pub queue: u8,
    pub peak_burst_b: f64,
    pub capacity_b: Option<f64>,
    pub shared_buffer_b: Option<f64>,
    pub max_delay_s: f64,
    pub streams: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BurstReport {
    pub queues: Vec<QueueBound>,
    pub findings: Vec<Finding>,
}

/// Deterministic fallback MAC address for `(node_idx, port_idx)`.
pub fn derived_mac(node_idx: usize, port_idx: usize) -> String {
    format!(
        "02:00:5e:10:{:02x}:{:02x}",
        node_idx & 0xff,
        port_idx & 0xff
    )
}

/// Deterministic fallback IPv4 address for `(node_idx, port_idx)`.
pub fn derived_ip(node_idx: usize) -> String {
    format!("10.0.{}.{}", (node_idx / 250) + 1, (node_idx % 250) + 1)
}

/// Adjacency list indexed by `node_idx`: `(peer_node, local_port, peer_port, link_idx)`.
pub type AdjList = Vec<Vec<(usize, usize, usize, usize)>>;

pub fn build_adjacency(spec: &NetSpec) -> AdjList {
    let mut adj: AdjList = vec![Vec::new(); spec.nodes.len()];
    for (li, l) in spec.links.iter().enumerate() {
        let Some(an) = spec.node_idx(&l.a_node) else {
            continue;
        };
        let Some(bn) = spec.node_idx(&l.b_node) else {
            continue;
        };
        let Some((ap, _)) = spec.nodes[an].port(&l.a_port) else {
            continue;
        };
        let Some((bp, _)) = spec.nodes[bn].port(&l.b_port) else {
            continue;
        };
        adj[an].push((bn, ap, bp, li));
        adj[bn].push((an, bp, ap, li));
    }
    adj
}

/// Effective cable speed (bit/s) for a link: minimum of its two endpoint ports.
pub fn link_speed_bps(spec: &NetSpec, link_idx: usize) -> f64 {
    let l = &spec.links[link_idx];
    let a = spec
        .node_idx(&l.a_node)
        .and_then(|n| spec.nodes[n].port(&l.a_port))
        .map(|(_, p)| p.link_speed_bps)
        .unwrap_or(1e9);
    let b = spec
        .node_idx(&l.b_node)
        .and_then(|n| spec.nodes[n].port(&l.b_port))
        .map(|(_, p)| p.link_speed_bps)
        .unwrap_or(1e9);
    a.min(b)
}

/// A routed hop sequence: `(src_node, out_port, link_idx, dst_node, in_port)`.
pub type HopPath = Vec<(usize, usize, usize, usize, usize)>;

/// Shortest hop path for a stream as `(node, out_port, link_idx, next_node, next_in_port)`.
/// If `vlan_strict` is true, only traverses links whose ports carry `vlan`.
pub fn shortest_path(
    spec: &NetSpec,
    adj: &AdjList,
    src_node: usize,
    src_port: usize,
    dst_node: usize,
    vlan: u16,
    vlan_strict: bool,
) -> Option<HopPath> {
    if src_node == dst_node {
        return Some(Vec::new());
    }
    let mut visited = vec![false; spec.nodes.len()];
    let mut prev: Vec<Option<(usize, usize, usize, usize)>> = vec![None; spec.nodes.len()];
    let mut q = VecDeque::new();
    visited[src_node] = true;
    q.push_back(src_node);
    while let Some(u) = q.pop_front() {
        for &(v, lp, rp, li) in &adj[u] {
            if u == src_node && lp != src_port {
                continue;
            }
            if u != src_node && spec.nodes[u].bridge.is_none() {
                continue;
            }
            if vlan_strict
                && (!spec.nodes[u].ports[lp].vlans.contains(&vlan)
                    || !spec.nodes[v].ports[rp].vlans.contains(&vlan))
            {
                continue;
            }
            if visited[v] {
                continue;
            }
            visited[v] = true;
            prev[v] = Some((u, lp, li, rp));
            if v == dst_node {
                let mut hops = Vec::new();
                let mut cur = dst_node;
                while let Some((pu, plp, pli, prp)) = prev[cur] {
                    hops.push((pu, plp, pli, cur, prp));
                    cur = pu;
                }
                hops.reverse();
                return Some(hops);
            }
            q.push_back(v);
        }
    }
    None
}

fn find_allow(allows: &[Allow], check: &str) -> Option<String> {
    allows
        .iter()
        .find(|a| a.check == check && !a.reason.trim().is_empty())
        .map(|a| a.reason.clone())
}

/// Run configuration checks (shared port, MAC/IP clash, L2 loop, VLAN mismatch).
pub fn check_config(spec: &NetSpec) -> Vec<Finding> {
    let adj = build_adjacency(spec);
    let mut out = Vec::new();
    check_shared_ports(spec, &mut out);
    check_mac_and_ip_clashes(spec, &adj, &mut out);
    check_l2_loops(spec, &adj, &mut out);
    check_vlan_mismatches(spec, &adj, &mut out);
    out
}

/// Run all 9 checks (configuration checks, management overload, link overload, and burst bounds).
pub fn check_all(spec: &NetSpec) -> (Vec<Finding>, BurstReport) {
    let adj = build_adjacency(spec);
    let mut out = check_config(spec);
    check_management_overload(spec, &mut out);
    let burst = compute_burst_bounds(spec, &adj);
    out.extend(burst.findings.iter().cloned());
    (out, burst)
}

fn check_shared_ports(spec: &NetSpec, out: &mut Vec<Finding>) {
    let mut seen: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for l in &spec.links {
        seen.entry((l.a_node.clone(), l.a_port.clone()))
            .or_default()
            .push(l.name.clone());
        seen.entry((l.b_node.clone(), l.b_port.clone()))
            .or_default()
            .push(l.name.clone());
    }
    for ((node, port), links) in seen {
        if links.len() > 1 {
            let allowed = spec
                .node_idx(&node)
                .and_then(|ni| spec.nodes[ni].port(&port))
                .and_then(|(_, p)| find_allow(&p.allow, "shared_port"));
            out.push(Finding {
                check: "shared_port".into(),
                message: format!(
                    "{}.{node}.{port} has {} links attached ({})",
                    spec.system,
                    links.len(),
                    links.join(", ")
                ),
                elements: links
                    .iter()
                    .map(|l| format!("{}.{l}", spec.system))
                    .collect(),
                allowed,
                severity: Severity::Error,
            });
        }
    }
}

fn vlan_components(spec: &NetSpec, adj: &AdjList, vlan: u16) -> Vec<Vec<(usize, usize)>> {
    let mut visited: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut comps = Vec::new();
    for (ni, node) in spec.nodes.iter().enumerate() {
        for (pi, port) in node.ports.iter().enumerate() {
            if !port.vlans.contains(&vlan) || visited.contains(&(ni, pi)) {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            visited.insert((ni, pi));
            q.push_back((ni, pi));
            while let Some((un, up)) = q.pop_front() {
                comp.push((un, up));
                if spec.nodes[un].bridge.is_some() {
                    for (op, oport) in spec.nodes[un].ports.iter().enumerate() {
                        if oport.vlans.contains(&vlan) && visited.insert((un, op)) {
                            q.push_back((un, op));
                        }
                    }
                }
                for &(vn, lp, rp, _) in &adj[un] {
                    if lp == up
                        && spec.nodes[vn].ports[rp].vlans.contains(&vlan)
                        && visited.insert((vn, rp))
                    {
                        q.push_back((vn, rp));
                    }
                }
            }
            comps.push(comp);
        }
    }
    comps
}

fn check_mac_and_ip_clashes(spec: &NetSpec, adj: &AdjList, out: &mut Vec<Finding>) {
    let vlans: BTreeSet<u16> = spec
        .nodes
        .iter()
        .flat_map(|n| n.ports.iter().flat_map(|p| p.vlans.iter().copied()))
        .collect();
    for vlan in vlans {
        for comp in vlan_components(spec, adj, vlan) {
            let mut macs: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
            let mut ips: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
            for &(ni, pi) in &comp {
                let p = &spec.nodes[ni].ports[pi];
                let mac = p.mac.clone().unwrap_or_else(|| derived_mac(ni, pi));
                macs.entry(mac.to_lowercase()).or_default().push((ni, pi));
                if spec.nodes[ni].kind != NodeKind::Bridge {
                    let ip = p.ip.clone().unwrap_or_else(|| derived_ip(ni));
                    ips.entry(ip).or_default().push((ni, pi));
                }
            }
            emit_clash(spec, vlan, "mac_clash", "MAC", macs, out);
            emit_clash(spec, vlan, "ip_clash", "IP", ips, out);
        }
    }
}

fn emit_clash(
    spec: &NetSpec,
    vlan: u16,
    check: &str,
    label: &str,
    groups: BTreeMap<String, Vec<(usize, usize)>>,
    out: &mut Vec<Finding>,
) {
    for (addr, ports) in groups {
        if ports.len() < 2 {
            continue;
        }
        // Only flag an IP clash when two distinct nodes share the IP.
        if check == "ip_clash" {
            let unique_nodes: BTreeSet<usize> = ports.iter().map(|(n, _)| *n).collect();
            if unique_nodes.len() < 2 {
                continue;
            }
        }
        let allowed = ports
            .iter()
            .find_map(|&(ni, pi)| find_allow(&spec.nodes[ni].ports[pi].allow, check));
        let elems: Vec<String> = ports
            .iter()
            .map(|&(ni, pi)| {
                format!(
                    "{}.{}.{}",
                    spec.system, spec.nodes[ni].name, spec.nodes[ni].ports[pi].name
                )
            })
            .collect();
        out.push(Finding {
            check: check.into(),
            message: format!(
                "duplicate {label} `{addr}` in VLAN {vlan}: {}",
                elems.join(", ")
            ),
            elements: elems,
            allowed,
            severity: Severity::Error,
        });
    }
}

fn check_l2_loops(spec: &NetSpec, adj: &AdjList, out: &mut Vec<Finding>) {
    let mut visited = vec![false; spec.nodes.len()];
    for start in 0..spec.nodes.len() {
        if visited[start] || spec.nodes[start].bridge.is_none() {
            continue;
        }
        let mut parent: Vec<Option<(usize, usize)>> = vec![None; spec.nodes.len()];
        let mut stack = vec![start];
        visited[start] = true;
        while let Some(u) = stack.pop() {
            for &(v, _, _, li) in &adj[u] {
                if spec.nodes[v].bridge.is_none() || v == u {
                    continue;
                }
                if !visited[v] {
                    visited[v] = true;
                    parent[v] = Some((u, li));
                    stack.push(v);
                } else if parent[u].map(|(_, pli)| pli) != Some(li) && u < v {
                    let stp_ok = [u, v].iter().any(|&n| {
                        spec.nodes[n]
                            .bridge
                            .as_ref()
                            .is_some_and(|b| b.loop_protection == LoopProtection::Stp)
                    });
                    if stp_ok {
                        continue;
                    }
                    let allowed = find_allow(&spec.links[li].allow, "l2_loop")
                        .or_else(|| {
                            spec.nodes[u]
                                .bridge
                                .as_ref()
                                .and_then(|b| find_allow(&b.allow, "l2_loop"))
                        })
                        .or_else(|| {
                            spec.nodes[v]
                                .bridge
                                .as_ref()
                                .and_then(|b| find_allow(&b.allow, "l2_loop"))
                        });
                    out.push(Finding {
                        check: "l2_loop".into(),
                        message: format!(
                            "L2 bridge loop closed by link `{}` ({} <-> {}) with no loop protection",
                            spec.links[li].name, spec.nodes[u].name, spec.nodes[v].name
                        ),
                        elements: vec![
                            format!("{}.{}", spec.system, spec.links[li].name),
                            format!("{}.{}", spec.system, spec.nodes[u].name),
                            format!("{}.{}", spec.system, spec.nodes[v].name),
                        ],
                        allowed,
                        severity: Severity::Error,
                    });
                }
            }
        }
    }
}

fn check_vlan_mismatches(spec: &NetSpec, adj: &AdjList, out: &mut Vec<Finding>) {
    for s in &spec.streams {
        let (Some(sn), Some(dn)) = (spec.node_idx(&s.from_node), spec.node_idx(&s.to_node)) else {
            continue;
        };
        let (Some((sp, sport)), Some((_dp, dport))) = (
            spec.nodes[sn].port(&s.from_port),
            spec.nodes[dn].port(&s.to_port),
        ) else {
            continue;
        };
        let has_strict = shortest_path(spec, adj, sn, sp, dn, s.vlan, true).is_some();
        if has_strict {
            continue;
        }
        let has_any = shortest_path(spec, adj, sn, sp, dn, s.vlan, false).is_some();
        if !has_any {
            continue;
        }
        let allowed = find_allow(&s.allow, "vlan_mismatch")
            .or_else(|| find_allow(&dport.allow, "vlan_mismatch"))
            .or_else(|| find_allow(&sport.allow, "vlan_mismatch"));
        out.push(Finding {
            check: "vlan_mismatch".into(),
            message: format!(
                "stream `{}` (VLAN {}) has a physical path {} -> {}, but at least one port on the path does not carry VLAN {}",
                s.name, s.vlan, s.from_node, s.to_node, s.vlan
            ),
            elements: vec![
                format!("{}.{}", spec.system, s.name),
                format!("{}.{}.{}", spec.system, s.from_node, s.from_port),
                format!("{}.{}.{}", spec.system, s.to_node, s.to_port),
            ],
            allowed,
            severity: Severity::Error,
        });
    }
}

fn check_management_overload(spec: &NetSpec, out: &mut Vec<Finding>) {
    for (ni, n) in spec.nodes.iter().enumerate() {
        let Some(b) = &n.bridge else { continue };
        let Some(cap_mps) = b.management_capacity_mps else {
            continue;
        };
        let sync_rate = 1.0 / spec.gptp.sync_interval_s().max(1e-6);
        let pdelay_rate = 1.0 / spec.gptp.pdelay_interval_s().max(1e-6);
        let ptp_mps = (n.ports.len() as f64) * (2.0 * sync_rate + 3.0 * pdelay_rate);
        let load = (ptp_mps / cap_mps.max(1.0)) + b.management_bg_load.unwrap_or(0.0);
        let severity = if load >= 1.0 {
            Severity::Error
        } else if load >= 0.7 {
            Severity::Warning
        } else {
            continue;
        };
        let path = format!("{}.{}", spec.system, spec.nodes[ni].name);
        out.push(Finding {
            check: "management_overload".into(),
            message: format!(
                "{path}.management: gPTP and background work take {:.0}% of its CPU",
                load * 100.0
            ),
            elements: vec![path],
            allowed: find_allow(&b.allow, "management_overload"),
            severity,
        });
    }
}

fn stream_wire_bytes_per_frame(s: &StreamSpec) -> f64 {
    let payload = s.bytes_per_frame.max(1.0);
    let pay_per_dg = s.udp_payload_b.max(1.0) as u32;
    let mut total = 0.0;
    let mut left = payload.round() as u32;
    while left > 0 {
        let dg = left.min(pay_per_dg);
        for fsz in crate::sim::fragment_sizes(dg, s.ip, s.mtu, true) {
            total += (fsz + 20) as f64; // +20 B preamble/SFD/IFG
        }
        left -= dg;
    }
    total
}

fn compute_burst_bounds(spec: &NetSpec, adj: &AdjList) -> BurstReport {
    let mut avg_bps: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut burst_b: BTreeMap<(usize, usize, u8), (f64, Vec<String>)> = BTreeMap::new();
    let mut port_link: BTreeMap<(usize, usize), usize> = BTreeMap::new();

    for s in &spec.streams {
        let (Some(sn), Some(dn)) = (spec.node_idx(&s.from_node), spec.node_idx(&s.to_node)) else {
            continue;
        };
        let (Some((sp, _)), Some((_dp, _))) = (
            spec.nodes[sn].port(&s.from_port),
            spec.nodes[dn].port(&s.to_port),
        ) else {
            continue;
        };
        let Some(hops) = shortest_path(spec, adj, sn, sp, dn, s.vlan, true) else {
            continue;
        };
        let wire_frame_b = stream_wire_bytes_per_frame(s);
        let rate_bps = wire_frame_b * 8.0 / s.period_s.max(1e-9);
        let peak_b = match s.pattern {
            TxPattern::SingleBurst => wire_frame_b,
            TxPattern::PerLineBurst => wire_frame_b / s.lines_per_frame.max(1) as f64,
            TxPattern::Paced => {
                let dgs = (s.bytes_per_frame / s.udp_payload_b.max(1.0))
                    .ceil()
                    .max(1.0);
                wire_frame_b / dgs
            }
        };
        for (u, lp, li, _, _) in hops {
            port_link.insert((u, lp), li);
            *avg_bps.entry((u, lp)).or_default() += rate_bps;
            let q = spec.nodes[u].ports[lp].pcp_to_queue[(s.pcp as usize).min(7)].min(7);
            let entry = burst_b.entry((u, lp, q)).or_default();
            entry.0 += peak_b;
            entry.1.push(s.name.clone());
        }
    }

    let mut report = BurstReport::default();
    for ((u, lp), bps) in avg_bps {
        let speed = port_link
            .get(&(u, lp))
            .map(|&li| link_speed_bps(spec, li))
            .unwrap_or(spec.nodes[u].ports[lp].link_speed_bps);
        if bps > speed {
            let path = format!(
                "{}.{}.{}",
                spec.system, spec.nodes[u].name, spec.nodes[u].ports[lp].name
            );
            report.findings.push(Finding {
                check: "link_overload".into(),
                message: format!(
                    "{path}: average traffic {:.2} Mbps exceeds link speed {:.2} Mbps",
                    bps / 1e6,
                    speed / 1e6
                ),
                elements: vec![path],
                allowed: find_allow(&spec.nodes[u].ports[lp].allow, "link_overload"),
                severity: Severity::Error,
            });
        }
    }

    for ((u, lp, q), (peak_b, streams)) in burst_b {
        let port = &spec.nodes[u].ports[lp];
        let cap_b = port.queue_capacity_b[q as usize];
        let shared_b = spec.nodes[u]
            .bridge
            .as_ref()
            .and_then(|b| b.shared_buffer_b);
        let speed = port_link
            .get(&(u, lp))
            .map(|&li| link_speed_bps(spec, li))
            .unwrap_or(port.link_speed_bps);
        let max_delay_s = peak_b * 8.0 / speed.max(1.0);
        let path = format!("{}.{}.{}.q{q}", spec.system, spec.nodes[u].name, port.name);
        if streams.len() >= 2 {
            report.findings.push(Finding {
                check: "coherent_burst_backlog".into(),
                message: format!(
                    "{path}: {} aligned bursts sum to {:.0} B (worst queueing delay {:.2} us)",
                    streams.len(),
                    peak_b,
                    max_delay_s * 1e6
                ),
                elements: vec![path.clone()],
                allowed: None,
                severity: Severity::Info,
            });
        }
        let over_q = cap_b.is_some_and(|c| peak_b > c);
        let over_s = shared_b.is_some_and(|c| peak_b > c);
        if over_q || over_s {
            let lim = if over_q { cap_b } else { shared_b }.unwrap_or(0.0);
            let allowed = find_allow(&port.allow, "buffer_overflow_risk").or_else(|| {
                spec.nodes[u]
                    .bridge
                    .as_ref()
                    .and_then(|b| find_allow(&b.allow, "buffer_overflow_risk"))
            });
            report.findings.push(Finding {
                check: "buffer_overflow_risk".into(),
                message: format!(
                    "{path}: worst-case aligned burst {:.0} B exceeds buffer limit {:.0} B",
                    peak_b, lim
                ),
                elements: vec![path],
                allowed,
                severity: Severity::Warning,
            });
        }
        report.queues.push(QueueBound {
            node: spec.nodes[u].name.clone(),
            port: port.name.clone(),
            queue: q,
            peak_burst_b: peak_b,
            capacity_b: cap_b,
            shared_buffer_b: shared_b,
            max_delay_s,
            streams,
        });
    }
    report
}
