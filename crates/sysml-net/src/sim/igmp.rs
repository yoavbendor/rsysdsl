//! Multicast directed by a switch's CPU ([`crate::net::MulticastControl`]): IGMPv3 (RFC 3376) and
//! MLDv2 (RFC 3810) snooping.
//!
//! - A listener tells the network that it joins or leaves a group: at once, and once more within a
//!   second in case the first message is lost. It answers a query after a random part of the
//!   longest response time.
//! - The messages go towards the talkers of the group. A switch without multicast control passes
//!   them on in hardware. A switch with it takes them to its CPU, which keeps who listens behind
//!   which port in its RAM, writes the ports into the switch's multicast table, and itself joins
//!   and leaves towards the talkers for the listeners it has.
//! - Each such switch asks on its own who listens: when its CPU starts, every query interval, and
//!   when a port comes up. A listener that misses two rounds is taken off the list.
//! - The hardware copies frames by its table. For a group without an entry the bridge's
//!   `unknownMulticast` counts, or the CPU forwards in software (`softwareForwarding`).
//!
//! The messages are link-local control traffic as gPTP is: untagged, in the queue of priority 6.
//! Not modelled: the election of one querier, source filters, and the IP side of a router.

use super::mcu::Task;
use super::*;
use crate::net::Bytes;

pub(super) type Mac = [u8; 6];

/// Listeners repeat what they tell within this time (RFC 3376, 8.11).
const REPEAT_WITHIN_NS: u64 = 1_000_000_000;
/// Rounds a listener may miss, and one (RFC 3376, 8.1: robustness 2).
const ROUNDS: u64 = 2;
/// What comes in late after the longest response time, and the repeated join.
const GRACE_NS: u64 = 2 * REPEAT_WITHIN_NS;
/// Internetwork control.
const PRIORITY: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKind {
    Join,
    Leave,
    Query,
}

/// A message about multicast groups on its way.
#[derive(Debug, Clone, Copy)]
pub(super) struct GroupMsg {
    kind: GroupKind,
    /// `Query`: of no meaning.
    mac: Mac,
    ipv6: bool,
    /// The port that sent it, and which of all messages it is.
    from: u32,
    seq: u32,
    /// `Join`: when the listener wanted it. `Query`: the longest response time (ns).
    time_ns: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum GroupEv {
    /// Something changed at the listeners: a time of the model, power or a link.
    Look,
    /// A listener repeats what it told, unless it has changed its mind (`change`).
    Repeat { listener: u32, change: u32 },
    /// A listener answers a query.
    Answer { listener: u32 },
}

/// One port of an end station that listens to one group address.
struct Listener {
    port: usize,
    mac: Mac,
    /// The streams it gets under this address.
    streams: Vec<usize>,
    joined: bool,
    change: u32,
    changed_ns: u64,
}

struct Address {
    ip4: [u8; 4],
    ip6: [u8; 16],
    ipv6: bool,
}

/// What the network needs for the switches that have multicast control; only if one has it.
pub(super) struct GroupControl {
    rng: Rng,
    pub(super) what: WhatId,
    addresses: BTreeMap<Mac, Address>,
    listeners: Vec<Listener>,
    /// Bridge and group -> its ports towards the group's talkers.
    towards: HashMap<(usize, Mac), Vec<usize>>,
    /// Bridge without control and sender -> the last message passed on, so none circulates.
    passed: HashMap<(usize, u32), u32>,
    seq: u32,
    /// Ports of the switches with control that had a link when last looked at.
    up: BTreeSet<usize>,
}

impl GroupMsg {
    pub(super) fn seq(&self) -> u32 {
        self.seq
    }
}

impl GroupControl {
    fn delay(&mut self, within_ns: u64) -> u64 {
        (self.rng.unit() * within_ns as f64) as u64
    }
}

#[derive(Default, Clone, Copy)]
struct Counts {
    joins: u64,
    leaves: u64,
    expired: u64,
    refused_memory: u64,
    refused_table: u64,
    packets_refused: u64,
    listeners_max: usize,
    memory_max_b: u64,
    join_delay_max_ns: Option<u64>,
}

struct GroupIds {
    listeners: StateId,
    memory: StateId,
    refused: StateId,
}

/// What a switch's CPU has in its RAM about multicast.
pub(super) struct GroupList {
    ids: GroupIds,
    /// Group, front port and sender -> last heard of.
    listeners: BTreeMap<(Mac, u32, u32), u64>,
    /// Joined towards the talkers: group and front port.
    told: BTreeSet<(Mac, u32)>,
    /// Table entries still to be written, and the oldest wish behind each.
    unwritten: BTreeMap<Mac, Option<u64>>,
    /// Packets that wait for software forwarding.
    packets_b: u64,
    /// Who listens is being asked again after a boot: the table keeps what it has.
    learning: bool,
    counts: Counts,
}

/// What a switch's CPU did about multicast over the whole run.
#[derive(Debug, Clone, Serialize)]
pub struct MulticastControlSummary {
    /// Listeners put on the list, taken off it by a leave, and because they were silent.
    pub joins: u64,
    pub leaves: u64,
    pub expired: u64,
    /// Times a listener found no room in the RAM, a group none in the switch's table, and a packet
    /// for software forwarding none in the RAM.
    pub refused_memory: u64,
    pub refused_table: u64,
    pub packets_refused: u64,
    pub max_listeners: usize,
    pub max_memory_b: u64,
    /// Longest time from a listener's wish until this switch's table had its port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join_delay_max_s: Option<f64>,
}

impl GroupList {
    pub(super) fn new(path: &str, obs: &mut Observer) -> Self {
        let mut num = |name: &str, unit| obs.num(format!("{path}.multicast.{name}"), unit, 0.0);
        Self {
            ids: GroupIds {
                listeners: num("listeners", "1"),
                memory: num("memoryUsed", "B"),
                refused: num("refused", "1"),
            },
            listeners: BTreeMap::new(),
            told: BTreeSet::new(),
            unwritten: BTreeMap::new(),
            packets_b: 0,
            learning: false,
            counts: Counts::default(),
        }
    }

