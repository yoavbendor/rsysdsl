//! First-match classification and egress selection on a bridge's packet bytes.

use super::*;
use crate::rules::{is_queue, is_vlan_id, is_vlan_tag};
use crate::spec::{PortVectorMode, TcamAction, TcamEgress, VlanEdit};

pub(super) enum Ingress {
    Continue,
    Drop,
    Forward {
        port: usize,
        rewrote_vlan: bool,
    },
    Vector {
        mode: PortVectorMode,
        allow_ingress: bool,
        outputs: Vec<TcamEgress>,
        mirror: Option<TcamEgress>,
    },
}

/// Each priority of a port goes to a queue that exists.
pub(super) fn validate_queue_maps(node: &NodeSpec) -> Result<(), String> {
    for port in &node.ports {
        if let Some(queue) = port.queue_map().into_iter().find(|&q| !is_queue(q)) {
            return Err(format!(
                "{}.{}: a priority is mapped to queue {queue}, not 0 to 7",
                node.name, port.name
            ));
        }
    }
    Ok(())
}

pub(super) fn validate(node: &NodeSpec) -> Result<(), String> {
    let Some(bridge) = &node.bridge else {
        return Ok(());
    };
    let has_port = |name: &str| node.ports.iter().any(|p| p.name == name);
    for rule in &bridge.tcam {
        let invalid_ingress = rule.ingress_ports.iter().any(|p| !has_port(p));
        let valid_output = |output: &TcamEgress| {
            has_port(&output.port)
                && output.queue.is_none_or(is_queue)
                && match output.tag {
                    VlanEdit::Preserve
                    | VlanEdit::KeepWire
                    | VlanEdit::Tag
                    | VlanEdit::Remove
                    | VlanEdit::Drop => true,
                    VlanEdit::PushService { vid } => vid.is_none_or(is_vlan_id),
                    VlanEdit::Replace(vid) => is_vlan_tag(vid),
                    VlanEdit::Insert { vid, pcp } => is_vlan_tag(vid) && is_queue(pcp),
                }
        };
        let invalid_action = match &rule.action {
            TcamAction::Forward { port, queue, vlan } => {
                !has_port(port)
                    || queue.is_some_and(|q| !is_queue(q))
                    || vlan.is_some_and(|v| !is_vlan_tag(v))
            }
            TcamAction::ForwardVector {
                outputs,
                queue,
                mirror,
                ..
            } => {
                let mut seen = std::collections::BTreeSet::new();
                bridge.l2.is_none()
                    || queue.is_some_and(|q| !is_queue(q))
                    || outputs
                        .iter()
                        .any(|o| !valid_output(o) || !seen.insert(&o.port))
                    || mirror.as_ref().is_some_and(|o| !valid_output(o))
            }
            TcamAction::SetQueue(queue) => !is_queue(*queue),
            _ => false,
        };
        let invalid_ingress_vlan = rule.ingress_vlan.is_some_and(|vid| {
            vid == 0
                || rule.match_envelope
                || matches!(rule.action, TcamAction::Drop)
                || !bridge
                    .l2
                    .as_ref()
                    .is_some_and(|l2| l2.vlans.contains_key(&vid))
        });
        if invalid_ingress
            || invalid_action
            || invalid_ingress_vlan
            || (rule.match_envelope && rule.normalize_untagged)
        {
            return Err(format!(
                "{}.tcam[{}]: invalid port, queue or VLAN",
                node.name, rule.name
            ));
        }
    }
    Ok(())
}

impl NetSim {
    pub(super) fn classifier_hit(
        &self,
        port: usize,
        frame: &Frame,
        envelope_key: Option<&[u8]>,
    ) -> Option<usize> {
        let node = self.ports[port].node;
        let b = self.nodes[node].bridge.as_ref()?;
        let pkt = frame.pkt.as_ref()?;
        let ingress = &self.ports[port].name;
        let depth = b.parser_depth_b as usize;
        let mcu = self.nodes[node].mcu.as_deref();
        b.tcam.iter().enumerate().position(|(i, r)| {
            let begin = r.offset as usize;
            let end = begin + r.value.len();
            mcu.is_none_or(|m| m.rule_active(i))
                && (r.ingress_ports.is_empty() || r.ingress_ports.contains(ingress))
                && end <= depth
                && r.match_envelope == envelope_key.is_some()
                && match envelope_key {
                    Some(key) => key.get(begin..end).is_some_and(|bytes| {
                        bytes
                            .iter()
                            .zip(&r.value)
                            .zip(&r.mask)
                            .all(|((&byte, &value), &mask)| byte & mask == value & mask)
                    }),
                    None if r.normalize_untagged && pkt.vlan().is_none() => {
                        let wire = pkt.window();
                        wire.len() >= 14
                            && end <= wire.len() + 4
                            && r.value.len() == r.mask.len()
                            && (begin..end).zip(&r.value).zip(&r.mask).all(
                                |((i, &value), &mask)| {
                                    let byte = match i {
                                        0..12 => wire[i],
                                        12..16 => 0,
                                        _ => wire[i - 4],
                                    };
                                    byte & mask == value & mask
                                },
                            )
                    }
                    None => pkt.matches(begin, &r.value, &r.mask),
                }
        })
    }

