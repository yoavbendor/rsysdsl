//! VLAN admission, MAC forwarding, and VLAN-scoped replication.

use crate::rules::{is_queue, is_vlan_tag};
use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::spec::{MacLearning, PortVectorMode, TcamEgress, VlanEdit, VlanTagMode};

const BROADCAST: [u8; 6] = [0xff; 6];

type MacKey = (u16, [u8; 6]);

#[derive(Clone, Copy)]
pub(super) struct AdmittedVlan {
    vid: u16,
    fid: u16,
}

pub(super) struct L2Ingress {
    pub vlan: AdmittedVlan,
    pub received_bytes: u32,
    pub original: Option<Arc<Packet>>,
}

struct Vlan {
    fid: u16,
    ports: BTreeSet<usize>,
    egress_tags: BTreeMap<usize, VlanTagMode>,
}

struct LearnedEntry {
    port: usize,
    updated_ns: u64,
}

struct Meter {
    config: IngressMeter,
    used: u128,
    last_ns: u64,
}

impl Meter {
    fn cost(&self, bytes: u32) -> u128 {
        u128::from(bytes) * 8_000_000_000 * u128::from(self.config.rate_denominator)
    }

    fn refresh(&mut self, now: u64) {
        let refill = u128::from(now - self.last_ns) * u128::from(self.config.rate_numerator_bps);
        self.used = self.used.saturating_sub(refill);
        self.last_ns = now;
    }
}

pub(super) struct L2Runtime {
    vlans: BTreeMap<u16, Vlan>,
    pvids: BTreeMap<usize, u16>,
    static_entries: HashMap<MacKey, usize>,
    ingress_priority: BTreeMap<usize, IngressPriority>,
    meters: BTreeMap<(usize, MeterTraffic), Vec<Meter>>,

    mirror_envelopes: BTreeMap<usize, MirrorEnvelope>,
    static_groups: HashMap<MacKey, BTreeSet<usize>>,
    flood_unknown_unicast: BTreeSet<usize>,
    flood_unknown_multicast: BTreeSet<usize>,
    flood_broadcast: BTreeSet<usize>,
    learned: HashMap<MacKey, LearnedEntry>,
    learning: Option<MacLearning>,
}