    fn memory_b(&self, membership: Bytes) -> u64 {
        self.listeners.len() as u64 * membership.0 as u64 + self.packets_b
    }

    /// The front ports behind which someone listens, in order.
    fn ports(&self, mac: Mac) -> Vec<u32> {
        let of_group = (mac, 0, 0)..=(mac, u32::MAX, u32::MAX);
        let mut ports: Vec<u32> = self.listeners.range(of_group).map(|(k, _)| k.1).collect();
        ports.dedup();
        ports
    }

    /// The CPU starts from reset.
    pub(super) fn forget(&mut self) {
        self.listeners.clear();
        self.told.clear();
        self.unwritten.clear();
        self.packets_b = 0;
        self.learning = false;
    }

    pub(super) fn summary(&self) -> MulticastControlSummary {
        let c = self.counts;
        MulticastControlSummary {
            joins: c.joins,
            leaves: c.leaves,
            expired: c.expired,
            refused_memory: c.refused_memory,
            refused_table: c.refused_table,
            packets_refused: c.packets_refused,
            max_listeners: c.listeners_max,
            max_memory_b: c.memory_max_b,
            join_delay_max_s: c.join_delay_max_ns.map(|ns| ns as f64 * 1e-9),
        }
    }
}

impl MulticastControlSummary {
    pub(super) fn warnings(&self, path: &str) -> Vec<String> {
        let refused = [
            (
                self.refused_memory,
                "a listener found no room in the CPU's RAM",
            ),
            (
                self.refused_table,
                "a group found no room in the switch's multicast table",
            ),
            (
                self.packets_refused,
                "a packet for software forwarding found no room in the RAM",
            ),
        ];
        let refused = refused.iter().filter(|(n, _)| *n > 0);
        refused
            .map(|(n, what)| format!("{path}.multicast: {what}, {n} times"))
            .collect()
    }
}

/// Streams with times for joining and leaving that cannot work.
pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    let controlled = |n: &NodeSpec| n.multicast_control().is_some();
    let any = spec.nodes.iter().any(controlled);
    for s in &spec.streams {
        let times = [("joinAt", s.join_at_s), ("leaveAt", s.leave_at_s)];
        let path = format!("{}.{}", spec.system, s.name);
        for (name, t) in times.iter().filter_map(|(n, t)| Some((n, (*t)?))) {
            if !(t.0.is_finite() && t.0 >= 0.0) {
                return Err(format!("{path}: {name} must not be negative"));
            }
            if s.group.is_none() || s.broadcast {
                return Err(format!("{path}: {name} needs a multicast `group` to join"));
            }
            if !any {
                return Err(format!(
                    "{path}: {name} needs a switch whose controller directs multicast (MulticastControl)"
                ));
            }
        }
        if s.leave_at_s
            .is_some_and(|t| t <= s.join_at_s.unwrap_or(Seconds(0.0)))
        {
            return Err(format!("{path}: leaveAt must be after joinAt"));
        }
    }
    Ok(())
}