    pub(super) fn rewrite_ingress_vlan(
        &self,
        node: usize,
        frame: &mut Frame,
        hit: Option<usize>,
    ) -> Result<Option<Arc<Packet>>, ()> {
        let Some(rule) = hit.and_then(|i| self.nodes[node].bridge.as_ref()?.tcam.get(i)) else {
            return Ok(None);
        };
        let Some(vid) = rule.ingress_vlan else {
            return Ok(None);
        };
        let packet = frame
            .pkt
            .as_mut()
            .expect("classifier hit on an Ethernet frame");
        let original = match &rule.action {
            TcamAction::ForwardVector {
                outputs, mirror, ..
            } if outputs
                .iter()
                .chain(mirror.iter())
                .any(|o| matches!(o.tag, VlanEdit::PushService { .. })) =>
            {
                Some(Arc::clone(packet))
            }
            _ => None,
        };
        let packet = Arc::make_mut(packet);
        let rewritten = if packet.vlan().is_some() {
            packet.set_vlan_id(vid)
        } else {
            frame.pcp = 0;
            packet.insert_vlan(vid, 0)
        };
        if !rewritten {
            return Err(());
        }
        frame.bytes = (packet.wire_len() + 4) as u32;
        Ok(original)
    }

    pub(super) fn classify(
        &mut self,
        now: u64,
        port: usize,
        frame: &mut Frame,
        hit: Option<usize>,
    ) -> Ingress {
        let node = self.ports[port].node;
        let (Some(b), Some(_)) = (self.nodes[node].bridge.as_ref(), frame.pkt.as_ref()) else {
            return Ingress::Continue;
        };
        if let Some(i) = hit {
            self.obs.add(now, self.nodes[node].tcam_ids[i], 1.0);
            let rule = &b.tcam[i];
            if !matches!(rule.action, TcamAction::Drop) {
                if let Some(id) = rule
                    .counter
                    .and_then(|counter| self.nodes[node].tcam_counters.get(&counter))
                {
                    self.obs.add(now, *id, 1.0);
                }
            }
            match &rule.action {
                TcamAction::Count => {}
                TcamAction::SetQueue(queue) => frame.queue_override = Some(*queue),
                TcamAction::SetPcp(pcp) => {
                    let pcp = (*pcp).min(7);
                    if Arc::make_mut(frame.pkt.as_mut().unwrap()).set_pcp(pcp) {
                        frame.pcp = pcp;
                        frame.queue_override = None;
                    }
                }
                TcamAction::Drop => return self.switch_discard(now, port, frame, Note::TcamDrop),
                TcamAction::ForwardVector {
                    mode,
                    allow_ingress,
                    outputs,
                    queue,
                    mirror,
                } => {
                    frame.queue_override = queue.or(frame.queue_override);
                    return Ingress::Vector {
                        mode: *mode,
                        allow_ingress: *allow_ingress,
                        outputs: outputs.clone(),
                        mirror: mirror.clone(),
                    };
                }
                TcamAction::Forward {
                    port: out,
                    queue,
                    vlan,
                } => {
                    let base = self.nodes[node].port_base;
                    let index = self.spec.nodes[node]
                        .ports
                        .iter()
                        .position(|p| p.name == *out)
                        .expect("validated TCAM egress");
                    let egress = base + index;
                    if frame.switch_hops == Some(0)
                        || egress == port
                        || self.ports[egress].peer.is_none()
                        || (frame.mcast != 0 && b.l2.is_none())
                    {
                        return self.switch_discard(now, port, frame, Note::TcamForwardingDrop);
                    }
                    if let Some(vid) = vlan {
                        let packet = Arc::make_mut(frame.pkt.as_mut().unwrap());
                        let ok = if packet.vlan().is_some() {
                            packet.set_vlan_id(*vid)
                        } else {
                            packet.insert_vlan(*vid, frame.pcp.min(7))
                        };
                        if !ok {
                            return self.switch_discard(now, port, frame, Note::TcamForwardingDrop);
                        }
                        frame.bytes = (packet.wire_len() + 4) as u32;
                    }
                    frame.queue_override = queue.or(frame.queue_override);
                    return Ingress::Forward {
                        port: egress,
                        rewrote_vlan: vlan.is_some(),
                    };
                }
            }
        }
        if drops_unmatched(b, frame) {
            return self.switch_discard(now, port, frame, Note::TcamForwardingDrop);
        }
        Ingress::Continue
    }

    /// For a view that shows what each port did not let in.
    pub(super) fn count_discard(&mut self, port: usize) {
        if let Some(traffic) = &mut self.traffic {
            traffic.count_discard(port);
        }
    }

    pub(super) fn switch_discard(
        &mut self,
        now: u64,
        port: usize,
        frame: &Frame,
        reason: Note,
    ) -> Ingress {
        self.count_discard(port);
        let at = self.nodes[self.ports[port].node].loc;
        self.log(now, EventKind::Drop, at, frame, 0, 0.0, reason);
        if let Some(upstream) = self.ports[port].peer {
            self.mark_lost(now, frame, upstream);
        }
        Ingress::Drop
    }
}

/// Drop unmatched frames other than link-local ones on `tcam_only` bridges, and on L2-less bridges after hop 1
/// except `Payload::External` (which `forward_external_without_l2` routes across multiple hops).
fn drops_unmatched(b: &Bridge, frame: &Frame) -> bool {
    if frame.payload.is_link_local() {
        return false;
    }
    b.tcam_only
        || (b.l2.is_none()
            && frame.switch_hops.is_some()
            && frame.mcast == 0
            && !matches!(frame.payload, Payload::External { .. }))
}
