//! Nodes and links that are not there from the start: power, start-up, and cables that are
//! plugged in late or come loose.
//!
//! What a node and a link do is in the model: [`PowerSupply`] with [`PowerState`], and
//! [`LinkStartup`] with [`LinkState`]. Here is what follows for the rest of the network:
//! - A node that does not run releases no frames, takes none in and runs no gPTP. Once it runs,
//!   its gPTP starts from nothing, and a switch's management controller boots.
//! - A link is up when its cable is in, both ends have power and `linkUpTime` has passed. What is
//!   sent into it before, what waits in the queues when it goes down and what is on the wire then
//!   is lost. A switch forgets the addresses it learned on that port.
//!
//! A network in which everything is there from the start has none of this and runs as it always
//! did.

use super::*;
use crate::net::vocabulary::net_vocabulary::{
    LinkStartup, LinkState, PowerOff, PowerOn, PowerState, PowerSupply, SignalFound, SignalLost,
};
use sysml_dsl::core_contracts::{Machine, StepOutcome};

/// The literals of [`PowerState`] and [`LinkState`], in their order, for the observer.
const POWER_STATES: [&str; 3] = ["off", "starting", "running"];
const LINK_STATES: [&str; 3] = ["down", "training", "up"];

#[derive(Debug, Clone, Copy)]
pub(super) enum StartupEv {
    Power {
        node: u32,
        on: bool,
    },
    /// The node's software may run now.
    Started {
        node: u32,
    },
    Cable {
        link: u32,
        plugged: bool,
    },
    /// The two ends of the link may have found each other now.
    Trained {
        link: u32,
    },
}

/// How a node came up last.
struct NodeRun {
    supply: PowerSupply,
    machine: Machine<PowerState>,
    /// Only for a node that is not on all the time.
    id: Option<StateId>,
    power_on_ns: u64,
    running_ns: Option<u64>,
    /// First locked to the grandmaster of its applications' domain.
    locked_ns: Option<u64>,
}

struct LinkRun {
    name: String,
    settings: LinkStartup,
    machine: Machine<LinkState>,
    id: StateId,
    /// The nodes and the ports (of the whole network) at its ends.
    nodes: [usize; 2],
    ports: [usize; 2],
    plugged: bool,
    up_ns: Option<u64>,
    went_down_ns: Option<u64>,
}

pub(super) struct Startup {
    /// One per node.
    nodes: Vec<NodeRun>,
    /// Those that are not up all the time, and which of them each port is on.
    links: Vec<LinkRun>,
    link_of_port: Vec<Option<usize>>,
    /// Per stream: when its first frame since its ends came up arrived.
    first_frames: Vec<Option<u64>>,
}

impl Startup {
    /// `None`: everything in the network is there from the start.
    pub(super) fn new(
        spec: &NetSpec,
        nodes: &[NodeRt],
        ports: usize,
        obs: &mut Observer,
    ) -> Option<Self> {
        let port_bases: Vec<usize> = nodes.iter().map(|n| n.port_base).collect();
        let late = |n: &NodeSpec| !n.power.is_always_on() || boots_at_start(n);
        let late_node = spec.nodes.iter().any(late);
        if !late_node && spec.links.iter().all(|l| l.cable.is_always_up()) {
            return None;
        }
        let nodes = spec.nodes.iter().map(|n| NodeRun::new(n, spec, obs));
        let mut out = Self {
            nodes: nodes.collect(),
            links: Vec::new(),
            link_of_port: vec![None; ports],
            first_frames: Vec::new(),
        };
        for l in &spec.links {
            let fixed = |end: (usize, usize)| spec.nodes[end.0].power.is_always_on();
            if l.cable.is_always_up() && fixed(l.a) && fixed(l.b) {
                continue;
            }
            let run = LinkRun::new(l, spec, &port_bases, obs);
            for p in run.ports {
                out.link_of_port[p] = Some(out.links.len());
            }
            out.links.push(run);
        }
        Some(out)
    }

    fn link(&self, port: usize) -> Option<&LinkRun> {
        self.link_of_port[port].map(|l| &self.links[l])
    }

    fn has_power(&self, node: usize) -> bool {
        self.nodes[node].machine.state() != PowerState::Off
    }
}

/// A switch whose controller boots at t = 0.
fn boots_at_start(n: &NodeSpec) -> bool {
    let management = n.bridge.as_ref().and_then(|b| b.management.as_ref());
    management.is_some_and(|m| m.cold_start)
}