impl NetSim {
    fn group_control(&mut self) -> &mut GroupControl {
        let control = self.multicast.control.as_mut();
        control.expect("a network with multicast control")
    }

    /// The switch's CPU directs multicast.
    pub(super) fn directs_multicast(&self, node: usize) -> bool {
        let mcu = self.nodes[node].mcu.as_ref();
        mcu.is_some_and(|m| m.groups.is_some())
    }

    fn multicast_settings(&self, node: usize) -> &crate::net::MulticastControl {
        let bridge = self.nodes[node].bridge.as_ref();
        let management = bridge.and_then(|b| b.management.as_ref());
        let control = management.and_then(|m| m.multicast.as_ref());
        control.expect("a switch with multicast control")
    }

    pub(super) fn group_list(&mut self, node: usize) -> &mut GroupList {
        let mcu = self.nodes[node].mcu.as_mut();
        let list = mcu.and_then(|m| m.groups.as_mut());
        list.expect("a switch with multicast control")
    }

    /// The listener of stream `si` is in its group now, as the model has it.
    pub(super) fn listens(&self, si: usize, now: u64) -> bool {
        let s = &self.spec.streams[self.streams[si].spec_ix];
        s.join_at_s.is_none_or(|t| s_to_ns(t) <= now)
            && s.leave_at_s.is_none_or(|t| now < s_to_ns(t))
    }

    // ---- setup ----

    /// Who listens to which address, and the way from each bridge to the talkers.
    pub(super) fn build_group_control(&mut self) {
        if !(0..self.nodes.len()).any(|n| self.directs_multicast(n)) {
            return;
        }
        let mut control = GroupControl {
            rng: Rng::for_path(
                self.spec.sim.seed,
                &format!("{}.multicast", self.spec.system),
            ),
            what: self.obs.what("multicast control"),
            addresses: BTreeMap::new(),
            listeners: Vec::new(),
            towards: HashMap::new(),
            passed: HashMap::new(),
            seq: 0,
            up: BTreeSet::new(),
        };
        for g in self.multicast.groups.iter().filter(|g| !g.flood) {
            let first = &self.streams[g.members[0]];
            control.addresses.entry(g.mac).or_insert(Address {
                ip4: g.ip4,
                ip6: g.ip6,
                ipv6: matches!(first.ip, IpVersion::Ipv6),
            });
            for &m in &g.members {
                self.add_listener(&mut control, g.mac, m);
            }
        }
        self.multicast.control = Some(control);
    }

    fn add_listener(&self, control: &mut GroupControl, mac: Mac, stream: usize) {
        let route = &self.routes[self.streams[stream].route as usize];
        let peers = route.iter().map(|&p| self.ports[p as usize].peer);
        let entered: Vec<usize> = peers.flatten().collect();
        let Some((&port, bridges)) = entered.split_last() else {
            return;
        };
        for &towards in bridges {
            let key = (self.ports[towards].node, mac);
            let ports = control.towards.entry(key).or_default();
            if !ports.contains(&towards) {
                ports.push(towards);
            }
        }
        let known = control.listeners.iter_mut();
        match known.into_iter().find(|l| l.port == port && l.mac == mac) {
            Some(l) => l.streams.push(stream),
            None => control.listeners.push(Listener {
                port,
                mac,
                streams: vec![stream],
                joined: false,
                change: 0,
                changed_ns: 0,
            }),
        }
    }

