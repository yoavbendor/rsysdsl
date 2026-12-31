//! Multicast: the streams of one talker that name the same `group` are released and sent once,
//! to the group's MAC address, and replicated by the bridges' multicast forwarding tables.
//!
//! A bridge's table maps the group MAC (the destination address the frame carries on the wire,
//! see [`crate::wire::group_mac`]) to its egress ports. The entries are the union of the member
//! streams' paths (shortest or allocated), which must form a tree: a member whose path would
//! enter a bridge through a second port is sent as unicast instead, with a warning. A bridge with
//! `multicastEntries` holds that many groups (in model order). A frame of a group with no entry
//! (counted in `<bridge>.multicastTable.misses`) is flooded to every other connected port, or
//! dropped with `unknownMulticast = drop`. A `broadcast` stream is sent to `ff:ff:ff:ff:ff:ff`
//! and flooded by every bridge. End stations discard copies that are not for them and count
//! them in `<node>.stack.unwantedFrames`. Without a spanning tree (not modelled), flooding in a
//! looped topology circulates: a broadcast storm, which the run warns about. Delivery, loss,
//! latency and deadlines stay per listener: a copy dropped on one branch is lost only for the
//! listeners below it.

use super::igmp::{GroupControl, GroupMsg, Mac};
use super::mcu::Task;
use super::*;

/// Multicast groups and the tables by which the nodes forward them.
#[derive(Default)]
pub(super) struct Multicast {
    pub(super) groups: Vec<McastRt>,
    /// One per node.
    tables: Vec<Mdb>,
    /// Only if a switch's CPU directs multicast.
    pub(super) control: Option<GroupControl>,
}

impl Multicast {
    pub(super) fn group_label(&self, msg: GroupMsg) -> (WhatId, u32, u32, u16) {
        let control = self.control.as_ref().expect("its message");
        (control.what, msg.seq(), 0, 0)
    }
}

/// A bridge's multicast forwarding table.
#[derive(Default, Clone)]
struct Mdb {
    /// Group MAC -> egress ports (global indices).
    table: HashMap<Mac, Vec<u32>>,
    /// What a reset of the switch core has cleared and the CPU has not written again.
    cleared: Vec<(Mac, Vec<u32>)>,
    /// Groups that pass here beyond `multicastEntries`.
    without_room: Vec<usize>,
    id_entries: Option<StateId>,
    misses: u64,
    id_misses: Option<StateId>,
    /// End stations: received group or broadcast frames not for them.
    unwanted: u64,
    id_unwanted: Option<StateId>,
}

pub(super) struct McastRt {
    pub(super) name: String,
    /// Destination addresses on the wire.
    pub(super) mac: [u8; 6],
    pub(super) ip4: [u8; 4],
    pub(super) ip6: [u8; 16],
    /// Broadcast: flooded by every bridge, whatever its table.
    pub(super) flood: bool,
    /// Member streams, the releasing one first.
    pub(super) members: Vec<usize>,
    /// The talker's egress ports.
    pub(super) first_ports: Vec<u32>,
    /// Egress port -> member streams whose listener is reached through it.
    pub(super) below: HashMap<u32, Vec<u32>>,
}

impl McastRt {
    pub(super) fn below(&self, port: u32) -> Vec<u32> {
        self.below.get(&port).cloned().unwrap_or_default()
    }
}

/// A group being built: the tree so far.
#[derive(Default)]
struct Tree {
    ingress: HashMap<usize, u32>,
    egress: HashMap<usize, Vec<u32>>,
    first: Vec<u32>,
    pub(super) below: HashMap<u32, Vec<u32>>,
    members: Vec<usize>,
}

impl NetSim {
    /// Streams released with `si`: its multicast group when `si` releases it, else itself.
    pub(super) fn members(&self, si: usize) -> Vec<usize> {
        match self.streams[si].mcast {
            Some((g, true)) => self.multicast.groups[g as usize].members.clone(),
            _ => vec![si],
        }
    }