impl NodeRun {
    fn new(n: &NodeSpec, spec: &NetSpec, obs: &mut Observer) -> Self {
        let supply = n.power;
        let state = match supply.on_at_s > Seconds(0.0) {
            true => PowerState::Off,
            false if supply.boot_time_s > Seconds(0.0) => PowerState::Starting,
            false => PowerState::Running,
        };
        let path = format!("{}.{}.power.powerState", spec.system, n.name);
        Self {
            supply,
            machine: Machine::resume(state, 0.0),
            id: (!supply.is_always_on())
                .then(|| obs.enumeration(path, &POWER_STATES, state as usize)),
            power_on_ns: 0,
            running_ns: (state == PowerState::Running && !boots_at_start(n)).then_some(0),
            locked_ns: None,
        }
    }
}

impl LinkRun {
    fn new(l: &LinkSpec, spec: &NetSpec, port_bases: &[usize], obs: &mut Observer) -> Self {
        let path = format!("{}.{}.linkState", spec.system, l.name);
        Self {
            name: l.name.clone(),
            settings: LinkStartup {
                link_up_time_s: l.cable.link_up_time_s,
            },
            machine: Machine::resume(LinkState::Down, 0.0),
            id: obs.enumeration(path, &LINK_STATES, 0),
            nodes: [l.a.0, l.b.0],
            ports: [l.a, l.b].map(|(node, port)| port_bases[node] + port),
            plugged: l.cable.connected_at_s <= Seconds(0.0),
            up_ns: None,
            went_down_ns: None,
        }
    }
}

/// Times that make no sense together.
pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    let sys = &spec.system;
    for n in &spec.nodes {
        let p = &n.power;
        let times = [Some(p.on_at_s), p.off_at_s, p.on_again_at_s];
        in_order(&format!("{sys}.{}.power", n.name), times, p.boot_time_s)?;
    }
    for l in &spec.links {
        let c = &l.cable;
        let times = [
            Some(c.connected_at_s),
            c.disconnected_at_s,
            c.reconnected_at_s,
        ];
        in_order(&format!("{sys}.{}", l.name), times, c.link_up_time_s)?;
    }
    Ok(())
}

fn in_order(path: &str, times: [Option<Seconds>; 3], delay: Seconds) -> Result<(), String> {
    let valid = |t: &Seconds| t.0.is_finite() && t.0 >= 0.0;
    if !times.iter().flatten().chain([&delay]).all(valid) {
        return Err(format!("{path}: a time is negative or not a number"));
    }
    let [on, off, again] = times;
    if again.is_some() && off.is_none() {
        return Err(format!("{path}: it comes back without having gone"));
    }
    if off.is_some_and(|off| Some(off) <= on) || again.is_some_and(|again| Some(again) <= off) {
        return Err(format!("{path}: its times are not one after the other"));
    }
    Ok(())
}

impl NetSim {
    /// The node has power and its software is up.
    pub(super) fn runs(&self, node: usize) -> bool {
        let state = |s: &Startup| s.nodes[node].machine.state();
        self.startup
            .as_ref()
            .is_none_or(|s| state(s) == PowerState::Running)
    }

    /// Nothing gets out of this port.
    pub(super) fn link_down(&self, port: usize) -> bool {
        let link = self.startup.as_ref().and_then(|s| s.link(port));
        link.is_some_and(|l| l.machine.state() != LinkState::Up)
    }

    /// Why a frame that began to arrive at `port` at `rx_start` does not get in.
    pub(super) fn lost_on_arrival(&self, port: usize, rx_start: u64) -> Option<Note> {
        let startup = self.startup.as_ref()?;
        if let Some(link) = startup.link(port) {
            let sent = rx_start.saturating_sub(self.ports[port].prop_ns);
            if link.machine.state() != LinkState::Up || link.went_down_ns >= Some(sent) {
                return Some(Note::LinkDown);
            }
        }
        (!self.runs(self.ports[port].node)).then_some(Note::NodeNotRunning)
    }

    /// How long after t = 0 the node started: its clock settles from then on. `None`: it has not.
    pub(super) fn started_ns(&self, node: usize) -> Option<u64> {
        match &self.startup {
            Some(s) => s.nodes[node].running_ns,
            None => Some(0),
        }
    }

    // ---- what happens ----

