//! Configuration checks on an elaborated network (PLAN P2): MAC addresses that clash in a
//! broadcast domain, IP addresses that clash in one, and layer-2 loops without loop protection.
//!
//! Each finding names the model elements involved. A finding is an error unless one of those
//! elements allows the check (`allow = ("mac_clash: <reason>")`): then it is kept, as allowed,
//! with the reason, so a model that simulates a fault on purpose says so in every report.
//!
//! The same function backs `rsysdsl net-check`, the simulator's run header and the
//! compile-time `sysml_net_check::check_network!` macro.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;
pub use sysml_ir::Severity;

use serde::{Deserialize, Serialize};

use crate::net::{PacketEdit, TcamAction, TcamRule};
use crate::spec::{Allow, LinkSpec, LoopProtection, NetSpec, StreamSpec};
use crate::wire;

/// The checks, by the name an `allow` uses.
pub const CHECKS: [&str; 10] = [
    "shared_port",
    "mac_clash",
    "ip_clash",
    "l2_loop",
    "vlan_mismatch",
    "link_overload",
    "coherent_burst_backlog",
    "buffer_overflow_risk",
    "management_overload",
    "processor_overload",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// One of [`CHECKS`].
    pub check: String,
    pub message: String,
    /// Model paths of the elements involved: ports, links, bridges.
    pub elements: Vec<String>,
    /// The reason an element gave for allowing this check; `None`: an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<String>,
    /// How bad it is when no element allows it. An error makes `net-check` and `check_network!`
    /// fail.
    #[serde(default)]
    pub severity: Severity,
}

impl Finding {
    pub fn is_error(&self) -> bool {
        self.allowed.is_none() && self.severity == Severity::Error
    }
}

/// `02:00:5e:10:00:01` or `02-00-5e-10-00-01`.
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut m = [0u8; 6];
    for (b, p) in m.iter_mut().zip(parts) {
        if p.len() != 2 {
            return None;
        }
        *b = u8::from_str_radix(p, 16).ok()?;
    }
    Some(m)
}