    /// The [`Self::members`] that get what `si` sends now: a listener to an event of a service
    /// only while it is subscribed, and one with a time to join or leave only while it is in the
    /// group.
    pub(super) fn receivers(&self, si: usize, now: u64) -> Vec<usize> {
        let mut members = self.members(si);
        members.retain(|&m| !self.not_subscribed(m) && self.listens(m, now));
        members
    }

    /// The stream is an event of a service to which nobody has subscribed.
    pub(super) fn nobody_subscribed(&self, si: usize) -> bool {
        self.discovery.is_some() && self.members(si).iter().all(|&m| self.not_subscribed(m))
    }

    /// The bridge of `node` where `route` would enter through a port other than the tree's, if any.
    fn leaves_tree(&self, t: &Tree, route: &[u32]) -> Option<usize> {
        (1..route.len()).find_map(|i| {
            let node = self.ports[route[i] as usize].node;
            let inp = self.ports[route[i - 1] as usize].peer? as u32;
            t.ingress
                .get(&node)
                .is_some_and(|&x| x != inp)
                .then_some(node)
        })
    }

    fn add_to_tree(&self, t: &mut Tree, m: usize) {
        let route = &self.routes[self.streams[m].route as usize];
        for (i, &p) in route.iter().enumerate() {
            if i == 0 {
                if !t.first.contains(&p) {
                    t.first.push(p);
                }
            } else {
                let node = self.ports[p as usize].node;
                if let Some(inp) = self.ports[route[i - 1] as usize].peer {
                    t.ingress.insert(node, inp as u32);
                }
                let e = t.egress.entry(node).or_default();
                if !e.contains(&p) {
                    e.push(p);
                }
            }
            t.below.entry(p).or_default().push(m as u32);
        }
        t.members.push(m);
    }