    /// The state at t = 0, and the events that the model gives a time.
    pub(super) fn begin_startup(&mut self, q: &mut EventQueue<Ev>) {
        let Some(startup) = self.startup.as_mut() else {
            return;
        };
        startup.first_frames = vec![None; self.streams.len()];
        let mut plan = |at: Option<Seconds>, what| {
            if let Some(at) = at.filter(|t| *t > Seconds(0.0)) {
                q.schedule(SimTimeNs(s_to_ns(at)), Ev::Startup(what));
            }
        };
        for (node, n) in startup.nodes.iter().enumerate() {
            let power = |on| StartupEv::Power {
                node: node as u32,
                on,
            };
            plan(Some(n.supply.on_at_s), power(true));
            plan(n.supply.off_at_s, power(false));
            plan(n.supply.on_again_at_s, power(true));
        }
        for l in &self.spec.links {
            let port = self.nodes[l.a.0].port_base + l.a.1;
            let Some(link) = startup.link_of_port[port] else {
                continue;
            };
            let cable = |plugged| StartupEv::Cable {
                link: link as u32,
                plugged,
            };
            plan(Some(l.cable.connected_at_s), cable(true));
            plan(l.cable.disconnected_at_s, cable(false));
            plan(l.cable.reconnected_at_s, cable(true));
        }
        let links = startup.links.len();
        for node in 0..self.nodes.len() {
            if !self.runs(node) {
                self.lose_node_state(0, node);
                self.plan_start(0, node, q);
            }
        }
        for link in 0..links {
            self.check_signal(0, link, q);
        }
    }

    pub(super) fn on_startup(&mut self, now: u64, what: StartupEv, q: &mut EventQueue<Ev>) {
        match what {
            StartupEv::Power { node, on } => self.switch_power(now, node as usize, on, q),
            StartupEv::Started { node } => self.node_started(now, node as usize, q),
            StartupEv::Cable { link, plugged } => {
                self.startup_mut().links[link as usize].plugged = plugged;
                self.check_signal(now, link as usize, q);
            }
            StartupEv::Trained { link } => self.link_trained(now, link as usize),
        }
    }

    fn startup_mut(&mut self) -> &mut Startup {
        self.startup.as_mut().expect("a network that starts up")
    }

    fn switch_power(&mut self, now: u64, node: usize, on: bool, q: &mut EventQueue<Ev>) {
        let n = &mut self.startup_mut().nodes[node];
        let now_s = now as f64 * 1e-9;
        if on {
            n.machine.dispatch(now_s, &PowerOn {}, &mut n.supply);
            n.power_on_ns = now;
        } else {
            n.machine.dispatch(now_s, &PowerOff {}, &mut n.supply);
            (n.running_ns, n.locked_ns) = (None, None);
        }
        self.show_power(now, node);
        if on {
            self.plan_start(now, node, q);
        } else {
            self.lose_node_state(now, node);
        }
        for link in 0..self.startup_mut().links.len() {
            if self.startup_mut().links[link].nodes.contains(&node) {
                self.check_signal(now, link, q);
            }
        }
    }

    fn show_power(&mut self, now: u64, node: usize) {
        let n = &self.startup_mut().nodes[node];
        if let (Some(id), state) = (n.id, n.machine.state()) {
            self.obs.set(now, id, state as usize as f64);
        }
    }

    /// The node has power: its software is up after the boot time.
    fn plan_start(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let n = &self.startup_mut().nodes[node];
        let Some(due) = n.machine.deadline_s(&n.supply) else {
            return;
        };
        let due = s_to_ns(Seconds(due));
        if due <= now {
            return self.node_started(now, node, q);
        }
        let node = node as u32;
        q.schedule(SimTimeNs(due), Ev::Startup(StartupEv::Started { node }));
    }

    /// The boot time may have passed (unless the power went away meanwhile).
    fn node_started(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let n = &mut self.startup_mut().nodes[node];
        let step = n.machine.advance(now as f64 * 1e-9, &mut n.supply);
        if step != StepOutcome::Moved(PowerState::Running) {
            return;
        }
        self.show_power(now, node);
        if self.nodes[node].mcu.is_some() {
            self.mcu_boot(now, node, true, q);
        } else {
            self.note_running(now, node);
        }
    }