    pub(super) fn begin_group_control(&mut self, q: &mut EventQueue<Ev>) {
        if self.multicast.control.is_none() {
            return;
        }
        let named = self.spec.streams.iter();
        let named = named.flat_map(|s| [s.join_at_s, s.leave_at_s]).flatten();
        let times: BTreeSet<u64> = named.map(s_to_ns).chain([0]).collect();
        for at in times {
            q.schedule(SimTimeNs(at), Ev::Group(GroupEv::Look));
        }
        for port in 0..self.ports.len() {
            if self.directs_multicast(self.ports[port].node) && !self.link_down(port) {
                self.group_control().up.insert(port);
            }
        }
    }

    // ---- listeners ----

    pub(super) fn on_group_event(&mut self, now: u64, what: GroupEv, q: &mut EventQueue<Ev>) {
        match what {
            GroupEv::Look => self.look_at_listeners(now, q),
            GroupEv::Repeat { listener, change } => {
                if self.group_control().listeners[listener as usize].change == change {
                    self.tell(now, listener as usize, true, q);
                }
            }
            GroupEv::Answer { listener } => {
                if self.group_control().listeners[listener as usize].joined {
                    self.tell(now, listener as usize, false, q);
                }
            }
        }
    }

    /// Listeners join and leave: by the model's times, and because they come and go themselves.
    pub(super) fn look_at_listeners(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        let Some(control) = &self.multicast.control else {
            return;
        };
        for ix in 0..control.listeners.len() {
            let l = &self.group_control().listeners[ix];
            let (port, was, streams) = (l.port, l.joined, l.streams.clone());
            let on = self.runs(self.ports[port].node) && !self.link_down(port);
            let wants = streams.iter().any(|&s| self.listens(s, now));
            for s in streams {
                if !self.listens(s, now) {
                    self.not_wanted_any_more(s);
                }
            }
            if was == (on && wants) {
                continue;
            }
            let control = self.group_control();
            let l = &mut control.listeners[ix];
            l.joined = on && wants;
            l.change += 1;
            l.changed_ns = now;
            let (listener, change) = (ix as u32, l.change);
            if on {
                let again = now + control.delay(REPEAT_WITHIN_NS);
                let repeat = GroupEv::Repeat { listener, change };
                q.schedule(SimTimeNs(again), Ev::Group(repeat));
                self.tell(now, ix, true, q);
            }
        }
        self.ask_at_new_ports(now, q);
    }

    /// The listener of `stream` has left: what is under way to it is neither lost nor delivered.
    fn not_wanted_any_more(&mut self, stream: usize) {
        let from = self.obs.stats_from_ns;
        let s = &mut self.streams[stream];
        let counted = s.frames.drain().filter(|(_, f)| f.release_t >= from);
        s.released_counted -= counted.count() as u64;
    }

    /// A listener says whether it listens. `change`: unasked, because that has changed.
    fn tell(&mut self, now: u64, listener: usize, change: bool, q: &mut EventQueue<Ev>) {
        let l = &self.group_control().listeners[listener];
        let (port, mac) = (l.port, l.mac);
        let (kind, time_ns) = match (l.joined, change) {
            (true, true) => (GroupKind::Join, l.changed_ns),
            (true, false) => (GroupKind::Join, now),
            (false, _) => (GroupKind::Leave, now),
        };
        let msg = self.group_message(kind, mac, port, time_ns);
        let frame = self.group_frame(msg, port, !change);
        self.enqueue(now, port, frame, q);
    }

    fn group_message(&mut self, kind: GroupKind, mac: Mac, from: usize, time_ns: u64) -> GroupMsg {
        let control = self.group_control();
        control.seq += 1;
        GroupMsg {
            kind,
            mac,
            ipv6: control.addresses.get(&mac).is_some_and(|a| a.ipv6),
            from: from as u32,
            seq: control.seq,
            time_ns,
        }
    }