impl L2Runtime {
    pub(super) fn new(node: &NodeSpec, base: usize) -> Result<Option<Self>, String> {
        let Some(bridge) = &node.bridge else {
            return Ok(None);
        };
        let Some(config) = &bridge.l2 else {
            return Ok(None);
        };
        let error = |detail: &str| format!("{}.l2: {detail}", node.name);
        if bridge.tcam_only || config.vlans.is_empty() {
            return Err(error("requires VLAN definitions and an L2 forwarding mode"));
        }
        if config
            .learning
            .is_some_and(|l| l.capacity == 0 || l.age_ns == 0)
        {
            return Err(error("MAC learning needs nonzero capacity and age"));
        }

        let port_index = |name: &str| {
            node.ports
                .iter()
                .position(|p| p.name == name)
                .map(|i| base + i)
                .ok_or_else(|| error(&format!("unknown port {name}")))
        };
        if config
            .egress_tags
            .keys()
            .any(|vid| !config.vlans.contains_key(vid))
        {
            return Err(error("egress tagging policy references an unknown VLAN"));
        }
        let mut vlans = BTreeMap::new();
        for (&vid, domain) in &config.vlans {
            if !is_vlan_tag(vid) {
                return Err(error(&format!("invalid VLAN {vid}")));
            }
            let ports = domain
                .ports
                .iter()
                .map(|name| port_index(name))
                .collect::<Result<BTreeSet<_>, _>>()?;
            let mut egress_tags = BTreeMap::new();
            if let Some(tags) = config.egress_tags.get(&vid) {
                for (name, &mode) in tags {
                    let port = port_index(name)?;
                    if !ports.contains(&port) || (vid == 0 && mode == VlanTagMode::Tagged) {
                        return Err(error(&format!(
                            "invalid egress tag policy for VLAN {vid} on {name}"
                        )));
                    }
                    egress_tags.insert(port, mode);
                }
            }
            vlans.insert(
                vid,
                Vlan {
                    fid: domain.fid,
                    ports,
                    egress_tags,
                },
            );
        }
        let mut pvids = BTreeMap::new();
        for (name, &vid) in &config.pvids {
            let port = port_index(name)?;
            if !vlans.get(&vid).is_some_and(|v| v.ports.contains(&port)) {
                return Err(error(&format!("PVID {vid} is not a member VLAN of {name}")));
            }
            pvids.insert(port, vid);
        }
        let ingress_priority = config
            .ingress_priority
            .iter()
            .map(|(name, &priority)| {
                if priority.queues.iter().flatten().any(|&q| !is_queue(q)) {
                    return Err(error(&format!("invalid ingress queue on {name}")));
                }
                Ok((port_index(name)?, priority))
            })
            .collect::<Result<_, String>>()?;
        let mut meters = BTreeMap::<_, Vec<_>>::new();
        for (name, configs) in &config.ingress_meters {
            let port = port_index(name)?;
            for &config in configs {
                if config.rate_numerator_bps == 0
                    || config.rate_denominator == 0
                    || config.burst_bytes == 0
                {
                    return Err(error(&format!("invalid ingress meter on {name}")));
                }
                meters
                    .entry((port, config.traffic))
                    .or_default()
                    .push(Meter {
                        config,
                        used: 0,
                        last_ns: 0,
                    });
            }
        }
        let mut static_entries = HashMap::new();
        for entry in &config.static_entries {
            let port = port_index(&entry.port)?;
            if !is_unicast(entry.mac)
                || !vlans
                    .values()
                    .any(|v| v.fid == entry.fid && v.ports.contains(&port))
            {
                return Err(error("invalid static unicast MAC or port outside its FID"));
            }
            if static_entries
                .insert((entry.fid, entry.mac), port)
                .is_some()
            {
                return Err(error("duplicate static MAC within a FID"));
            }
        }
        let mut static_groups = HashMap::new();
        for entry in &config.static_groups {
            let ports = entry
                .ports
                .iter()
                .map(|p| port_index(p))
                .collect::<Result<BTreeSet<_>, _>>()?;
            if entry.mac[0] & 1 == 0
                || entry.mac == BROADCAST
                || ports.iter().any(|port| {
                    !vlans
                        .values()
                        .any(|v| v.fid == entry.fid && v.ports.contains(port))
                })
            {
                return Err(error(
                    "invalid static multicast MAC or port outside its FID",
                ));
            }
            if static_groups
                .insert((entry.fid, entry.mac), ports)
                .is_some()
            {
                return Err(error("duplicate static multicast MAC within a FID"));
            }
        }
        let flood_ports = |names: &[String]| {
            names
                .iter()
                .map(|p| port_index(p))
                .collect::<Result<BTreeSet<_>, _>>()
        };
        let mirror_envelopes = config
            .mirror_envelopes
            .iter()
            .map(|(name, &format)| Ok((port_index(name)?, format)))
            .collect::<Result<_, String>>()?;
        Ok(Some(Self {
            vlans,
            pvids,
            static_entries,
            ingress_priority,
            meters,
            mirror_envelopes,
            static_groups,
            flood_unknown_unicast: flood_ports(&config.flood_unknown_unicast)?,
            flood_unknown_multicast: flood_ports(&config.flood_unknown_multicast)?,
            flood_broadcast: flood_ports(&config.flood_broadcast)?,
            learned: HashMap::new(),
            learning: config.learning,
        }))
    }

    pub(super) fn decode_mirror(
        &self,
        port: usize,
        frame: &mut Frame,
    ) -> Result<Option<Vec<u8>>, ()> {
        let (Some(format), Some(packet)) = (self.mirror_envelopes.get(&port), frame.pkt.as_ref())
        else {
            return Ok(None);
        };
        if packet.window().get(12..14) != Some(&format.prefix[..2]) {
            return Ok(None);
        }
        if !frame.mirrored
            || packet.window().len() < 22
            || packet.window().get(12..18) != Some(&format.prefix)
        {
            return Err(());
        }
        let packet = Arc::make_mut(frame.pkt.as_mut().expect("checked above"));
        let key = packet.unwrap_mirror_envelope(format.prefix).ok_or(())?;
        frame.bytes = (packet.wire_len() + 4) as u32;
        Ok(Some(key))
    }

    pub(super) fn ingress_queue(&self, port: usize, packet: &Packet) -> Option<u8> {
        let config = self.ingress_priority.get(&port)?;
        let (pcp, _) = packet.vlan()?;
        let dei = packet.window().get(14)? & 0x10 != 0;
        if dei && !config.include_dei {
            return None;
        }
        config.queues[pcp as usize]
    }