    /// A node without power forgets what it had: received parts of datagrams, and all of gPTP.
    fn lose_node_state(&mut self, now: u64, node: usize) {
        if self.nodes[node].mcu.is_some() {
            self.mcu_stop(now, node, true);
        } else {
            self.forget_gptp(now, node);
        }
        self.cpu_stop(now, node);
        self.pipelines.stop(now, node, &mut self.obs);
        let n = &mut self.nodes[node];
        let mut parts: Vec<_> = n.reasm.drain().map(|(key, _)| key).collect();
        parts.sort_unstable();
        n.reasm_used = 0;
        self.obs.set(now, n.id_reasm, 0.0);
        for (stream, frame, _) in parts {
            self.lose_frame(now, stream as usize, frame);
        }
        for si in 0..self.streams.len() {
            if self.streams[si].talker == node || self.streams[si].listener == node {
                self.startup_mut().first_frames[si] = None;
            }
        }
    }

    /// The cable or the power at one of the link's ends changed.
    fn check_signal(&mut self, now: u64, link: usize, q: &mut EventQueue<Ev>) {
        let startup = self.startup_mut();
        let l = &startup.links[link];
        let signal = l.plugged && l.nodes.iter().all(|&n| startup.has_power(n));
        let l = &mut startup.links[link];
        let now_s = now as f64 * 1e-9;
        let step = match signal {
            true => l.machine.dispatch(now_s, &SignalFound {}, &mut l.settings),
            false => l.machine.dispatch(now_s, &SignalLost {}, &mut l.settings),
        };
        let StepOutcome::Moved(state) = step else {
            return;
        };
        let (id, due) = (l.id, l.machine.deadline_s(&l.settings));
        self.obs.set(now, id, state as usize as f64);
        if state == LinkState::Down {
            return self.link_went_down(now, link);
        }
        let due = due.map_or(now, |s| s_to_ns(Seconds(s)));
        if due <= now {
            return self.link_trained(now, link);
        }
        let link = link as u32;
        q.schedule(SimTimeNs(due), Ev::Startup(StartupEv::Trained { link }));
    }

    /// The training time may have passed (unless the signal went away meanwhile).
    fn link_trained(&mut self, now: u64, link: usize) {
        let l = &mut self.startup_mut().links[link];
        let step = l.machine.advance(now as f64 * 1e-9, &mut l.settings);
        if step == StepOutcome::Moved(LinkState::Up) {
            l.up_ns = Some(now);
            let id = l.id;
            self.obs.set(now, id, LinkState::Up as usize as f64);
        }
    }

    fn link_went_down(&mut self, now: u64, link: usize) {
        let l = &mut self.startup_mut().links[link];
        l.went_down_ns = Some(now);
        l.up_ns = None;
        for port in l.ports {
            self.empty_queues(now, port);
            let node = self.ports[port].node;
            if let Some(l2) = self.nodes[node].l2.as_mut() {
                l2.forget_port(port);
            }
        }
    }

    /// Everything that waits at the port is lost.
    fn empty_queues(&mut self, now: u64, port: usize) {
        let node = self.ports[port].node;
        let shared_cell = self.nodes[node].shared_cell_size_b;
        let is_bridge = self.nodes[node].bridge.is_some();
        for qi in 0..8 {
            let waiting = std::mem::take(&mut self.ports[port].queues[qi]);
            if waiting.is_empty() {
                continue;
            }
            self.ports[port].q_bytes[qi] = 0;
            let (occupancy, frames) = {
                let ids = &self.ports[port].ids[qi];
                (ids.occupancy, ids.frames)
            };
            self.obs.set(now, occupancy, 0.0);
            self.obs.set(now, frames, 0.0);
            for frame in waiting {
                if is_bridge {
                    let held = charged_bytes(frame.bytes, shared_cell);
                    self.release_shared_tx(now, node, frame.shared_slot, held);
                }
                self.lose_into_link(now, port, &frame, qi);
            }
        }
    }

    /// A frame for a link that is down.
    pub(super) fn refuse_link(&mut self, now: u64, port: usize, frame: &Frame) {
        let p = &self.ports[port];
        let (node, qi) = (p.node, p.queue_of(frame));
        if self.nodes[node].bridge.is_some() {
            self.abandon_shared_enqueue(node, frame.shared_slot);
        }
        self.lose_into_link(now, port, frame, qi);
    }

    fn lose_into_link(&mut self, now: u64, port: usize, frame: &Frame, qi: usize) {
        let (drops, at) = (self.ports[port].id_link_drops, self.ports[port].loc);
        self.obs.add(now, drops, 1.0);
        let why = Note::LinkDown;
        self.log(now, EventKind::Drop, at, frame, qi as u8, 0.0, why);
        self.cpu_dropped(now, port, frame);
        self.mark_lost(now, frame);
    }