    /// `msg` as `port` sends it, with the bytes that go over the wire.
    fn group_frame(&mut self, msg: GroupMsg, port: usize, answer: bool) -> Frame {
        let (node, local) = (self.ports[port].node, self.local_port(port));
        let content = match msg.kind {
            GroupKind::Query => wire::GroupContent::Query {
                max_response_ms: (msg.time_ns / 1_000_000) as u32,
                interval_s: self.multicast_settings(node).query_interval_s.0 as u32,
            },
            kind => {
                let group = &self.group_control().addresses[&msg.mac];
                wire::GroupContent::Report {
                    ip4: group.ip4,
                    ip6: group.ip6,
                    record: match (kind, answer) {
                        (GroupKind::Leave, _) => wire::RECORD_LEAVE,
                        (_, true) => wire::RECORD_LISTENS,
                        _ => wire::RECORD_JOIN,
                    },
                }
            }
        };
        let raw = wire::group_message(
            &wire::GroupSender {
                mac: check::mac_of(&self.spec, node, local),
                ip4: check::port_ipv4_of(&self.spec, node, local),
                ip6: check::port_ipv6_of(&self.spec, node, local),
                ipv6: msg.ipv6,
            },
            &content,
        );
        let bytes = (raw.len() as u32 + 4).max(64);
        let raw = wire::pad_to(raw, bytes as usize - 4);
        let pkt = Some(Arc::new(Packet::whole(raw)));
        Frame::new(bytes, PRIORITY, pkt, Payload::Group(msg))
    }

    // ---- on the way ----

    /// A message about groups arrived at `port`.
    pub(super) fn on_group_rx(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        msg: GroupMsg,
        q: &mut EventQueue<Ev>,
    ) {
        let node = self.ports[port].node;
        if self.nodes[node].bridge.is_none() {
            if msg.kind == GroupKind::Query {
                self.answer_query(now, port, msg, q);
            }
        } else if self.directs_multicast(node) {
            let task = Task::Group {
                port: port as u32,
                msg,
            };
            self.mcu_enter(now, node, frame.bytes, task, q);
        } else {
            self.pass_group_message(now, port, frame, msg, q);
        }
    }

    fn answer_query(&mut self, now: u64, port: usize, msg: GroupMsg, q: &mut EventQueue<Ev>) {
        let control = self.group_control();
        let addresses = &control.addresses;
        let asked = |l: &Listener| l.joined && l.port == port && addresses[&l.mac].ipv6 == msg.ipv6;
        let listeners = control.listeners.iter().enumerate();
        let asked: Vec<usize> = listeners
            .filter(|(_, l)| asked(l))
            .map(|(i, _)| i)
            .collect();
        for listener in asked {
            let at = now + control.delay(msg.time_ns);
            let listener = listener as u32;
            q.schedule(SimTimeNs(at), Ev::Group(GroupEv::Answer { listener }));
        }
    }

    /// A bridge without multicast control passes a query on to all, a report towards the talkers.
    fn pass_group_message(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        msg: GroupMsg,
        q: &mut EventQueue<Ev>,
    ) {
        let node = self.ports[port].node;
        let last = self
            .group_control()
            .passed
            .entry((node, msg.from))
            .or_default();
        if msg.seq <= *last {
            return;
        }
        *last = msg.seq;
        let mut out = match msg.kind {
            GroupKind::Query => self.connected_ports(node),
            _ => self.towards_talkers(node, msg.mac),
        };
        out.retain(|&p| p != port);
        for p in out {
            self.bridge_egress(now, p, frame.clone(), q);
        }
    }

    pub(super) fn connected_ports(&self, node: usize) -> Vec<usize> {
        let base = self.nodes[node].port_base;
        (base..self.ports.len())
            .take_while(|&p| self.ports[p].node == node)
            .filter(|&p| self.ports[p].peer.is_some())
            .collect()
    }

    /// The ports of `node` towards the talkers of `mac` that end at another bridge: a talker does
    /// not care who listens.
    fn towards_talkers(&mut self, node: usize, mac: Mac) -> Vec<usize> {
        let ports = self.group_control().towards.get(&(node, mac)).cloned();
        let mut ports = ports.unwrap_or_default();
        ports.retain(|&p| {
            let peer = self.ports[p].peer.map(|peer| self.ports[peer].node);
            peer.is_some_and(|n| self.nodes[n].bridge.is_some())
        });
        ports
    }

    // ---- the switch's CPU ----