    /// Group the streams, build each group's tree and fill the bridges' tables.
    pub(super) fn build_multicast(&mut self) {
        self.multicast.tables = vec![Mdb::default(); self.nodes.len()];
        let mut keys: Vec<(usize, String)> = Vec::new();
        let mut by_key: HashMap<(usize, String), Vec<usize>> = HashMap::new();
        let mut broadcast = Vec::new();
        for (si, s) in self.streams.iter().enumerate() {
            if self.spec.streams[s.spec_ix].broadcast {
                broadcast.push(si);
                continue;
            }
            if let Some(g) = &self.spec.streams[s.spec_ix].group {
                let key = (s.talker, g.clone());
                if !by_key.contains_key(&key) {
                    keys.push(key.clone());
                }
                by_key.entry(key).or_default().push(si);
            }
        }
        let sys = self.spec.system.clone();
        for key in keys {
            let cand = &by_key[&key];
            let lead = &self.spec.streams[self.streams[cand[0]].spec_ix];
            let mut t = Tree::default();
            for &m in cand {
                let (s, sp) = (
                    &self.streams[m],
                    &self.spec.streams[self.streams[m].spec_ix],
                );
                let why = if sp.traffic != lead.traffic {
                    Some(format!("its traffic differs from {}'s", lead.name))
                } else if sp.udp_multicast_v4 != lead.udp_multicast_v4 {
                    Some(format!("its UDP socket differs from {}'s", lead.name))
                } else if sp.group_mac != lead.group_mac {
                    Some(format!("its group MAC differs from {}'s", lead.name))
                } else if t.members.iter().any(|&o| {
                    let so = &self.spec.streams[self.streams[o].spec_ix];
                    self.streams[o].listener == s.listener
                        && (sp.listener_port.is_none()
                            || so.listener_port.is_none()
                            || sp.listener_port == so.listener_port)
                }) {
                    Some(format!(
                        "{} already listens to the group",
                        self.nodes[s.listener].name
                    ))
                } else {
                    let route = &self.routes[s.route as usize];
                    self.leaves_tree(&t, route).map(|n| {
                        format!(
                            "its path enters {} through another port than the group's",
                            self.nodes[n].name
                        )
                    })
                };
                match why {
                    Some(w) => self.warnings.push(format!(
                        "{sys}.{}: multicast group `{}`: {w}; sent as unicast",
                        s.name, key.1
                    )),
                    None => self.add_to_tree(&mut t, m),
                }
            }
            if t.members.is_empty() {
                continue;
            }
            let gi = self.multicast.groups.len();
            let ipv6 = matches!(self.streams[t.members[0]].ip, IpVersion::Ipv6);
            let ip4 = lead
                .udp_multicast_v4
                .map_or_else(|| wire::group_ipv4(gi), |s| s.0);
            let mac = lead.group_mac.unwrap_or_else(|| {
                if lead.udp_multicast_v4.is_some() {
                    [0x01, 0x00, 0x5e, ip4[1] & 0x7f, ip4[2], ip4[3]]
                } else {
                    wire::group_mac(gi, ipv6)
                }
            });
            for (node, ports) in t.egress {
                let outputs = self.multicast.tables[node].table.entry(mac).or_default();
                for port in ports {
                    if !outputs.contains(&port) {
                        outputs.push(port);
                    }
                }
            }
            for (i, &m) in t.members.iter().enumerate() {
                self.streams[m].mcast = Some((gi as u16, i == 0));
            }
            self.multicast.groups.push(McastRt {
                name: key.1,
                mac,
                ip4,
                ip6: wire::group_ipv6(gi),
                flood: false,
                members: t.members,
                first_ports: t.first,
                below: t.below,
            });
        }
        for si in broadcast {
            let mut t = Tree::default();
            self.add_to_tree(&mut t, si);
            let gi = self.multicast.groups.len();
            self.streams[si].mcast = Some((gi as u16, true));
            let mut ip6 = [0u8; 16]; // ff02::1, all nodes (IPv6 has no broadcast)
            ip6[0] = 0xff;
            ip6[1] = 0x02;
            ip6[15] = 1;
            let v6 = matches!(self.streams[si].ip, IpVersion::Ipv6);
            self.multicast.groups.push(McastRt {
                name: "broadcast".into(),
                mac: if v6 {
                    [0x33, 0x33, 0, 0, 0, 1]
                } else {
                    [0xff; 6]
                },
                ip4: [255; 4],
                ip6,
                flood: true,
                members: t.members,
                first_ports: t.first,
                below: t.below,
            });
        }
        for n in 0..self.nodes.len() {
            if self.nodes[n].bridge.is_none() {
                let path = self.nodes[n].path.clone();
                self.multicast.tables[n].id_unwanted = Some(self.obs.num(
                    format!("{path}.stack.unwantedFrames"),
                    "1",
                    0.0,
                ));
            }
        }
        if !self.multicast.groups.is_empty() {
            self.limit_tables();
            self.warn_if_flooding_can_loop();
        }
    }