    pub(super) fn admit(&self, port: usize, packet: &Packet) -> Option<AdmittedVlan> {
        // Only ordinary Ethernet and a single 802.1Q tag are supported.
        if matches!(packet.ethertype(), 0x8100 | 0x88a8 | 0x9100) {
            return None;
        }
        let vid = match packet.vlan() {
            Some((_, vid)) if vid != 0 => vid,
            _ => *self.pvids.get(&port)?,
        };
        let vlan = self.vlans.get(&vid)?;
        vlan.ports
            .contains(&port)
            .then_some(AdmittedVlan { vid, fid: vlan.fid })
    }

    fn meter_admits(
        &mut self,
        now: u64,
        ingress: usize,
        fid: u16,
        dest: [u8; 6],
        bytes: u32,
    ) -> bool {
        let traffic = if dest == BROADCAST {
            MeterTraffic::Broadcast
        } else if self
            .static_groups
            .get(&(fid, dest))
            .is_some_and(|p| !p.is_empty())
        {
            MeterTraffic::KnownMulticast
        } else {
            return true;
        };
        let Some(meters) = self.meters.get_mut(&(ingress, traffic)) else {
            return true;
        };
        for meter in &mut *meters {
            meter.refresh(now);
        }
        if meters
            .iter()
            .any(|meter| meter.used + meter.cost(bytes) > meter.cost(meter.config.burst_bytes))
        {
            return false;
        }
        for meter in meters {
            meter.used += meter.cost(bytes);
        }
        true
    }

    fn learn(&mut self, now: u64, ingress: usize, fid: u16, source: [u8; 6]) {
        let Some(config) = self.learning else { return };
        let key = (fid, source);
        if !is_unicast(source) || self.static_entries.contains_key(&key) {
            return;
        }
        if let Some(entry) = self.learned.get_mut(&key) {
            let expired = now - entry.updated_ns >= config.age_ns;
            if expired || entry.port == ingress || !config.prevent_moves {
                *entry = LearnedEntry {
                    port: ingress,
                    updated_ns: now,
                };
            }
            return;
        }
        let capacity = config.capacity as usize;
        if self.learned.len() >= capacity {
            self.learned
                .retain(|_, entry| now - entry.updated_ns < config.age_ns);
        }
        if self.learned.len() < capacity {
            self.learned.insert(
                key,
                LearnedEntry {
                    port: ingress,
                    updated_ns: now,
                },
            );
        }
    }

    /// The link on this port went down: nobody it was heard from is there any more.
    pub(super) fn forget_port(&mut self, port: usize) {
        self.learned.retain(|_, entry| entry.port != port);
    }

    fn destination(&self, now: u64, fid: u16, dest: [u8; 6]) -> Option<usize> {
        let key = (fid, dest);
        self.static_entries.get(&key).copied().or_else(|| {
            let age = self.learning?.age_ns;
            let entry = self.learned.get(&key)?;
            (now - entry.updated_ns < age).then_some(entry.port)
        })
    }

    fn outputs(&self, now: u64, vlan: AdmittedVlan, dest: [u8; 6]) -> Vec<usize> {
        let members = &self.vlans[&vlan.vid].ports;
        if dest == BROADCAST {
            return members
                .intersection(&self.flood_broadcast)
                .copied()
                .collect();
        } else if dest[0] & 1 != 0 {
            if let Some(group) = self.static_groups.get(&(vlan.fid, dest)) {
                return members.intersection(group).copied().collect();
            }
            return members
                .intersection(&self.flood_unknown_multicast)
                .copied()
                .collect();
        } else if is_unicast(dest) {
            if let Some(port) = self.destination(now, vlan.fid, dest) {
                return members
                    .contains(&port)
                    .then_some(port)
                    .into_iter()
                    .collect();
            }
            return members
                .intersection(&self.flood_unknown_unicast)
                .copied()
                .collect();
        }
        Vec::new()
    }
}

fn is_unicast(mac: [u8; 6]) -> bool {
    mac != [0; 6] && mac[0] & 1 == 0
}