    /// The CPU has taken in a message that came by front port `port`.
    pub(super) fn cpu_group_message(
        &mut self,
        now: u64,
        node: usize,
        (port, msg): (u32, GroupMsg),
        q: &mut EventQueue<Ev>,
    ) {
        if msg.kind == GroupKind::Query {
            let list = self.group_list(node);
            let told: Vec<Mac> = list
                .told
                .iter()
                .filter(|t| t.1 == port)
                .map(|t| t.0)
                .collect();
            for mac in told {
                if self.group_control().addresses[&mac].ipv6 == msg.ipv6 {
                    self.cpu_tells(now, node, (mac, port), true, q);
                }
            }
            return;
        }
        let key = (msg.mac, port, msg.from);
        let changed = match msg.kind {
            GroupKind::Leave => {
                let list = self.group_list(node);
                let left = list.listeners.remove(&key).is_some();
                list.counts.leaves += u64::from(left);
                left
            }
            _ => self.cpu_adds_listener(now, node, key),
        };
        if changed {
            let wish = (msg.kind == GroupKind::Join).then_some(msg.time_ns);
            self.cpu_group_changed(now, node, msg.mac, wish, q);
        }
    }

    /// Whether the listener is new on the list.
    fn cpu_adds_listener(&mut self, now: u64, node: usize, key: (Mac, u32, u32)) -> bool {
        let settings = self.multicast_settings(node);
        let (memory, each) = (settings.memory_b.0 as u64, settings.membership_b);
        let list = self.group_list(node);
        if let Some(heard) = list.listeners.get_mut(&key) {
            *heard = now;
            return false;
        }
        if list.memory_b(each) + each.0 as u64 > memory {
            list.counts.refused_memory += 1;
            self.show_group_list(now, node);
            return false;
        }
        list.listeners.insert(key, now);
        list.counts.joins += 1;
        true
    }

    /// Who listens to `mac` has changed: the table, and what the switch tells towards the talkers.
    fn cpu_group_changed(
        &mut self,
        now: u64,
        node: usize,
        mac: Mac,
        wish: Option<u64>,
        q: &mut EventQueue<Ev>,
    ) {
        self.show_group_list(now, node);
        self.cpu_plans_entry(now, node, mac, wish, q);
        for port in self.towards_talkers(node, mac) {
            let port = port as u32;
            let list = self.group_list(node);
            // Not back to the only one who asked for it.
            let listened = list.ports(mac).iter().any(|&p| p != port);
            let told = list.told.contains(&(mac, port));
            if listened == told {
                continue;
            }
            match listened {
                true => list.told.insert((mac, port)),
                false => list.told.remove(&(mac, port)),
            };
            self.cpu_tells(now, node, (mac, port), false, q);
            let again = now + self.group_control().delay(REPEAT_WITHIN_NS);
            let what = mcu::McuEv::TellAgain {
                mac,
                port,
                listened,
            };
            self.mcu_at(again, node, what, q);
        }
    }

    /// The switch repeats a join or leave, if it still holds.
    pub(super) fn cpu_tells_again(
        &mut self,
        now: u64,
        node: usize,
        (mac, port): (Mac, u32),
        listened: bool,
        q: &mut EventQueue<Ev>,
    ) {
        if self.group_list(node).told.contains(&(mac, port)) == listened {
            self.cpu_tells(now, node, (mac, port), false, q);
        }
    }

    /// The switch tells the next one whether someone behind it listens.
    fn cpu_tells(
        &mut self,
        now: u64,
        node: usize,
        (mac, port): (Mac, u32),
        answer: bool,
        q: &mut EventQueue<Ev>,
    ) {
        let kind = match self.group_list(node).told.contains(&(mac, port)) {
            true => GroupKind::Join,
            false => GroupKind::Leave,
        };
        let msg = self.group_message(kind, mac, port as usize, now);
        let frame = self.group_frame(msg, port as usize, answer);
        let ports = vec![port];
        self.mcu_push(now, node, Task::GroupSend { frame, ports }, q);
    }

    /// Have the CPU write the group's table entry, if it is not what the list says.
    fn cpu_plans_entry(
        &mut self,
        now: u64,
        node: usize,
        mac: Mac,
        wish: Option<u64>,
        q: &mut EventQueue<Ev>,
    ) {
        if let Some(oldest) = self.group_list(node).unwritten.get_mut(&mac) {
            *oldest = [*oldest, wish].into_iter().flatten().min();
            return;
        }
        let entry = self
            .multicast_entry(node, &mac)
            .map_or(&[][..], Vec::as_slice);
        if self.entry_from_list(node, mac) != entry {
            self.group_list(node).unwritten.insert(mac, wish);
            self.mcu_push(now, node, Task::Entry(mac), q);
        }
    }

