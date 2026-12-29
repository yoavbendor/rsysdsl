//! Minimal path, clock-init, and fragmentation helpers used only by `net_wasm`.

use std::collections::VecDeque;

use crate::net_spec::{ClockSpec, IpVersion, NetSpec};

pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn for_path(seed: u64, path: &str) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in path.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Self(h ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) * (1.0 / (1u64 << 53) as f64)
    }

    fn symmetric(&mut self, bound: f64) -> f64 {
        (2.0 * self.unit() - 1.0) * bound
    }
}

pub(crate) struct Clock {
    pub base_l: f64,
    pub drift_ppm: f64,
}

impl Clock {
    pub(crate) fn from_spec(spec: &ClockSpec, rng: &mut Rng) -> Self {
        let drawn_drift = rng.symmetric(spec.nominal_drift_ppm);
        let drawn_off = rng.symmetric(spec.initial_offset_s);
        Self {
            base_l: spec.start_offset_s.unwrap_or(drawn_off) * 1e9,
            drift_ppm: spec.drift_ppm.unwrap_or(drawn_drift),
        }
    }
}

pub(crate) type AdjList = Vec<Vec<(usize, usize, usize, usize)>>;
pub(crate) type HopPath = Vec<(usize, usize, usize, usize, usize)>;

pub(crate) fn build_adjacency(spec: &NetSpec) -> AdjList {
    let mut adj: AdjList = vec![Vec::new(); spec.nodes.len()];
    for (li, l) in spec.links.iter().enumerate() {
        let (Some(an), Some(bn)) = (spec.node_idx(&l.a_node), spec.node_idx(&l.b_node)) else {
            continue;
        };
        let (Some((ap, _)), Some((bp, _))) = (
            spec.nodes[an].port(&l.a_port),
            spec.nodes[bn].port(&l.b_port),
        ) else {
            continue;
        };
        adj[an].push((bn, ap, bp, li));
        adj[bn].push((an, bp, ap, li));
    }
    adj
}

pub(crate) fn link_speed_bps(spec: &NetSpec, link_idx: usize) -> f64 {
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

pub(crate) fn shortest_path(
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
            let vlan_ok = !vlan_strict
                || (spec.nodes[u].ports[lp].vlans.contains(&vlan)
                    && spec.nodes[v].ports[rp].vlans.contains(&vlan));
            if !vlan_ok || visited[v] {
                continue;
            }
            visited[v] = true;
            prev[v] = Some((u, lp, li, rp));
            if v == dst_node {
                return Some(unwind_path(&prev, dst_node));
            }
            q.push_back(v);
        }
    }
    None
}

fn unwind_path(prev: &[Option<(usize, usize, usize, usize)>], dst: usize) -> HopPath {
    let mut hops = Vec::new();
    let mut cur = dst;
    while let Some((pu, plp, pli, prp)) = prev[cur] {
        hops.push((pu, plp, pli, cur, prp));
        cur = pu;
    }
    hops.reverse();
    hops
}

pub(crate) fn fragment_sizes(datagram_b: u32, ip: IpVersion, mtu: u32, tagged: bool) -> Vec<u32> {
    let l2 = if tagged { 18 } else { 14 };
    let ip_hdr = match ip {
        IpVersion::Ipv4 => 20,
        IpVersion::Ipv6 => 40,
    };
    if ip_hdr + datagram_b <= mtu {
        return vec![l2 + ip_hdr + datagram_b];
    }
    let frag_hdr = match ip {
        IpVersion::Ipv4 => 0,
        IpVersion::Ipv6 => 8,
    };
    let max_chunk = (mtu.saturating_sub(ip_hdr + frag_hdr) / 8).max(1) * 8;
    let mut left = datagram_b;
    let mut out = Vec::new();
    while left > 0 {
        let take = left.min(max_chunk);
        out.push(l2 + ip_hdr + frag_hdr + take);
        left -= take;
    }
    out
}