    /// Flooding without a spanning tree circulates in a loop: warn when the links form one.
    fn warn_if_flooding_can_loop(&mut self) {
        let can_flood = self.multicast.groups.iter().any(|g| g.flood)
            || self.nodes.iter().any(|n| {
                n.bridge
                    .as_ref()
                    .is_some_and(|b| b.unknown_multicast == UnknownMulticast::Flood)
            });
        if !can_flood {
            return;
        }
        // Union-find over nodes: a link joining two already joined nodes closes a loop.
        let mut parent: Vec<usize> = (0..self.nodes.len()).collect();
        fn root(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for l in &self.spec.links {
            let (a, b) = (root(&mut parent, l.a.0), root(&mut parent, l.b.0));
            if a == b {
                self.warnings.push(format!(
                    "{}: the links form a loop (closed by {}) and no spanning tree is simulated; flooded frames circulate (broadcast storm)",
                    self.spec.system, l.name
                ));
                return;
            }
            parent[a] = b;
        }
    }

    /// Apply `multicastEntries`, register the tables' states, and leave the tables of the switches
    /// whose CPU directs multicast to it.
    fn limit_tables(&mut self) {
        for n in 0..self.nodes.len() {
            let Some(b) = &self.nodes[n].bridge else {
                continue;
            };
            let cap = b.multicast_entries.map(|c| c as usize);
            let path = self.nodes[n].path.clone();
            let directs = self.directs_multicast(n);
            let mut kept = 0;
            let mut seen = std::collections::HashSet::new();
            for g in 0..self.multicast.groups.len() {
                let mac = self.multicast.groups[g].mac;
                if !seen.insert(mac) || !self.multicast.tables[n].table.contains_key(&mac) {
                    continue;
                }
                if cap.is_some_and(|c| kept >= c) {
                    self.multicast.tables[n].table.remove(&mac);
                    self.multicast.tables[n].without_room.push(g);
                    if directs {
                        continue; // which ones have none depends on who joins first
                    }
                    let fate = if b.unknown_multicast == UnknownMulticast::Flood {
                        "flooded to every other port"
                    } else {
                        "dropped"
                    };
                    self.warnings.push(format!(
                        "{path}: multicast table holds {} entries; group `{}` has none there, so its frames are {fate} there",
                        cap.unwrap(),
                        self.multicast.groups[g].name
                    ));
                } else {
                    kept += 1;
                }
            }
            if directs {
                // Its CPU writes the table when listeners join.
                self.multicast.tables[n].table.clear();
                kept = 0;
            }
            let entries = format!("{path}.multicastTable.entries");
            self.multicast.tables[n].id_entries = Some(self.obs.num(entries, "1", kept as f64));
            self.multicast.tables[n].id_misses = Some(self.obs.num(
                format!("{path}.multicastTable.misses"),
                "1",
                0.0,
            ));
        }
        self.build_group_control();
    }

    /// A frame of group `g` reached a node that does not listen to it. Service discovery listens
    /// to its address on every node and ignores what is not for it.
    fn record_unwanted(&mut self, now: u64, node: usize, g: usize) {
        if !self.is_discovery_message(self.multicast.groups[g].members[0]) {
            self.count_unwanted(now, node);
        }
    }

    pub(super) fn count_unwanted(&mut self, now: u64, node: usize) {
        let t = &mut self.multicast.tables[node];
        t.unwanted += 1;
        if let Some(id) = t.id_unwanted {
            self.obs.set(now, id, t.unwanted as f64);
        }
    }

    /// The ports that a bridge's table has for `mac`; a frame does not go back where it came from.
    fn multicast_ports(&self, node: usize, mac: &Mac, from: usize) -> Option<Vec<u32>> {
        let mut ports = self.multicast.tables[node].table.get(mac)?.clone();
        ports.retain(|&p| p as usize != from);
        Some(ports)
    }

    // ---- the table ----

    pub(super) fn multicast_entry(&self, node: usize, mac: &Mac) -> Option<&Vec<u32>> {
        self.multicast.tables[node].table.get(mac)
    }

    /// The groups in the table, in the order of their addresses.
    pub(super) fn multicast_entries(&self, node: usize) -> Vec<Mac> {
        let mut macs: Vec<Mac> = self.multicast.tables[node].table.keys().copied().collect();
        macs.sort_unstable();
        macs
    }

    /// Write an entry; no ports: remove it. False: the table is full.
    pub(super) fn set_multicast_entry(
        &mut self,
        now: u64,
        node: usize,
        mac: Mac,
        ports: Vec<u32>,
    ) -> bool {
        let bridge = self.nodes[node].bridge.as_ref();
        let room = bridge.and_then(|b| b.multicast_entries);
        let table = &mut self.multicast.tables[node].table;
        if ports.is_empty() {
            table.remove(&mac);
        } else if table.contains_key(&mac) || room.is_none_or(|n| table.len() < n as usize) {
            table.insert(mac, ports);
        } else {
            return false;
        }
        self.show_entries(now, node);
        true
    }

    fn show_entries(&mut self, now: u64, node: usize) {
        let t = &self.multicast.tables[node];
        if let Some(id) = t.id_entries {
            self.obs.set(now, id, t.table.len() as f64);
        }
    }

    /// The switch core was reset. `restore`: the CPU will write the entries again.
    pub(super) fn clear_multicast_table(&mut self, now: u64, node: usize, restore: bool) {
        if self.nodes[node].l2.is_some() {
            return; // forwards by its L2 tables
        }
        let t = &mut self.multicast.tables[node];
        let mut entries: Vec<(Mac, Vec<u32>)> = t.table.drain().collect();
        if restore {
            t.cleared.append(&mut entries);
            t.cleared.sort_unstable();
        }
        self.show_entries(now, node);
    }

    /// The entries that a reset has cleared, still to be written.
    pub(super) fn cleared_multicast_entries(&self, node: usize) -> Vec<Mac> {
        let cleared = &self.multicast.tables[node].cleared;
        cleared.iter().map(|(mac, _)| *mac).collect()
    }

    pub(super) fn restore_multicast_entry(&mut self, now: u64, node: usize, mac: Mac) {
        let cleared = &mut self.multicast.tables[node].cleared;
        if let Some(ix) = cleared.iter().position(|(m, _)| *m == mac) {
            let (_, ports) = cleared.remove(ix);
            self.set_multicast_entry(now, node, mac, ports);
        }
    }

    /// The groups (by index) that pass `node` beyond the entries its table has.
    pub(super) fn groups_without_room(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.multicast.tables[node].without_room.iter().copied()
    }

    // ---- frames ----

    /// A multicast copy arrived at `port`: replicate it at a bridge, deliver it at a listener.
    pub(super) fn on_mcast_rx(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let node = self.ports[port].node;
        if self.nodes[node].bridge.is_none() {
            return self.receive_multicast(now, port, frame, q);
        }
        let group = &self.multicast.groups[frame.mcast as usize - 1];
        let (mac, broadcast) = (group.mac, group.flood);
        let entry = match broadcast {
            true => None,
            false => self.multicast_ports(node, &mac, port),
        };
        if entry.is_none() && !broadcast {
            let t = &mut self.multicast.tables[node];
            t.misses += 1;
            if let Some(id) = t.id_misses {
                self.obs.set(now, id, t.misses as f64);
            }
            if self.forwards_in_software(node) {
                let bytes = frame.bytes;
                return self.mcu_enter(now, node, bytes, Task::Forward(frame), q);
            }
        }
        let outs = entry.or_else(|| self.flooded_ports(port, &frame, broadcast));
        let Some(outs) = outs else {
            self.switch_discard(now, port, &frame, Note::TableMiss);
            return;
        };
        let Some((frame, outs)) = self.branch(now, port, frame, outs) else {
            return;
        };
        let n = &mut self.nodes[node];
        let lat = n
            .bridge
            .as_ref()
            .map_or(0, |b| s_to_ns(n.rng.sample(&b.fabric_latency)));
        for out in outs {
            let lat = lat + self.held_for_faster_port(out as usize, &frame);
            self.enqueue_after(now, lat, out as usize, frame.clone(), q);
        }
    }

    /// The CPU has handled a packet that the table had no entry for: at `at` it is back in the
    /// switch core and goes out.
    pub(super) fn forward_from_cpu(
        &mut self,
        now: u64,
        node: usize,
        frame: Frame,
        q: &mut EventQueue<Ev>,
    ) {
        let port = frame.ingress_port.expect("it came in by a front port");
        let known = self.cpu_looks_up(now, node, &frame);
        let outs = known.or_else(|| self.flooded_ports(port, &frame, false));
        let Some(outs) = outs else {
            self.switch_discard(now, port, &frame, Note::TableMiss);
            return;
        };
        if let Some((frame, outs)) = self.branch(now, port, frame, outs) {
            self.mcu_leave(now, node, &frame, &outs, q);
        }
    }

    /// Every connected port of the bridge, except the one the frame came by, that admits its VLAN;
    /// `None` if the bridge drops frames of groups that it does not know.
    fn flooded_ports(&self, port: usize, frame: &Frame, broadcast: bool) -> Option<Vec<u32>> {
        let node = self.ports[port].node;
        let bridge = self.nodes[node].bridge.as_ref();
        let floods = bridge.is_some_and(|b| b.unknown_multicast == UnknownMulticast::Flood);
        if !(broadcast || floods) {
            return None;
        }
        let base = self.nodes[node].port_base;
        let frame_vid = frame.pkt.as_deref().and_then(|pkt| pkt.vlan_id());
        let admits = |p: usize| {
            let vlans = &self.spec.nodes[node].ports[p - base].vlans;
            frame_vid.is_none_or(|vid| vlans.is_empty() || vlans.contains(&vid))
        };
        let ports = self.connected_ports(node).into_iter();
        let ports = ports.filter(|&p| p != port && admits(p));
        Some(ports.map(|p| p as u32).collect())
    }

    /// One frame becomes a copy for each of `outs`; `None` if that is none, or it has gone too far.
    fn branch(
        &mut self,
        now: u64,
        port: usize,
        mut frame: Frame,
        outs: Vec<u32>,
    ) -> Option<(Frame, Vec<u32>)> {
        if let Some(hops) = frame.switch_hops.as_mut() {
            if *hops == 0 {
                self.switch_discard(now, port, &frame, Note::L2ForwardingDrop);
                return None;
            }
            *hops -= 1;
        }
        if let Some(copies) = &mut self.copies {
            copies.branch(&frame, outs.len());
        }
        if outs.is_empty() {
            self.settle_copy(now, &frame, None);
            return None;
        }
        frame.shared_slot = match outs.len() {
            1 => 0,
            n => self.alloc_shared_slot(self.ports[port].node, frame.bytes, n),
        };
        Some((frame, outs))
    }

    /// A multicast copy arrived at an end station.
    fn receive_multicast(&mut self, now: u64, port: usize, frame: Frame, q: &mut EventQueue<Ev>) {
        let node = self.ports[port].node;
        let g = frame.mcast as usize - 1;
        let local_port = self.local_port(port);
        let member = self.multicast.groups[g].members.iter().copied().find(|&m| {
            let sp = &self.spec.streams[self.streams[m].spec_ix];
            self.streams[m].listener == node
                && sp
                    .listener_port
                    .is_none_or(|expected| expected == local_port)
        });
        let member = member.filter(|&m| self.listens(m, now));
        let Some(m) = member else {
            self.record_unwanted(now, node, g);
            self.settle_copy(now, &frame, None);
            return;
        };
        if !self.end_station_vlan_admits(node, port, &frame) {
            self.record_unwanted(now, node, g);
            self.count_discard(port);
            let at = self.nodes[node].loc;
            self.log(
                now,
                EventKind::Drop,
                at,
                &frame,
                0,
                0.0,
                Note::VlanAdmissionDrop,
            );
            if self.copies.is_some() {
                self.settle_copy(now, &frame, None);
            } else if let Payload::Data { frame: k, .. } = frame.payload {
                self.lose_frame(now, m, k);
            }
            return;
        }
        if let Payload::Data {
            frame: k,
            dgram,
            nfrags,
            ..
        } = frame.payload
        {
            if self.settle_copy(now, &frame, Some(m)) {
                self.on_data_rx(now, node, (m as u32, k, dgram), nfrags, &frame, q);
            }
        }
    }
}