    /// The ports the table should have for `mac`: those of the list, and after a boot, until all
    /// have answered, also those it has.
    fn entry_from_list(&self, node: usize, mac: Mac) -> Vec<u32> {
        let list = self.nodes[node]
            .mcu
            .as_ref()
            .and_then(|m| m.groups.as_ref());
        let list = list.expect("a switch with multicast control");
        let mut ports = list.ports(mac);
        if list.learning {
            ports.extend(self.multicast_entry(node, &mac).into_iter().flatten());
            ports.sort_unstable();
            ports.dedup();
        }
        ports
    }

    /// The CPU has written the entry of `mac`, as the list is now.
    pub(super) fn cpu_wrote_entry(
        &mut self,
        now: u64,
        node: usize,
        mac: Mac,
        q: &mut EventQueue<Ev>,
    ) {
        let ports = self.entry_from_list(node, mac);
        let frees = ports.is_empty();
        let written = self.set_multicast_entry(now, node, mac, ports);
        let list = self.group_list(node);
        let wish = list.unwritten.remove(&mac).flatten();
        if !written {
            list.counts.refused_table += 1;
            self.show_group_list(now, node);
        } else if let Some(wish) = wish {
            let slowest = list.counts.join_delay_max_ns.max(Some(now - wish));
            list.counts.join_delay_max_ns = slowest;
        }
        if frees {
            // Room for a group that found none.
            let macs: BTreeSet<Mac> = self
                .group_list(node)
                .listeners
                .keys()
                .map(|k| k.0)
                .collect();
            let without = |mac: &Mac| {
                let list = self.nodes[node]
                    .mcu
                    .as_ref()
                    .and_then(|m| m.groups.as_ref());
                self.multicast_entry(node, mac).is_none()
                    && list.is_some_and(|l| !l.unwritten.contains_key(mac))
            };
            if let Some(mac) = macs.into_iter().find(without) {
                self.cpu_plans_entry(now, node, mac, None, q);
            }
        }
    }

    fn show_group_list(&mut self, now: u64, node: usize) {
        let each = self.multicast_settings(node).membership_b;
        let list = self.group_list(node);
        let (n, memory) = (list.listeners.len(), list.memory_b(each));
        let c = &mut list.counts;
        c.listeners_max = c.listeners_max.max(n);
        c.memory_max_b = c.memory_max_b.max(memory);
        let refused = c.refused_memory + c.refused_table + c.packets_refused;
        let (a, b, r) = (list.ids.listeners, list.ids.memory, list.ids.refused);
        self.obs.set(now, a, n as f64);
        self.obs.set(now, b, memory as f64);
        self.obs.set(now, r, refused as f64);
    }

    /// The CPU starts from reset: the list is gone, and with the switch core the table.
    pub(super) fn forget_groups(&mut self, now: u64, node: usize, resets_switch: bool) {
        let directs = self.directs_multicast(node);
        if resets_switch {
            self.clear_multicast_table(now, node, !directs);
        }
        if directs {
            self.group_list(node).forget();
            self.show_group_list(now, node);
        }
    }

    // ---- asking ----

    /// The CPU runs again and asks who listens.
    pub(super) fn cpu_learns_groups(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        self.group_list(node).learning = true;
        let within = s_to_ns(self.multicast_settings(node).max_response_s);
        self.mcu_at(now + within + GRACE_NS, node, mcu::McuEv::Learnt, q);
        self.on_query_timer(now, node, q);
    }

    /// Everyone had the time to answer: what nobody asked for leaves the table.
    pub(super) fn cpu_learnt_groups(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        self.group_list(node).learning = false;
        for mac in self.multicast_entries(node) {
            self.cpu_plans_entry(now, node, mac, None, q);
        }
    }

