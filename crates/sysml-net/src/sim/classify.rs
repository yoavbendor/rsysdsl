//! First-match classification and egress selection on a bridge's packet bytes.

use super::*;
use crate::rules::{is_queue, is_vlan_id, is_vlan_tag};
use crate::spec::{
    PacketEdit, PortVectorMode, TcamAction, TcamEgress, TcamRule, TcamStage, VlanEdit,
};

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

pub(super) fn has_egress_rules(bridge: &super::Bridge) -> bool {
    bridge.tcam.iter().any(|r| r.stage == TcamStage::Egress)
}

/// Whether a rule's ports, stage and edits go together.
fn validate_stage(node: &NodeSpec, rule: &TcamRule, depth: u32) -> Result<(), String> {
    let mut ports = rule.ingress_ports.iter().chain(&rule.egress_ports);
    let checked = match ports.all(|name| node.ports.iter().any(|p| p.name == *name)) {
        true => stage_allows(rule).and_then(|()| edits_fit(rule, depth)),
        false => Err("invalid port, queue or VLAN"),
    };
    checked.map_err(|why| format!("{}.tcam[{}]: {why}", node.name, rule.name))
}

fn stage_allows(rule: &TcamRule) -> Result<(), &'static str> {
    use TcamAction::{Drop, Forward, ForwardVector};
    let egress = rule.stage == TcamStage::Egress;
    if !egress && !rule.egress_ports.is_empty() {
        return Err("only a rule of the stage `egress` has egress ports");
    }
    if egress && matches!(rule.action, Forward { .. } | ForwardVector { .. }) {
        return Err("an egress rule cannot choose a port: the frame already has one");
    }
    if egress && (rule.match_envelope || rule.ingress_vlan.is_some()) {
        return Err("`matchEnvelope` and `ingressVlan` are for ingress rules");
    }
    if matches!(rule.action, Drop) && !rule.edits.is_empty() {
        return Err("a rule that drops the frame cannot change it");
    }
    let changes_vlan = |e: &PacketEdit| matches!(e, PacketEdit::Vlan(_) | PacketEdit::Untag);
    if rule.ingress_vlan.is_some() && rule.edits.iter().any(changes_vlan) {
        return Err("both `ingressVlan` and an edit change the VLAN");
    }
    Ok(())
}

fn edits_fit(rule: &TcamRule, depth: u32) -> Result<(), &'static str> {
    rule.edits.iter().try_for_each(|e| match e {
        PacketEdit::Vlan(vid) if !is_vlan_id(*vid) => Err("an edit's VLAN is not 1 to 4094"),
        PacketEdit::Pcp(pcp) if !is_queue(*pcp) => Err("an edit's priority is not 0 to 7"),
        PacketEdit::Dscp(dscp) if *dscp > 63 => Err("an edit's DSCP is not 0 to 63"),
        PacketEdit::Bytes {
            offset,
            value,
            mask,
        } if value.is_empty()
            || value.len() != mask.len()
            || *offset as usize + value.len() > depth as usize =>
        {
            Err("an edit's value and mask must be of one length and within `parserDepth`")
        }
        _ => Ok(()),
    })
}