impl NetSim {
    pub(super) fn l2_forward(
        &mut self,
        now: u64,
        ingress: usize,
        received: L2Ingress,
        decision: classify::Ingress,
        mut frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let vlan = received.vlan;
        let hops = frame.switch_hops.unwrap_or(MAX_SWITCH_HOPS);
        if hops == 0 {
            self.switch_discard(now, ingress, &frame, Note::L2ForwardingDrop);
            return;
        }
        let node = self.ports[ingress].node;
        let packet = frame.pkt.as_deref().expect("admitted Ethernet frame");
        let base = self.nodes[node].port_base;
        let l2 = self.nodes[node].l2.as_mut().expect("VLAN-aware bridge");
        let source = packet.src_mac();
        let destination = packet.dst_mac();
        let resolve = |out: &TcamEgress| {
            base + self.spec.nodes[node]
                .ports
                .iter()
                .position(|port| port.name == out.port)
                .expect("validated TCAM egress")
        };
        let mut destinations = BTreeMap::new();
        let mut mirror = None;
        let mut allow_ingress = false;
        let mut default_tag = VlanEdit::Preserve;
        match &decision {
            classify::Ingress::Continue => {
                destinations.extend(
                    l2.outputs(now, vlan, packet.dst_mac())
                        .into_iter()
                        .map(|p| (p, None)),
                );
            }
            classify::Ingress::Forward { port, rewrote_vlan } => {
                destinations.insert(*port, None);
                if *rewrote_vlan {
                    default_tag = VlanEdit::KeepWire;
                }
            }
            classify::Ingress::Vector {
                mode,
                allow_ingress: hairpin,
                outputs,
                mirror: monitor,
            } => {
                allow_ingress = *hairpin;
                let listed: BTreeMap<_, _> = outputs
                    .iter()
                    .map(|out| (resolve(out), Some(out)))
                    .collect();
                match mode {
                    PortVectorMode::Replace => destinations = listed,
                    PortVectorMode::Add => {
                        destinations.extend(
                            l2.outputs(now, vlan, packet.dst_mac())
                                .into_iter()
                                .map(|p| (p, None)),
                        );
                        destinations.extend(listed);
                    }
                    PortVectorMode::Intersect => {
                        for port in l2.outputs(now, vlan, packet.dst_mac()) {
                            if let Some(&out) = listed.get(&port) {
                                destinations.insert(port, out);
                            }
                        }
                    }
                }
                mirror = monitor
                    .as_ref()
                    .filter(|_| !frame.mirrored)
                    .map(|out| (resolve(out), out));
            }
            classify::Ingress::Drop => unreachable!("dropped before L2 forwarding"),
        }
        if !allow_ingress || destinations.get(&ingress).is_some_and(Option::is_none) {
            destinations.remove(&ingress);
        }
        frame.switch_hops = Some(hops - 1);
        let normal: Vec<_> = destinations
            .into_iter()
            .filter_map(|(port, out)| {
                self.l2_copy(ingress, port, &received, &frame, out, default_tag)
                    .map(|copy| (port, copy))
            })
            .collect();
        let mirror = mirror
            .filter(|(port, _)| *port != ingress)
            .and_then(|(port, out)| {
                let mut copy = self.l2_copy(
                    ingress,
                    port,
                    &received,
                    &frame,
                    Some(out),
                    VlanEdit::KeepWire,
                )?;
                copy.mirrored = true;
                Some((port, copy))
            });

        let l2 = self.nodes[node].l2.as_mut().expect("VLAN-aware bridge");
        if (!normal.is_empty() || mirror.is_some())
            && !l2.meter_admits(now, ingress, vlan.fid, destination, received.received_bytes)
        {
            self.switch_discard(now, ingress, &frame, Note::IngressRateLimited);
            return;
        }
        if !frame.mirrored {
            l2.learn(now, ingress, vlan.fid, source);
        }

        if normal.is_empty() {
            self.switch_discard(now, ingress, &frame, Note::L2ForwardingDrop);
        } else {
            self.copies
                .as_mut()
                .expect("L2 copy tracking enabled")
                .branch(&frame, normal.len());
        }
        let mut normal = normal;
        let mut mirror = mirror;
        let total = normal.len() + usize::from(mirror.is_some());
        if total > 1 {
            let slot = self.alloc_shared_slot(node, received.received_bytes, total);
            for (_, copy) in &mut normal {
                copy.shared_slot = slot;
            }
            if let Some((_, copy)) = &mut mirror {
                copy.shared_slot = slot;
            }
        }
        for (egress, mut copy) in normal.into_iter().chain(mirror) {
            if !copy.mirrored || self.wrap_mirror(egress, &mut copy) {
                self.bridge_egress(now, egress, copy, q);
            } else {
                self.abandon_shared_enqueue(node, copy.shared_slot);
                self.switch_discard(now, ingress, &copy, Note::L2ForwardingDrop);
            }
        }
    }

