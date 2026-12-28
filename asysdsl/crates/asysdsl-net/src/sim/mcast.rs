//! Multicast group forwarding table lookup, broadcast flooding, and egress port fanout.

use crate::spec::{BridgeSpec, NodeSpec, StreamSpec, UnknownMulticast};

/// Result of resolving egress ports for a multicast or broadcast frame on a bridge.
#[derive(Debug, Clone, Default)]
pub struct FanoutDecision {
    pub egress_ports: Vec<usize>,
    pub replicated: u64,
    pub dropped: u64,
}

/// Determine which egress port indices on `node` should receive a frame entering `in_port`.
///
/// - For broadcast frames (`stream.broadcast`): flood to all other VLAN-member ports.
/// - For multicast frames (`stream.group.is_some()`):
///   1. Look up `(stream.vlan, group)` in `bridge.static_groups` (or `vid == 0` wildcard).
///   2. If found, forward to those member ports (excluding `in_port`).
///   3. If not found and `unknown_multicast == Flood`, flood to all other VLAN-member ports.
///   4. If not found and `unknown_multicast == Drop`, drop (`dropped = 1`).
pub fn resolve_bridge_fanout(
    node: &NodeSpec,
    bridge: &BridgeSpec,
    in_port: usize,
    stream: &StreamSpec,
) -> Option<FanoutDecision> {
    if !stream.broadcast && stream.group.is_none() {
        return None;
    }
    let mut out = FanoutDecision::default();
    if stream.broadcast {
        for (pi, p) in node.ports.iter().enumerate() {
            if pi != in_port && p.vlans.contains(&stream.vlan) {
                out.egress_ports.push(pi);
            }
        }
        out.replicated = out.egress_ports.len().saturating_sub(1) as u64;
        if out.egress_ports.is_empty() {
            out.dropped = 1;
        }
        return Some(out);
    }

    let group = stream.group.as_deref().unwrap_or("");
    if let Some(entry) = bridge
        .static_groups
        .iter()
        .find(|g| g.group == group && (g.vid == stream.vlan || g.vid == 0))
    {
        for pname in &entry.ports {
            if let Some((pi, p)) = node.port(pname) {
                if pi != in_port && p.vlans.contains(&stream.vlan) {
                    out.egress_ports.push(pi);
                }
            }
        }
        out.replicated = out.egress_ports.len().saturating_sub(1) as u64;
        if out.egress_ports.is_empty() {
            out.dropped = 1;
        }
        return Some(out);
    }

    match bridge.unknown_multicast {
        UnknownMulticast::Flood => {
            for (pi, p) in node.ports.iter().enumerate() {
                if pi != in_port && p.vlans.contains(&stream.vlan) {
                    out.egress_ports.push(pi);
                }
            }
            out.replicated = out.egress_ports.len().saturating_sub(1) as u64;
            if out.egress_ports.is_empty() {
                out.dropped = 1;
            }
        }
        UnknownMulticast::Drop => {
            out.dropped = 1;
        }
    }
    Some(out)
}