pub(super) fn validate(node: &NodeSpec) -> Result<(), String> {
    let Some(bridge) = &node.bridge else {
        return Ok(());
    };
    let has_port = |name: &str| node.ports.iter().any(|p| p.name == name);
    for rule in &bridge.tcam {
        validate_stage(node, rule, bridge.parser_depth_b)?;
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
        if invalid_action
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
    /// The ingress rule that a frame at `port` hits.
    pub(super) fn classifier_hit(
        &self,
        port: usize,
        frame: &Frame,
        envelope_key: Option<&[u8]>,
    ) -> Option<usize> {
        self.rule_hit((Some(port), None), frame, envelope_key)
    }

    /// The rule that a frame hits: an egress rule if it has a port to leave by.
    fn rule_hit(
        &self,
        (ingress, egress): (Option<usize>, Option<usize>),
        frame: &Frame,
        envelope_key: Option<&[u8]>,
    ) -> Option<usize> {
        let node = self.ports[egress.or(ingress)?].node;
        let b = self.nodes[node].bridge.as_ref()?;
        let pkt = frame.pkt.as_ref()?;
        let stage = match egress {
            Some(_) => TcamStage::Egress,
            None => TcamStage::Ingress,
        };
        let is_for = |ports: &[String], port: Option<usize>| {
            ports.is_empty() || port.is_some_and(|p| ports.contains(&self.ports[p].name))
        };
        let depth = b.parser_depth_b as usize;
        let mcu = self.nodes[node].mcu.as_deref();
        b.tcam.iter().enumerate().position(|(i, r)| {
            let begin = r.offset as usize;
            let end = begin + r.value.len();
            mcu.is_none_or(|m| m.rule_active(i))
                && r.stage == stage
                && is_for(&r.ingress_ports, ingress)
                && is_for(&r.egress_ports, egress)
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

    /// Make the changes of the rule that the frame hit.
    pub(super) fn edit_by_rule(&self, node: usize, frame: &mut Frame, hit: Option<usize>) {
        let Some(rule) = hit.and_then(|i| self.nodes[node].bridge.as_ref()?.tcam.get(i)) else {
            return;
        };
        let Some(packet) = frame.pkt.as_mut().filter(|_| !rule.edits.is_empty()) else {
            return;
        };
        let packet = Arc::make_mut(packet);
        for edit in &rule.edits {
            let priority = |p: &Packet| p.vlan().map(|(pcp, _)| pcp);
            let before = priority(packet).unwrap_or(frame.pcp);
            packet.edit(edit, frame.pcp.min(7));
            let written = matches!(edit, PacketEdit::Pcp(_));
            // The priority that an edit writes decides the queue again.
            if let Some(pcp) = priority(packet).filter(|&pcp| written || pcp != before) {
                frame.pcp = pcp;
                frame.queue_override = None;
            }
        }
        frame.bytes = (packet.wire_len() + 4) as u32;
    }

    /// The egress rules on a frame that is about to join a queue of a bridge's `port`. `false`: one
    /// of them drops it.
    pub(super) fn passes_egress_rules(&mut self, now: u64, port: usize, frame: &mut Frame) -> bool {
        let node = self.ports[port].node;
        let ingress = frame.ingress_port;
        let ingress = ingress.filter(|&p| self.ports[p].node == node);
        let Some(hit) = self.rule_hit((ingress, Some(port)), frame, None) else {
            return true;
        };
        self.count_hit(now, node, hit);
        self.edit_by_rule(node, frame, Some(hit));
        let action = &self.nodes[node]
            .bridge
            .as_ref()
            .expect("a bridge's rule")
            .tcam[hit]
            .action;
        match *action {
            TcamAction::Drop => return false,
            TcamAction::SetQueue(queue) => frame.queue_override = Some(queue),
            TcamAction::SetPcp(pcp) => set_pcp(frame, pcp),
            _ => {}
        }
        true
    }

    fn count_hit(&mut self, now: u64, node: usize, hit: usize) {
        let n = &self.nodes[node];
        self.obs.add(now, n.tcam_ids[hit], 1.0);
        let rule = &n.bridge.as_ref().expect("a bridge's rule").tcam[hit];
        let shared = rule.counter.filter(|_| rule.action != TcamAction::Drop);
        if let Some(id) = shared.and_then(|counter| n.tcam_counters.get(&counter)) {
            self.obs.add(now, *id, 1.0);
        }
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
        if let Some(i) = hit {
            self.count_hit(now, node, i);
        }
        let (Some(b), Some(_)) = (self.nodes[node].bridge.as_ref(), frame.pkt.as_ref()) else {
            return Ingress::Continue;
        };
        if let Some(i) = hit {
            match &b.tcam[i].action {
                TcamAction::Count => {}
                TcamAction::SetQueue(queue) => frame.queue_override = Some(*queue),
                TcamAction::SetPcp(pcp) => set_pcp(frame, *pcp),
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

/// The priority in the frame's tag, and so its queue. A frame without a tag stays as it is.
fn set_pcp(frame: &mut Frame, pcp: u8) {
    let pcp = pcp.min(7);
    let tagged = frame.pkt.as_mut().map(Arc::make_mut);
    if tagged.is_some_and(|packet| packet.set_pcp(pcp)) {
        frame.pcp = pcp;
        frame.queue_override = None;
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