fn fmt_mac(m: &[u8; 6]) -> String {
    m.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A port's MAC: the model's `macAddress`, else derived from the structure.
pub fn mac_of(spec: &NetSpec, node: usize, port: usize) -> [u8; 6] {
    spec.nodes[node].ports[port]
        .mac
        .unwrap_or_else(|| wire::port_mac(node, port))
}

/// A node's IPv4 address: the first port's modelled IPv4 `ipAddress`, else derived.
pub fn ipv4_of(spec: &NetSpec, node: usize) -> [u8; 4] {
    spec.nodes[node]
        .ports
        .iter()
        .find_map(|p| match p.ip {
            Some(IpAddr::V4(a)) => Some(a.octets()),
            _ => None,
        })
        .unwrap_or_else(|| wire::ipv4_of(node))
}

/// A node's IPv6 address: the first port's modelled IPv6 `ipAddress`, else derived.
pub fn ipv6_of(spec: &NetSpec, node: usize) -> [u8; 16] {
    spec.nodes[node]
        .ports
        .iter()
        .find_map(|p| match p.ip {
            Some(IpAddr::V6(a)) => Some(a.octets()),
            _ => None,
        })
        .unwrap_or_else(|| wire::ipv6_of(node))
}

/// The IPv4 address a node uses on port `port`: that port's own, else the node's.
pub fn port_ipv4_of(spec: &NetSpec, node: usize, port: usize) -> [u8; 4] {
    match spec.nodes[node].ports[port].ip {
        Some(IpAddr::V4(a)) => a.octets(),
        _ => ipv4_of(spec, node),
    }
}

/// The IPv6 address a node uses on port `port`: that port's own, else the node's.
pub fn port_ipv6_of(spec: &NetSpec, node: usize, port: usize) -> [u8; 16] {
    match spec.nodes[node].ports[port].ip {
        Some(IpAddr::V6(a)) => a.octets(),
        _ => ipv6_of(spec, node),
    }
}

/// gPTP clockIdentity of the clock behind a node's port `port`, as EUI-64: from the MAC of the
/// port the clock is tied to, or of port 0 for the node's main clock.
pub fn clock_identity(spec: &NetSpec, node: usize, port: usize) -> [u8; 8] {
    let own = match spec.nodes[node].clock_of_port(port) {
        0 => 0,
        _ => port,
    };
    let m = mac_of(spec, node, own);
    [m[0], m[1], m[2], 0xff, 0xfe, m[3], m[4], m[5]]
}

/// (node, port) indexes.
type PortAt = (usize, usize);

/// Every check: the configuration findings the elaborator stored (`spec.findings`) and the
/// burst-alignment bounds ([`crate::sim::burst_bounds`]). The report is `None` when the
/// network cannot be set up for analysis; the reason is then a note.
pub fn check_all(spec: &NetSpec) -> (Vec<Finding>, Option<crate::sim::BurstReport>) {
    let mut out = spec.findings.clone();
    out.extend(management_overload(spec));
    out.extend(processor_overload(spec));
    let bounds = crate::sim::burst_bounds(spec).ok();
    out.extend(bounds.iter().flat_map(|r| r.findings.iter().cloned()));
    sysml_ir::codes::assert_registered(out.iter().map(|f| f.check.as_str()));
    (out, bounds)
}

/// Switches whose management controller cannot do the gPTP and background work it is given: from
/// a load of 1 on its queue fills and it drops messages.
fn management_overload(spec: &NetSpec) -> Vec<Finding> {
    let mut out = Vec::new();
    for (node, load) in crate::sim::management_loads(spec).unwrap_or_default() {
        let n = &spec.nodes[node];
        let path = format!("{}.{}", spec.system, n.name);
        let severity = match load {
            l if l >= 1.0 => Severity::Error,
            l if l >= 0.7 => Severity::Warning,
            _ => continue,
        };
        let effect = match severity {
            Severity::Error => "it cannot keep up and drops gPTP messages",
            _ => "little is left for table writes, flash writes and coinciding messages",
        };
        let bridge = n.bridge.as_ref();
        let work = match n.multicast_control().is_some_and(|c| c.software_forwarding) {
            true => ", the background work and multicast forwarded in software",
            false => " and the background work",
        };
        out.push(Finding {
            check: "management_overload".into(),
            message: format!(
                "{path}.management: gPTP of all ports and domains{work} take \
                 {:.0} % of its CPU: {effect}",
                load * 100.0
            ),
            elements: vec![path],
            allowed: bridge
                .and_then(|b| b.allow.iter().find(|a| a.check == "management_overload"))
                .map(|a| a.reason.clone()),
            severity,
        });
    }
    out
}

/// Stations whose CPU cannot do what their streams and pipelines ask of it.
fn processor_overload(spec: &NetSpec) -> Vec<Finding> {
    let mut out = Vec::new();
    for (node, load) in crate::sim::processor_loads(spec).unwrap_or_default() {
        let n = &spec.nodes[node];
        let path = format!("{}.{}", spec.system, n.name);
        let (severity, effect) = match load {
            l if l >= 1.0 => (Severity::Error, "work piles up, and its RAM fills"),
            l if l >= 0.7 => (Severity::Warning, "little is left when work coincides"),
            _ => continue,
        };
        let allowed = n.ports.iter().flat_map(|p| &p.allow);
        out.push(Finding {
            check: "processor_overload".into(),
            message: format!(
                "{path}.processor: receiving, the pipelines and sending take {:.0} % of its CPU: \
                 {effect}",
                load * 100.0
            ),
            elements: vec![path],
            allowed: allowed
                .clone()
                .find(|a| a.check == "processor_overload")
                .map(|a| a.reason.clone()),
            severity,
        });
    }
    out
}

/// The configuration checks (addresses and loops); `NetSpec::findings` holds their result.
pub fn check_config(spec: &NetSpec) -> Vec<Finding> {
    let g = Graph::new(spec);
    let mut out = shared_ports(spec, &g);
    out.extend(address_clashes(spec, &g));
    out.extend(loops(spec, &g));
    out.extend(refused_streams(spec, &g));
    out
}

/// Layer-2 forwarding elements: a bridge forwards between all its ports; an end station's
/// ports are separate (a host with two NICs does not bridge them).
struct Graph<'a> {
    spec: &'a NetSpec,
    /// Global index of each node's first port.
    base: Vec<usize>,
    vlans: BTreeSet<u16>,
}