    /// The next round: forget who was silent, and ask all.
    pub(super) fn on_query_timer(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let settings = self.multicast_settings(node);
        let interval = s_to_ns(settings.query_interval_s).max(1);
        let silent = ROUNDS * interval + s_to_ns(settings.max_response_s);
        let list = self.group_list(node);
        let before = list.listeners.len();
        let mut gone = BTreeSet::new();
        list.listeners.retain(|key, heard| {
            let stays = now - *heard <= silent;
            if !stays {
                gone.insert(key.0);
            }
            stays
        });
        list.counts.expired += (before - list.listeners.len()) as u64;
        for mac in gone {
            self.cpu_group_changed(now, node, mac, None, q);
        }
        let ports = self.connected_ports(node);
        self.cpu_asks(now, node, ports, q);
        self.mcu_at(now + interval, node, mcu::McuEv::Query, q);
    }

    fn cpu_asks(&mut self, now: u64, node: usize, ports: Vec<usize>, q: &mut EventQueue<Ev>) {
        let Some(&from) = ports.first() else {
            return;
        };
        let time_ns = s_to_ns(self.multicast_settings(node).max_response_s);
        let addresses = self.group_control().addresses.values();
        let versions: BTreeSet<bool> = addresses.map(|a| a.ipv6).collect();
        for ipv6 in versions {
            let msg = self.group_message(GroupKind::Query, [0; 6], from, time_ns);
            let frame = self.group_frame(GroupMsg { ipv6, ..msg }, from, false);
            let ports = ports.iter().map(|&p| p as u32).collect();
            self.mcu_push(now, node, Task::GroupSend { frame, ports }, q);
        }
    }

    /// A port that has come up is asked at once, not in the next round.
    fn ask_at_new_ports(&mut self, now: u64, q: &mut EventQueue<Ev>) {
        for node in 0..self.nodes.len() {
            if !self.directs_multicast(node) {
                continue;
            }
            let mut new = Vec::new();
            for port in self.connected_ports(node) {
                let up = !self.link_down(port);
                let known = &mut self.group_control().up;
                let changed = if up {
                    known.insert(port)
                } else {
                    known.remove(&port)
                };
                if up && changed {
                    new.push(port);
                }
            }
            if !new.is_empty() && !self.gptp_stopped(node) {
                self.cpu_asks(now, node, new, q);
            }
        }
    }

    // ---- software forwarding ----

    pub(super) fn forwards_in_software(&self, node: usize) -> bool {
        self.directs_multicast(node) && self.multicast_settings(node).software_forwarding
    }

    /// Room in the CPU's RAM for a packet that waits.
    pub(super) fn cpu_keeps_packet(&mut self, now: u64, node: usize, bytes: u32) -> bool {
        let settings = self.multicast_settings(node);
        let (memory, each) = (settings.memory_b.0 as u64, settings.membership_b);
        let list = self.group_list(node);
        let fits = list.memory_b(each) + u64::from(bytes) <= memory;
        match fits {
            true => list.packets_b += u64::from(bytes),
            false => list.counts.packets_refused += 1,
        }
        self.show_group_list(now, node);
        fits
    }

    /// The CPU has looked up a packet: where it goes, or `None` for a group it does not know.
    pub(super) fn cpu_looks_up(
        &mut self,
        now: u64,
        node: usize,
        frame: &Frame,
    ) -> Option<Vec<u32>> {
        let mac = self.multicast.groups[frame.mcast as usize - 1].mac;
        let list = self.group_list(node);
        list.packets_b -= u64::from(frame.bytes);
        let mut ports = list.ports(mac);
        self.show_group_list(now, node);
        if ports.is_empty() {
            return None;
        }
        ports.retain(|&p| Some(p as usize) != frame.ingress_port);
        Some(ports)
    }

    /// Frames per second of the groups for which `node`'s table has no room, when it forwards
    /// them in software.
    pub(super) fn software_forwarding_rate(&self, node: usize) -> f64 {
        if !self.forwards_in_software(node) {
            return 0.0;
        }
        let groups = self.groups_without_room(node);
        let streams = groups.map(|g| &self.streams[self.multicast.groups[g].members[0]]);
        streams
            .map(|s| {
                let datagrams = s.groups.iter().flat_map(|g| &g.1);
                let frames = datagrams.map(|&d| fragment_sizes(d, s.ip, s.mtu, s.vlan).len());
                frames.sum::<usize>() as f64 * 1e9 / s.period_local_ns
            })
            .sum()
    }
}