    fn wrap_mirror(&self, egress: usize, frame: &mut Frame) -> bool {
        let Some(format) = self.nodes[self.ports[egress].node]
            .l2
            .as_ref()
            .and_then(|l2| l2.mirror_envelopes.get(&egress))
        else {
            return true;
        };
        let peer = self.ports[egress].peer.expect("cabled monitor egress");
        let target = &self.nodes[self.ports[peer].node];
        if target.bridge.is_none() {
            return true;
        }
        if target
            .l2
            .as_ref()
            .and_then(|l2| l2.mirror_envelopes.get(&peer))
            != Some(format)
        {
            return false;
        }
        let packet = Arc::make_mut(frame.pkt.as_mut().expect("monitor data packet"));
        if !packet.wrap_mirror_envelope(format.prefix) {
            return false;
        }
        frame.bytes = (packet.wire_len() + 4) as u32;
        true
    }

    fn l2_copy(
        &self,
        ingress: usize,
        egress: usize,
        received: &L2Ingress,
        frame: &Frame,
        output: Option<&TcamEgress>,
        default_tag: VlanEdit,
    ) -> Option<Frame> {
        self.ports[egress].peer?;
        let mut copy = frame.clone();
        let mut edit = default_tag;
        if let Some(output) = output {
            copy.queue_override = output.queue.or(copy.queue_override);
            if output.tag != VlanEdit::Preserve {
                edit = output.tag;
            }
        }
        if edit == VlanEdit::Drop {
            return None;
        }
        let incoming_tag = copy.pkt.as_ref()?.vlan();
        let vid = match edit {
            VlanEdit::Replace(vid) | VlanEdit::Insert { vid, .. } if vid != 0 => vid,
            _ => incoming_tag
                .filter(|&(_, vid)| vid != 0)
                .map_or(received.vlan.vid, |(_, vid)| vid),
        };
        let l2 = self.nodes[self.ports[ingress].node].l2.as_ref()?;
        let domain = l2.vlans.get(&vid)?;
        if !domain.ports.contains(&egress)
            || frame
                .switch_path
                .as_deref()
                .is_some_and(|path| path.contains(egress, vid))
        {
            return None;
        }
        if edit == VlanEdit::Preserve && !frame.mirrored {
            edit = match domain.egress_tags.get(&egress) {
                Some(VlanTagMode::Tagged) => VlanEdit::Tag,
                Some(VlanTagMode::Untagged) => VlanEdit::Remove,
                None => VlanEdit::KeepWire,
            };
        }
        if let VlanEdit::PushService { vid: service_vid } = edit {
            let packet = received.original.as_ref().or(copy.pkt.as_ref())?;
            let packet = packet.with_service_tag(service_vid.unwrap_or(vid.max(1)))?;
            copy.bytes = u32::try_from(packet.wire_len() + 4).ok()?;
            copy.pkt = Some(Arc::new(packet));
        }
        let changes_wire = match edit {
            VlanEdit::Preserve
            | VlanEdit::KeepWire
            | VlanEdit::Drop
            | VlanEdit::PushService { .. } => false,
            VlanEdit::Tag => vid != 0 && incoming_tag.is_none_or(|(_, old)| old != vid),
            VlanEdit::Remove => incoming_tag.is_some(),
            _ => true,
        };
        if changes_wire {
            let packet = Arc::make_mut(copy.pkt.as_mut()?);
            let valid = match edit {
                VlanEdit::Tag | VlanEdit::Replace(_) => {
                    let wire_vid = if let VlanEdit::Replace(vid) = edit {
                        vid
                    } else {
                        vid
                    };
                    if incoming_tag.is_some() {
                        packet.set_vlan_id(wire_vid)
                    } else {
                        packet.insert_vlan(wire_vid, copy.pcp)
                    }
                }
                VlanEdit::Insert { vid, pcp } => packet.insert_vlan(vid, pcp),
                VlanEdit::Remove => packet.remove_vlan(),
                VlanEdit::Preserve
                | VlanEdit::KeepWire
                | VlanEdit::Drop
                | VlanEdit::PushService { .. } => unreachable!(),
            };
            if !valid {
                return None;
            }
            copy.bytes = u32::try_from(packet.wire_len() + 4).ok()?;
            if let Some((pcp, _)) = packet.vlan() {
                copy.pcp = pcp;
            }
        }
        copy.switch_path = Some(Arc::new(copies::EgressVisit {
            port: egress,
            vid,
            previous: frame.switch_path.clone(),
        }));
        Some(copy)
    }
}