impl<'a> Graph<'a> {
    fn new(spec: &'a NetSpec) -> Self {
        let mut base = Vec::new();
        let mut n = 0;
        for node in &spec.nodes {
            base.push(n);
            n += node.ports.len();
        }
        let vlans = spec
            .nodes
            .iter()
            .flat_map(|n| {
                let l2 = n.bridge.as_ref().and_then(|b| b.l2.as_ref());
                let ports = n.ports.iter().filter(move |_| l2.is_none());
                l2.into_iter()
                    .flat_map(|l2| l2.vlans.keys().copied())
                    .chain(ports.flat_map(|p| p.vlans.iter().copied()))
            })
            .collect();
        Graph { spec, base, vlans }
    }
    fn is_bridge(&self, node: usize) -> bool {
        self.spec.nodes[node].bridge.is_some()
    }
    /// The forwarding element a port belongs to.
    fn elem(&self, (node, port): (usize, usize)) -> usize {
        if self.is_bridge(node) {
            node
        } else {
            self.spec.nodes.len() + self.base[node] + port
        }
    }
    fn size(&self) -> usize {
        self.spec.nodes.len() + self.base.last().map_or(0, |b| b + 1) + 64
    }
    fn carries(&self, (node, port): (usize, usize), v: u16) -> bool {
        let n = &self.spec.nodes[node];
        let p = &n.ports[port];
        // With an L2 configuration, that is what the switch forwards by, not the port's own list.
        match n.bridge.as_ref().and_then(|b| b.l2.as_ref()) {
            Some(l2) => l2.vlans.get(&v).is_some_and(|d| d.ports.contains(&p.name)),
            None => p.vlans.contains(&v),
        }
    }
    /// The links that carry VLAN `v` (both ends are members).
    fn links_in(&self, v: u16) -> impl Iterator<Item = usize> + '_ {
        (0..self.spec.links.len()).filter(move |&i| {
            let l = &self.spec.links[i];
            self.carries(l.a, v) && self.carries(l.b, v)
        })
    }
    /// Broadcast domains of VLAN `v`: the root element of each forwarding element.
    fn domains(&self, v: u16) -> UnionFind {
        let mut uf = UnionFind::new(self.size());
        for i in self.links_in(v) {
            let l = &self.spec.links[i];
            uf.union(self.elem(l.a), self.elem(l.b));
        }
        uf
    }
    fn port_path(&self, (node, port): (usize, usize)) -> String {
        let n = &self.spec.nodes[node];
        format!("{}.{}.{}", self.spec.system, n.name, n.ports[port].name)
    }
    fn node_path(&self, node: usize) -> String {
        format!("{}.{}", self.spec.system, self.spec.nodes[node].name)
    }
}

struct UnionFind(Vec<usize>);

impl UnionFind {
    fn new(n: usize) -> Self {
        UnionFind((0..n).collect())
    }
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.0[r] != r {
            r = self.0[r];
        }
        let mut c = x;
        while self.0[c] != r {
            let next = self.0[c];
            self.0[c] = r;
            c = next;
        }
        r
    }
    /// False if `a` and `b` were already joined.
    fn union(&mut self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.find(a), self.find(b));
        self.0[ra] = rb;
        ra != rb
    }
}

fn allowed_by<'x>(allows: impl IntoIterator<Item = &'x Allow>, check: &str) -> Option<String> {
    allows
        .into_iter()
        .find(|a| a.check == check)
        .map(|a| a.reason.clone())
}

/// What a port answers to: its MAC, and its node's IP addresses on the node's first port.
fn addresses(spec: &NetSpec, g: &Graph) -> Vec<((usize, usize), String, String)> {
    let mut out = Vec::new();
    for (ni, n) in spec.nodes.iter().enumerate() {
        for (pi, port) in n.ports.iter().enumerate() {
            let at = (ni, pi);
            out.push((at, "mac_clash".into(), fmt_mac(&mac_of(spec, ni, pi))));
            if let Some(ip) = port.ip {
                out.push((at, "ip_clash".into(), ip.to_string()));
            } else if pi == 0 && !g.is_bridge(ni) {
                let v4 = std::net::Ipv4Addr::from(ipv4_of(spec, ni));
                let v6 = std::net::Ipv6Addr::from(ipv6_of(spec, ni));
                out.push((at, "ip_clash".into(), v4.to_string()));
                out.push((at, "ip_clash".into(), v6.to_string()));
            }
        }
    }
    out
}