    // ---- results ----

    /// The software of `node` is up. A later restart of a controller that kept its power is not a
    /// new start.
    pub(super) fn note_running(&mut self, now: u64, node: usize) {
        if let Some(s) = self.startup.as_mut() {
            s.nodes[node].running_ns.get_or_insert(now);
        }
    }

    /// The clock of `node` is locked in domain `dom`.
    pub(super) fn note_locked(&mut self, now: u64, node: usize, dom: usize) {
        if dom != self.nodes[node].app_domain {
            return;
        }
        if let Some(s) = self.startup.as_mut() {
            s.nodes[node].locked_ns.get_or_insert(now);
        }
    }

    pub(super) fn note_first_frame(&mut self, done: u64, stream: usize) {
        if let Some(s) = self.startup.as_mut() {
            s.first_frames[stream].get_or_insert(done);
        }
    }

    pub(super) fn startup_summary(&self) -> Option<StartupSummary> {
        let s = self.startup.as_ref()?;
        let seconds = |t: Option<u64>| t.map(|t| t as f64 * 1e-9);
        let first_frames = |node: usize| {
            let own = self.model_streams().zip(&s.first_frames);
            own.filter(|(stream, _)| stream.listener == node)
                .map(|(stream, at)| FirstFrame {
                    stream: stream.name.clone(),
                    at_s: seconds(*at),
                })
                .collect()
        };
        let nodes = self.nodes.iter().zip(&s.nodes).enumerate();
        Some(StartupSummary {
            nodes: nodes
                .map(|(i, (rt, n))| NodeStartSummary {
                    node: rt.name.clone(),
                    power_on_s: s.has_power(i).then_some(n.power_on_ns as f64 * 1e-9),
                    running_s: seconds(n.running_ns),
                    clock_locked_s: seconds(n.locked_ns),
                    first_frames: first_frames(i),
                })
                .collect(),
            links: (s.links.iter())
                .map(|l| LinkStartSummary {
                    link: l.name.clone(),
                    up_s: seconds(l.up_ns),
                })
                .collect(),
        })
    }

    /// The streams of the model itself: those of service discovery follow them.
    fn model_streams(&self) -> impl Iterator<Item = &StreamRt> {
        let of_model = |(si, _): &(usize, &StreamRt)| !self.is_discovery_message(*si);
        self.streams
            .iter()
            .enumerate()
            .take_while(of_model)
            .map(|(_, s)| s)
    }

    /// Streams whose losses come from the start-up and not from the network.
    pub(super) fn startup_warnings(&self) -> Vec<String> {
        let Some(s) = &self.startup else {
            return Vec::new();
        };
        let from = self.obs.stats_from_ns;
        let late = |at: &Option<u64>| at.is_none_or(|t| t > from);
        let streams = self.model_streams().zip(&s.first_frames);
        streams
            .filter(|(stream, at)| stream.lost > 0 && late(at))
            .map(|(stream, at)| {
                let when = match at {
                    Some(t) => format!("its first frame arrives at {} s", *t as f64 * 1e-9),
                    None => "none of its frames arrives".to_string(),
                };
                format!(
                    "{}.{}: {when}, and the statistics start at sim.warmup = {} s: frames lost \
                     while its nodes and links come up count as lost",
                    self.spec.system, stream.name, self.spec.sim.warmup_s
                )
            })
            .collect()
    }
}

/// How the network came up.
#[derive(Debug, Clone, Serialize)]
pub struct StartupSummary {
    pub nodes: Vec<NodeStartSummary>,
    /// The links that are not up all the time.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkStartSummary>,
}

/// Simulation times; the last start of the node counts. `None`: not (or no longer) the case at
/// the end of the run.
#[derive(Debug, Clone, Serialize)]
pub struct NodeStartSummary {
    pub node: String,
    pub power_on_s: Option<f64>,
    /// Its software is up; for a switch with a management controller, the controller's.
    pub running_s: Option<f64>,
    /// Its clock locked to the grandmaster for the first time. `None` for a grandmaster, too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_locked_s: Option<f64>,
    /// The first whole frame of every stream it listens to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub first_frames: Vec<FirstFrame>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirstFrame {
    pub stream: String,
    pub at_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkStartSummary {
    pub link: String,
    pub up_s: Option<f64>,
}