/// Two ports with the same MAC or IP address in one broadcast domain (one VLAN, connected).
/// The same address in separate domains is not flagged.
/// A port takes one cable: with a second link, the simulator would use only one of them.
fn shared_ports(spec: &NetSpec, g: &Graph) -> Vec<Finding> {
    let mut cables: BTreeMap<PortAt, Vec<&LinkSpec>> = BTreeMap::new();
    for l in &spec.links {
        for end in [l.a, l.b] {
            cables.entry(end).or_default().push(l);
        }
    }
    cables.retain(|_, links| links.len() > 1);
    let find = |(at, links): (PortAt, Vec<&LinkSpec>)| {
        let names: Vec<&str> = links.iter().map(|l| l.name.as_str()).collect();
        let allow = spec.nodes[at.0].ports[at.1].allow.iter();
        Finding {
            check: "shared_port".into(),
            message: format!(
                "{} has {} cables: {}",
                g.port_path(at),
                names.len(),
                names.join(", ")
            ),
            elements: vec![g.port_path(at)],
            allowed: allowed_by(allow, "shared_port"),
            severity: Severity::Error,
        }
    };
    cables.into_iter().map(find).collect()
}

/// Streams whose listener throws every frame away, because its port is not in their VLAN. A rule
/// that rewrites the VLAN on the way could still make it fit, so such networks are not checked.
fn refused_streams(spec: &NetSpec, g: &Graph) -> Vec<Finding> {
    let edits_vlan = |e: &PacketEdit| {
        matches!(
            e,
            PacketEdit::Vlan(_) | PacketEdit::Untag | PacketEdit::Bytes { .. }
        )
    };
    let rewrites = |r: &TcamRule| {
        let by_action = matches!(r.action, TcamAction::Forward { vlan: Some(_), .. });
        by_action || r.ingress_vlan.is_some() || r.edits.iter().any(edits_vlan)
    };
    let mut rules = spec
        .nodes
        .iter()
        .filter_map(|n| n.bridge.as_ref())
        .flat_map(|b| &b.tcam);
    if rules.any(rewrites) {
        return Vec::new();
    }
    spec.streams
        .iter()
        .filter_map(|s| refused(spec, g, s))
        .collect()
}

fn refused(spec: &NetSpec, g: &Graph, s: &StreamSpec) -> Option<Finding> {
    // As the simulator tags it: with the stream's own VLAN, else the first of the talker's port.
    let first = || {
        spec.nodes[s.talker].ports[s.talker_port.unwrap_or(0)]
            .vlans
            .first()
            .copied()
    };
    let vid = s
        .traffic
        .vid
        .or_else(|| s.traffic.vlan_tagged.then(first).flatten())?;
    let ports = &spec.nodes[s.listener].ports;
    let listens = |p: usize| s.listener_port.is_none_or(|own| own == p);
    let mut own = (0..ports.len()).filter(|&p| listens(p));
    let admits = |p: usize| ports[p].vlans.is_empty() || ports[p].vlans.contains(&vid);
    if g.is_bridge(s.listener) || own.clone().any(admits) {
        return None;
    }
    let port = own.next()?;
    let at = g.port_path((s.listener, port));
    Some(Finding {
        check: "vlan_mismatch".into(),
        message: format!(
            "{at} is in VLAN {} and discards every frame of `{}`, which is in VLAN {vid}: \
             add {vid} to the port's `vlans`",
            join(&ports[port].vlans),
            s.name
        ),
        elements: vec![at],
        allowed: allowed_by(&ports[port].allow, "vlan_mismatch"),
        severity: Severity::Error,
    })
}

fn address_clashes(spec: &NetSpec, g: &Graph) -> Vec<Finding> {
    let addrs = addresses(spec, g);
    // (check, address, vlan, domain root) -> ports
    let mut groups: BTreeMap<(String, String, u16, usize), Vec<PortAt>> = BTreeMap::new();
    for v in &g.vlans {
        let mut uf = g.domains(*v);
        for (at, check, addr) in &addrs {
            if g.carries(*at, *v) {
                let root = uf.find(g.elem(*at));
                groups
                    .entry((check.clone(), addr.clone(), *v, root))
                    .or_default()
                    .push(*at);
            }
        }
    }
    // One finding per (check, address, set of ports), listing the VLANs it clashes in.
    let mut merged: BTreeMap<(String, String, Vec<PortAt>), Vec<u16>> = BTreeMap::new();
    for ((check, addr, v, _), mut ports) in groups {
        ports.sort();
        ports.dedup();
        if ports.len() > 1 {
            merged.entry((check, addr, ports)).or_default().push(v);
        }
    }
    merged
        .into_iter()
        .map(|((check, addr, ports), vlans)| {
            let elements: Vec<String> = ports.iter().map(|&p| g.port_path(p)).collect();
            let what = if check == "mac_clash" { "MAC" } else { "IP" };
            let allowed = allowed_by(
                ports
                    .iter()
                    .flat_map(|&(n, p)| spec.nodes[n].ports[p].allow.iter()),
                &check,
            );
            Finding {
                message: format!(
                    "{what} {addr} is on {} in one broadcast domain (VLAN {})",
                    elements.join(" and "),
                    join(&vlans)
                ),
                check,
                elements,
                allowed,
                severity: Severity::Error,
            }
        })
        .collect()
}

fn join(v: &[u16]) -> String {
    v.iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A cycle of links in one VLAN with a bridge on it that runs no loop protection. Flooded and
/// broadcast frames circulate in such a loop (the simulator shows it as a broadcast storm).
fn loops(spec: &NetSpec, g: &Graph) -> Vec<Finding> {
    // links of the cycle -> VLANs
    let mut cycles: BTreeMap<Vec<usize>, Vec<u16>> = BTreeMap::new();
    for v in &g.vlans {
        let mut uf = UnionFind::new(g.size());
        let mut tree: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for i in g.links_in(*v) {
            let l = &spec.links[i];
            let (a, b) = (g.elem(l.a), g.elem(l.b));
            if uf.union(a, b) {
                tree.entry(a).or_default().push((b, i));
                tree.entry(b).or_default().push((a, i));
                continue;
            }
            let mut ring = tree_path(&tree, a, b);
            ring.push(i);
            ring.sort();
            cycles.entry(ring).or_default().push(*v);
        }
    }
    let mut out = Vec::new();
    for (ring, vlans) in cycles {
        let mut bridges = BTreeSet::new();
        for &i in &ring {
            let l = &spec.links[i];
            for (n, _) in [l.a, l.b] {
                if g.is_bridge(n) {
                    bridges.insert(n);
                }
            }
        }
        let unprotected = bridges.iter().any(|&n| {
            spec.nodes[n].bridge.as_ref().map(|b| b.loop_protection) == Some(LoopProtection::None)
        });
        if !unprotected {
            continue;
        }
        let allowed = allowed_by(
            ring.iter().flat_map(|&i| spec.links[i].allow.iter()).chain(
                bridges
                    .iter()
                    .filter_map(|&n| spec.nodes[n].bridge.as_ref())
                    .flat_map(|b| b.allow.iter()),
            ),
            "l2_loop",
        );
        let link_names: Vec<&str> = ring.iter().map(|&i| spec.links[i].name.as_str()).collect();
        let bridge_names: Vec<&str> = bridges
            .iter()
            .map(|&n| spec.nodes[n].name.as_str())
            .collect();
        let mut elements: Vec<String> = ring
            .iter()
            .map(|&i| format!("{}.{}", spec.system, spec.links[i].name))
            .collect();
        elements.extend(bridges.iter().map(|&n| g.node_path(n)));
        out.push(Finding {
            check: "l2_loop".into(),
            message: format!(
                "links {} form a loop in VLAN {} through {}, and not every bridge on it has loopProtection",
                link_names.join(", "),
                join(&vlans),
                bridge_names.join(", ")
            ),
            elements,
            allowed,
            severity: Severity::Error,
        });
    }
    out
}

/// The links on the tree path from `a` to `b`.
fn tree_path(tree: &HashMap<usize, Vec<(usize, usize)>>, a: usize, b: usize) -> Vec<usize> {
    let mut prev: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut q = VecDeque::from([a]);
    let mut seen = BTreeSet::from([a]);
    while let Some(x) = q.pop_front() {
        if x == b {
            break;
        }
        for &(y, link) in tree.get(&x).into_iter().flatten() {
            if seen.insert(y) {
                prev.insert(y, (x, link));
                q.push_back(y);
            }
        }
    }
    let mut path = Vec::new();
    let mut cur = b;
    while let Some(&(p, link)) = prev.get(&cur) {
        path.push(link);
        cur = p;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macs_parse_and_print() {
        assert_eq!(
            parse_mac("02:00:5E:10:00:01"),
            Some([2, 0, 0x5e, 0x10, 0, 1])
        );
        assert_eq!(
            parse_mac("02-00-5e-10-00-01"),
            parse_mac("02:00:5e:10:00:01")
        );
        assert_eq!(parse_mac("02:00:5e:10:00"), None);
        assert_eq!(parse_mac("02:00:5e:10:00:1"), None);
        assert_eq!(fmt_mac(&[2, 0, 0x5e, 0x10, 0, 1]), "02:00:5e:10:00:01");
    }
}
