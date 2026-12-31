//! A switch's management controller ([`crate::net::SwitchManagement`]): one CPU behind an internal
//! port that does the gPTP of all the switch's ports and domains, next to its other work.
//!
//! What a bridge with a controller does differently, all through one queue and one CPU:
//!
//! - A gPTP message that arrives for the bridge crosses the internal port, waits for the CPU and
//!   is handled when its task ends. Its timestamps are those the front port took on arrival.
//! - A message the bridge sends is built by the CPU, crosses the internal port and joins the
//!   front port's egress queue. Its egress timestamp is read back by a task of its own.
//! - Table writes, flash writes and background work are tasks of the same CPU.
//! - With [`crate::net::MulticastControl`] so are the messages of multicast listeners, and the
//!   packets it forwards in software ([`super::igmp`]).
//!
//! Tasks run to their end, one at a time, in order of arrival (`ptp_first`: waiting gPTP first).

use super::igmp::{GroupList, GroupMsg, Mac, MulticastControlSummary};
use super::*;
use crate::net::vocabulary::net_vocabulary::{
    handle_event, restore_settings, ControllerState, Restart, RestoreRules, SettingsSaved,
    StartForwarding, UpdateStarted, WorkDone, WriteFlashSector, WriteRules, WriteTable,
};
use crate::net::{Bytes, ManagementEvent, ManagementEventKind, ManagementLive, SwitchManagement};
use sysml_dsl::core_contracts::{Machine, Receives, StepOutcome, SysmlItemCore};

/// What a management controller can be doing, in the order of its `state`.
pub const STATES: [&str; 3] = ["running", "updating", "booting"];

/// The residence time and Pdelay turnaround IEEE 802.1AS Annex B asks of a time-aware system.
const ANNEX_B_LIMIT_S: f64 = 10e-3;

#[derive(Debug, Clone, Copy)]
pub(super) enum McuEv {
    /// The next message on the internal port reaches the CPU's queue.
    Arrive,
    TaskDone,
    Booted,
    Background,
    /// A flash sector was written without the CPU.
    FlashDone,
    /// `SwitchManagement::events[ix]` is due.
    Event {
        ix: u16,
    },
    /// Ask again who listens to multicast.
    Query,
    /// After a boot: every listener had the time to answer.
    Learnt,
    /// Repeat a join or leave towards the talkers of a group.
    TellAgain {
        mac: Mac,
        port: u32,
        listened: bool,
    },
}

pub(super) enum Task {
    Receive(Message),
    Transmit(Frame),
    /// Read the egress timestamp of a message that has left, and act on it.
    Timestamp(Message),
    Background,
    /// Write one table entry: a TCAM rule on or off, or another table's.
    Table(Option<(usize, bool)>),
    Flash,
    /// Write back the multicast entry that a reset has cleared.
    Restore(Mac),
    /// Write a multicast entry as the list of listeners has it.
    Entry(Mac),
    /// Take in a message about multicast groups that came by a front port.
    Group {
        port: u32,
        msg: GroupMsg,
    },
    /// Build and send one, out of these front ports.
    GroupSend {
        frame: Frame,
        ports: Vec<u32>,
    },
    /// Forward a multicast packet in software.
    Forward(Frame),
}

pub(super) struct Message {
    at: PtpEnd,
    msg: Ptp,
    stamps: (f64, f64),
}

const KINDS: [&str; 8] = [
    "ptpReceive",
    "ptpTransmit",
    "timestampRead",
    "background",
    "tableWrite",
    "flashWrite",
    "multicastMessage",
    "multicastForward",
];

impl Task {
    fn kind(&self) -> usize {
        match self {
            Task::Receive(_) => 0,
            Task::Transmit(_) => 1,
            Task::Timestamp(_) => 2,
            Task::Background => 3,
            Task::Table(_) | Task::Restore(_) | Task::Entry(_) => 4,
            Task::Flash => 5,
            Task::Group { .. } | Task::GroupSend { .. } => 6,
            Task::Forward(_) => 7,
        }
    }
    /// Those that the CPU hands itself one by one always find room.
    fn needs_room(&self) -> bool {
        !matches!(self.kind(), 4 | 5)
    }
    fn is_ptp(&self) -> bool {
        self.kind() < 3
    }
}

struct Waiting {
    task: Task,
    since: u64,
    order: u64,
}

struct Running {
    task: Task,
    start: u64,
    end: u64,
}

/// What an event of the model turns into, done in order; one table or flash write at a time, so
/// other tasks get in between.
enum Step {
    Rule(usize, bool),
    Multicast(Mac),
    Table,
    Flash,
    /// The flash now holds the rules as they are.
    Saved,
    /// The switch core forwards again.
    Forward,
    Reboot,
}

/// Where the model's actions send the work: the steps, and the TCAM rules they are about.
struct Work<'a> {
    steps: Vec<Step>,
    /// The rules an event turns off and on, by their place in the TCAM.
    changes: Vec<(usize, bool)>,
    /// Per rule: is it in the table, and in the saved settings?
    active: &'a [bool],
    saved: &'a [bool],
    /// The multicast entries that a reset has cleared.
    cleared: Vec<Mac>,
}

impl Receives<WriteRules> for Work<'_> {
    fn send(&mut self, item: WriteRules) {
        let changes = self.changes.iter().filter(|(_, on)| *on == item.enable);
        self.steps
            .extend(changes.map(|&(rule, on)| Step::Rule(rule, on)));
    }
}

impl Receives<RestoreRules> for Work<'_> {
    fn send(&mut self, _: RestoreRules) {
        let rules = self.saved.iter().zip(self.active).enumerate();
        let written = rules.filter(|(_, (saved, active))| **saved || **active);
        self.steps
            .extend(written.map(|(rule, (saved, _))| Step::Rule(rule, *saved)));
        self.steps
            .extend(self.cleared.drain(..).map(Step::Multicast));
    }
}

macro_rules! steps {
    ($($item:ident => $step:ident),* $(,)?) => {$(
        impl Receives<$item> for Work<'_> {
            fn send(&mut self, _: $item) {
                self.steps.push(Step::$step);
            }
        }
    )*};
}
steps! {
    WriteTable => Table,
    WriteFlashSector => Flash,
    SettingsSaved => Saved,
    StartForwarding => Forward,
    Restart => Reboot,
}

#[derive(Default, Clone, Copy)]
struct KindStats {
    done: u64,
    dropped: u64,
    busy_ns: u64,
    wait_ns: u64,
    wait_max_ns: u64,
}

struct Ids {
    busy: StateId,
    queue: StateId,
    drops: StateId,
    state: StateId,
}

pub(super) struct McuRt {
    rng: Rng,
    loc: LocId,
    ids: Ids,
    ptp: VecDeque<Waiting>,
    other: VecDeque<Waiting>,
    running: Option<Running>,
    order: u64,
    /// Frames on the internal port towards the CPU, and when each direction is free again.
    arriving: VecDeque<Task>,
    in_free: u64,
    out_free: u64,
    in_busy_ns: u64,
    out_busy_ns: u64,
    /// The model's state machine; [`STATES`] has the names of its states.
    machine: Machine<ControllerState>,
    /// Events of before the last boot are void.
    epoch: u32,
    /// The same for background work and model events, void after a live edit of them.
    background_epoch: u32,
    events_epoch: u32,
    jobs: VecDeque<ManagementEvent>,
    steps: VecDeque<Step>,
    /// An event is being done (or the tables written after a boot).
    working: bool,
    /// Per TCAM rule of the bridge: in the switch's table, and in the settings in flash.
    active: Vec<bool>,
    saved: Vec<bool>,
    pub(super) forwarding: bool,
    /// If it directs multicast.
    pub(super) groups: Option<GroupList>,
    stats: [KindStats; 8],
    queue_max: usize,
    /// Highest queue since [`McuRt::take_queue_peak`].
    queue_peak: usize,
    reboots: u32,
    down_ns: u64,
    down_since: Option<u64>,
    residence_max_ns: f64,
    turnaround_max_ns: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagementTaskSummary {
    /// `ptpReceive`, `ptpTransmit`, `timestampRead`, `background`, `tableWrite`, `flashWrite`,
    /// `multicastMessage`, `multicastForward`.
    pub kind: String,
    pub done: u64,
    pub dropped: u64,
    pub cpu_s: f64,
    pub wait_mean_s: f64,
    pub wait_max_s: f64,
}

/// What a switch's management controller did over the whole run.
#[derive(Debug, Clone, Serialize)]
pub struct ManagementSummary {
    pub path: String,
    pub node: String,
    /// The internal port.
    pub port: String,
    /// Part of the run the CPU worked.
    pub utilization: f64,
    /// The CPU time per second that gPTP and the background work ask for; from 1 on it cannot
    /// keep up.
    pub expected_load: f64,
    pub max_queue: usize,
    pub dropped: u64,
    /// Load of the internal port, towards the CPU and from it.
    pub port_utilization_in: f64,
    pub port_utilization_out: f64,
    /// Longest time between a Sync's arrival and its departure from another port, and between a
    /// Pdelay_Req and its answer, on the switch's clock.
    pub sync_residence_max_s: f64,
    pub pdelay_turnaround_max_s: f64,
    /// Reboots after the start, and the time without a running CPU.
    pub reboots: u32,
    pub down_s: f64,
    pub tasks: Vec<ManagementTaskSummary>,
    /// If it directs multicast.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multicast: Option<MulticastControlSummary>,
}

pub(super) fn validate(node: &NodeSpec) -> Result<(), String> {
    let Some(bridge) = &node.bridge else {
        return Ok(());
    };
    let Some(m) = &bridge.management else {
        return Ok(());
    };
    let ports: Vec<&str> = node.ports.iter().map(|p| p.name.as_str()).collect();
    let rules: Vec<&str> = bridge.tcam.iter().map(|r| r.name.as_str()).collect();
    if m.multicast.is_some() && (bridge.l2.is_some() || bridge.tcam_only) {
        return Err(format!(
            "{}.management: multicast control needs the bridge's multicast table; with `l2` or `tcamOnly` it forwards by other tables",
            node.name
        ));
    }
    m.check(&ports, &rules)
        .map_err(|e| format!("{}.management: {e}", node.name))
}

impl McuRt {
    pub(super) fn new(
        m: &SwitchManagement,
        rules: &[crate::spec::TcamRule],
        path: &str,
        seed: u64,
        obs: &mut Observer,
    ) -> Self {
        let path = format!("{path}.management");
        let saved: Vec<bool> = rules
            .iter()
            .map(|r| !m.inactive_rules.contains(&r.name))
            .collect();
        Self {
            rng: Rng::for_path(seed, &path),
            groups: m.multicast.as_ref().map(|_| GroupList::new(&path, obs)),
            loc: obs.loc(&path),
            ids: Ids {
                busy: obs.num(format!("{path}.cpuBusy"), "1", 0.0),
                queue: obs.num(format!("{path}.queue"), "1", 0.0),
                drops: obs.num(format!("{path}.drops"), "1", 0.0),
                state: obs.enumeration(format!("{path}.state"), &STATES, 0),
            },
            ptp: VecDeque::new(),
            other: VecDeque::new(),
            running: None,
            order: 0,
            arriving: VecDeque::new(),
            in_free: 0,
            out_free: 0,
            in_busy_ns: 0,
            out_busy_ns: 0,
            machine: Machine::resume(ControllerState::Running, 0.0),
            epoch: 0,
            background_epoch: 0,
            events_epoch: 0,
            jobs: VecDeque::new(),
            steps: VecDeque::new(),
            working: false,
            active: saved.clone(),
            saved,
            forwarding: true,
            stats: Default::default(),
            queue_max: 0,
            queue_peak: 0,
            reboots: 0,
            down_ns: 0,
            down_since: None,
            residence_max_ns: 0.0,
            turnaround_max_ns: 0.0,
        }
    }

    pub(super) fn rule_active(&self, rule: usize) -> bool {
        self.active[rule]
    }

    fn is_booting(&self) -> bool {
        self.machine.state() == ControllerState::Booting
    }

    fn waiting(&self) -> usize {
        self.ptp.len() + self.other.len()
    }

    fn busy_ns(&self, now: u64) -> u64 {
        let ended: u64 = self.stats.iter().map(|k| k.busy_ns).sum();
        ended + self.running.as_ref().map_or(0, |r| now - r.start)
    }

    fn dropped(&self) -> u64 {
        self.stats.iter().map(|k| k.dropped).sum()
    }

    pub(super) fn live(&self, now: u64) -> ManagementLive {
        ManagementLive {
            state: self.machine.state().sysml_state_name(),
            busy_s: self.busy_ns(now) as f64 * 1e-9,
            queue: self.waiting() as u32,
            dropped: self.dropped(),
        }
    }

    pub(super) fn take_queue_peak(&mut self) -> u32 {
        let now = self.waiting();
        std::mem::replace(&mut self.queue_peak, now) as u32
    }

    /// The oldest waiting task, or the oldest gPTP one if those go first.
    fn next(&mut self, ptp_first: bool) -> Option<Waiting> {
        match (self.ptp.front(), self.other.front()) {
            (Some(p), Some(o)) if ptp_first || p.order < o.order => self.ptp.pop_front(),
            (_, Some(_)) => self.other.pop_front(),
            _ => self.ptp.pop_front(),
        }
    }
}

impl NetSim {
    fn mcu(&mut self, node: usize) -> &mut McuRt {
        self.nodes[node].mcu.as_mut().expect("a managed switch")
    }

    fn management(&self, node: usize) -> &SwitchManagement {
        let bridge = self.nodes[node].bridge.as_ref();
        bridge
            .and_then(|b| b.management.as_ref())
            .expect("a managed switch")
    }

    /// The node's gPTP software is not running.
    pub(super) fn gptp_stopped(&self, node: usize) -> bool {
        let mcu = self.nodes[node].mcu.as_ref();
        mcu.is_some_and(|m| m.is_booting()) || !self.runs(node)
    }

    pub(super) fn mcu_at(&mut self, at: u64, node: usize, what: McuEv, q: &mut EventQueue<Ev>) {
        let m = self.mcu(node);
        let epoch = match what {
            McuEv::Arrive => 0,
            McuEv::Background => m.background_epoch,
            McuEv::Event { .. } => m.events_epoch,
            _ => m.epoch,
        };
        let node = node as u32;
        q.schedule(SimTimeNs(at), Ev::Mcu { node, epoch, what });
    }

    pub(super) fn start_mcus(&mut self, q: &mut EventQueue<Ev>) {
        for node in 0..self.nodes.len() {
            if self.nodes[node].mcu.is_none() {
                continue;
            }
            self.schedule_background(0, node, q);
            self.schedule_events(0, node, &[], q);
            if self.management(node).cold_start && self.runs(node) {
                self.mcu_boot(0, node, true, q);
            } else if self.directs_multicast(node) && self.runs(node) {
                self.mcu_at(0, node, McuEv::Query, q);
            }
        }
    }

    /// The first background task from `now` on, at a point of the period drawn from the run seed.
    fn schedule_background(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        if let Some(p) = self.management(node).background_period_s {
            let at = now + self.mcu(node).rng.next_u64() % s_to_ns(p);
            self.mcu_at(at, node, McuEv::Background, q);
        }
    }

    /// Schedule the model's events that are still to come; `seen` had their chance already.
    fn schedule_events(
        &mut self,
        now: u64,
        node: usize,
        seen: &[ManagementEvent],
        q: &mut EventQueue<Ev>,
    ) {
        let due: Vec<(u64, u16)> = (self.management(node).events.iter().enumerate())
            .map(|(ix, e)| (s_to_ns(e.at_s), ix, seen.contains(e)))
            .filter(|&(at, _, seen)| at > now || (at == now && !seen))
            .map(|(at, ix, _)| (at, ix as u16))
            .collect();
        for (at, ix) in due {
            self.mcu_at(at, node, McuEv::Event { ix }, q);
        }
    }

    /// Settings of a running controller changed from `old`.
    pub(super) fn mcu_edited(&mut self, node: usize, old: &SwitchManagement) {
        let Some(mut q) = self.time.suspend() else {
            return;
        };
        let (now, new) = (self.time.now_ns, self.management(node));
        let period = old.background_period_s != new.background_period_s;
        let events = old.events != new.events;
        if period {
            self.mcu(node).background_epoch += 1;
            self.schedule_background(now, node, &mut q);
        }
        if events {
            self.mcu(node).events_epoch += 1;
            self.schedule_events(now, node, &old.events, &mut q);
        }
        self.time.resume(q);
    }

    pub(super) fn on_mcu(
        &mut self,
        now: u64,
        node: usize,
        epoch: u32,
        what: McuEv,
        q: &mut EventQueue<Ev>,
    ) {
        let m = self.mcu(node);
        match what {
            McuEv::Arrive => {
                let task = m.arriving.pop_front().expect("a frame on the port");
                self.mcu_push(now, node, task, q);
            }
            McuEv::TaskDone if epoch == m.epoch => self.mcu_task_done(now, node, q),
            McuEv::FlashDone if epoch == m.epoch => {
                m.stats[5].done += 1;
                self.mcu_step(now, node, q);
            }
            McuEv::Booted if epoch == m.epoch => self.mcu_booted(now, node, q),
            McuEv::Query if epoch == m.epoch => self.on_query_timer(now, node, q),
            McuEv::Learnt if epoch == m.epoch => self.cpu_learnt_groups(now, node, q),
            McuEv::TellAgain {
                mac,
                port,
                listened,
            } if epoch == m.epoch => self.cpu_tells_again(now, node, (mac, port), listened, q),
            McuEv::Background if epoch == m.background_epoch => {
                if !m.is_booting() {
                    self.mcu_push(now, node, Task::Background, q);
                }
                if let Some(p) = self.management(node).background_period_s {
                    self.mcu_at(now + s_to_ns(p), node, McuEv::Background, q);
                }
            }
            McuEv::Event { ix } if epoch == m.events_epoch => {
                let event = self.management(node).events[ix as usize].clone();
                let m = self.mcu(node);
                m.jobs.push_back(event);
                if !m.is_booting() && !m.working {
                    self.mcu_step(now, node, q);
                }
            }
            _ => {}
        }
    }

    // ---- the internal port ----

    /// A gPTP message of `bytes` for the switch arrived at a front port: it goes to the CPU.
    pub(super) fn mcu_receive(
        &mut self,
        now: u64,
        at: PtpEnd,
        bytes: u32,
        (msg, stamps): (Ptp, (f64, f64)),
        q: &mut EventQueue<Ev>,
    ) {
        let task = Task::Receive(Message { at, msg, stamps });
        self.mcu_enter(now, at.node, bytes, task, q);
    }

    /// A frame of `bytes` crosses the internal port and becomes a task of the CPU.
    pub(super) fn mcu_enter(
        &mut self,
        now: u64,
        node: usize,
        bytes: u32,
        task: Task,
        q: &mut EventQueue<Ev>,
    ) {
        let (wire, latency) = self.mcu_port_ns(node, bytes);
        let m = self.mcu(node);
        m.in_free = m.in_free.max(now) + wire;
        m.in_busy_ns += wire;
        m.arriving.push_back(task);
        let arrives = m.in_free + latency;
        self.mcu_at(arrives, node, McuEv::Arrive, q);
    }

    /// A frame of the CPU crosses the internal port, once, and joins the queues of `ports`.
    pub(super) fn mcu_leave(
        &mut self,
        now: u64,
        node: usize,
        frame: &Frame,
        ports: &[u32],
        q: &mut EventQueue<Ev>,
    ) {
        let (wire, latency) = self.mcu_port_ns(node, frame.bytes);
        let m = self.mcu(node);
        m.out_free = m.out_free.max(now) + wire;
        m.out_busy_ns += wire;
        let at = SimTimeNs(m.out_free + latency);
        for &port in ports {
            let frame = frame.clone();
            q.schedule(at, Ev::Enqueue { port, frame });
        }
    }

    fn mcu_port_ns(&self, node: usize, bytes: u32) -> (u64, u64) {
        let m = self.management(node);
        let on_wire = Bytes((bytes + m.port_tag_b + 20) as f64);
        (
            s_to_ns(on_wire / m.link_speed_bps),
            s_to_ns(m.link_latency_s),
        )
    }

    /// The switch sends a gPTP message: the CPU builds it first.
    pub(super) fn mcu_send(&mut self, now: u64, node: usize, f: Frame, q: &mut EventQueue<Ev>) {
        self.mcu_push(now, node, Task::Transmit(f), q);
    }

    /// A message of the switch left a front port with these timestamps: the CPU reads them.
    pub(super) fn mcu_timestamp(
        &mut self,
        now: u64,
        at: PtpEnd,
        msg: Ptp,
        stamps: (f64, f64),
        q: &mut EventQueue<Ev>,
    ) {
        if let Ptp::PdelayResp { v, .. } = msg {
            let turnaround = stamps.0 - self.gptp.in_flight.get(v)[0];
            let m = self.mcu(at.node);
            m.turnaround_max_ns = m.turnaround_max_ns.max(turnaround);
        }
        let task = Task::Timestamp(Message { at, msg, stamps });
        self.mcu_push(now, at.node, task, q);
    }

    /// A Sync that came in at `t_in` was sent on at `t_out` (on the switch's clock).
    pub(super) fn note_residence(&mut self, node: usize, t_in: f64, t_out: f64) {
        if let Some(m) = self.nodes[node].mcu.as_mut() {
            m.residence_max_ns = m.residence_max_ns.max(t_out - t_in);
        }
    }

    // ---- the CPU ----

    pub(super) fn mcu_push(&mut self, now: u64, node: usize, task: Task, q: &mut EventQueue<Ev>) {
        let limit = self.management(node).queue_limit as usize;
        let m = self.mcu(node);
        if m.is_booting() || (task.needs_room() && m.running.is_some() && m.waiting() >= limit) {
            return self.mcu_drop(now, node, task);
        }
        if let Task::Forward(frame) = &task {
            if !self.cpu_keeps_packet(now, node, frame.bytes) {
                return self.mcu_drop(now, node, task);
            }
        }
        let m = self.mcu(node);
        m.order += 1;
        let (is_ptp, order) = (task.is_ptp(), m.order);
        let queue = if is_ptp { &mut m.ptp } else { &mut m.other };
        queue.push_back(Waiting {
            task,
            since: now,
            order,
        });
        self.mcu_run(now, node, q);
        let m = self.mcu(node);
        let waiting = m.waiting();
        m.queue_max = m.queue_max.max(waiting);
        m.queue_peak = m.queue_peak.max(waiting);
        let id = m.ids.queue;
        self.obs.set(now, id, waiting as f64);
    }

    fn mcu_drop(&mut self, now: u64, node: usize, task: Task) {
        let m = self.mcu(node);
        m.stats[task.kind()].dropped += 1;
        let (id, n, loc) = (m.ids.drops, m.dropped() as f64, m.loc);
        self.obs.set(now, id, n);
        match task {
            Task::Receive(m) => self.gptp.in_flight.release(m.msg),
            Task::Transmit(frame) => {
                let note = Note::ManagementDrop;
                self.log(now, EventKind::Drop, loc, &frame, 0, 0.0, note);
                if let Payload::Ptp { msg, .. } = frame.payload {
                    self.gptp.in_flight.release(msg);
                }
            }
            Task::Forward(frame) => {
                let port = frame.ingress_port.expect("it came in by a front port");
                self.switch_discard(now, port, &frame, Note::ManagementDrop);
            }
            _ => {}
        }
    }

    /// Start the next task if the CPU is free.
    fn mcu_run(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let ptp_first = self.management(node).ptp_first;
        let m = self.mcu(node);
        if m.running.is_some() || m.is_booting() {
            return;
        }
        let Some(Waiting { task, since, .. }) = m.next(ptp_first) else {
            let id = m.ids.busy;
            self.obs.set(now, id, 0.0);
            return;
        };
        let (waited, kind) = (now - since, task.kind());
        let took = self.mcu_task_ns(node, &task);
        let m = self.mcu(node);
        m.stats[kind].wait_ns += waited;
        m.stats[kind].wait_max_ns = m.stats[kind].wait_max_ns.max(waited);
        let end = now + took;
        m.running = Some(Running {
            task,
            start: now,
            end,
        });
        let (busy, queue, n) = (m.ids.busy, m.ids.queue, m.waiting() as f64);
        self.obs.set(now, busy, 1.0);
        self.obs.set(now, queue, n);
        self.mcu_at(end, node, McuEv::TaskDone, q);
    }

    fn mcu_task_ns(&mut self, node: usize, task: &Task) -> u64 {
        let m = self.management(node);
        let parts: [Option<Dist>; 2] = match task {
            Task::Receive(r) if r.msg.is_event() => [Some(m.ptp_receive), Some(m.timestamp_read)],
            Task::Receive(r) if self.steers(r) => [Some(m.ptp_receive), Some(m.servo_update)],
            Task::Receive(_) => [Some(m.ptp_receive), None],
            Task::Transmit(_) => [Some(m.ptp_transmit), None],
            Task::Timestamp(_) => [Some(m.timestamp_read), None],
            Task::Background => [Some(m.background_work), None],
            Task::Table(_) | Task::Restore(_) | Task::Entry(_) => [Some(m.table_write), None],
            Task::Flash => [Some(m.flash_sector_write), None],
            Task::Group { .. } | Task::GroupSend { .. } => {
                [m.multicast.as_ref().map(|c| c.message_work), None]
            }
            Task::Forward(_) => [m.multicast.as_ref().map(|c| c.forward_work), None],
        };
        let rng = &mut self.mcu(node).rng;
        parts.iter().flatten().map(|d| s_to_ns(rng.sample(d))).sum()
    }

    fn steers(&self, m: &Message) -> bool {
        matches!(m.msg, Ptp::FollowUp { .. }) && self.is_from_upstream(m.at)
    }

    fn mcu_task_done(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let m = self.mcu(node);
        let Running { task, start, end } = m.running.take().expect("a running task");
        debug_assert_eq!(end, now);
        let stats = &mut m.stats[task.kind()];
        stats.done += 1;
        stats.busy_ns += now - start;
        match task {
            Task::Receive(m) => {
                self.on_ptp_rx(now, m.at, m.msg, m.stamps, q);
                self.gptp.in_flight.release(m.msg);
            }
            Task::Transmit(frame) => {
                let port = self.routes[frame.route as usize][0];
                self.mcu_leave(now, node, &frame, &[port], q);
            }
            Task::Timestamp(m) => self.on_ptp_egress(now, m.at, m.msg, m.stamps, q),
            Task::Background => {}
            Task::Table(rule) => {
                if let Some((rule, on)) = rule {
                    m.active[rule] = on;
                }
                self.mcu_step(now, node, q);
            }
            Task::Flash => self.mcu_step(now, node, q),
            Task::Restore(mac) => {
                self.restore_multicast_entry(now, node, mac);
                self.mcu_step(now, node, q);
            }
            Task::Entry(mac) => self.cpu_wrote_entry(now, node, mac, q),
            Task::Group { port, msg } => self.cpu_group_message(now, node, (port, msg), q),
            Task::GroupSend { frame, ports } => self.mcu_leave(now, node, &frame, &ports, q),
            Task::Forward(frame) => self.forward_from_cpu(now, node, frame, q),
        }
        self.mcu_run(now, node, q);
    }

    // ---- settings, firmware, boot ----

    /// Go on with the event being done, or begin the next one.
    fn mcu_step(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        loop {
            let m = self.mcu(node);
            let Some(step) = m.steps.pop_front() else {
                self.mcu_dispatch(now, node, WorkDone {});
                let m = self.mcu(node);
                let next = m.jobs.pop_front();
                m.working = next.is_some();
                let Some(event) = next else { return };
                self.mcu_begin(now, node, &event);
                continue;
            };
            let task = match step {
                Step::Table => Task::Table(None),
                Step::Rule(rule, on) => Task::Table(Some((rule, on))),
                Step::Multicast(mac) => Task::Restore(mac),
                Step::Flash => Task::Flash,
                Step::Saved => {
                    m.saved.clone_from(&m.active);
                    continue;
                }
                Step::Forward => {
                    m.forwarding = true;
                    continue;
                }
                Step::Reboot => {
                    self.mcu(node).reboots += 1;
                    let resets = self.management(node).boot_resets_switch;
                    return self.mcu_boot(now, node, resets, q);
                }
            };
            if matches!(task, Task::Flash) && !self.management(node).flash_blocks_cpu {
                let took = self.mcu_task_ns(node, &task);
                return self.mcu_at(now + took, node, McuEv::FlashDone, q);
            }
            return self.mcu_push(now, node, task, q);
        }
    }

    fn mcu_begin(&mut self, now: u64, node: usize, event: &ManagementEvent) {
        if event.kind == ManagementEventKind::FirmwareUpdate {
            self.mcu_dispatch(now, node, UpdateStarted {});
        }
        let tcam = &self.nodes[node].bridge.as_ref().unwrap().tcam;
        let rule = |name: &String| tcam.iter().position(|r| r.name == *name);
        let off = event.disable_rules.iter().filter_map(rule);
        let on = event.enable_rules.iter().filter_map(rule);
        let changes = off.map(|r| (r, false)).chain(on.map(|r| (r, true)));
        let changes = changes.collect();
        self.mcu_work(node, changes, |management, work| {
            handle_event(event, management, work)
        });
    }

    /// The steps of an action of the model.
    fn mcu_work(
        &mut self,
        node: usize,
        changes: Vec<(usize, bool)>,
        action: impl FnOnce(&SwitchManagement, &mut Work),
    ) {
        let mcu = self.nodes[node].mcu.as_ref().expect("a managed switch");
        let mut work = Work {
            steps: Vec::new(),
            changes,
            active: &mcu.active,
            saved: &mcu.saved,
            cleared: self.cleared_multicast_entries(node),
        };
        action(self.management(node), &mut work);
        let steps = work.steps;
        self.mcu(node).steps.extend(steps);
    }

    /// The model's state machine gets an event.
    fn mcu_dispatch<E: SysmlItemCore>(&mut self, now: u64, node: usize, event: E) {
        self.mcu_move(now, node, |machine, now_s, management| {
            machine.dispatch(now_s, &event, management)
        });
    }

    /// Let the state machine move. Returns when its next timed transition is due.
    fn mcu_move(
        &mut self,
        now: u64,
        node: usize,
        step: impl FnOnce(
            &mut Machine<ControllerState>,
            f64,
            &mut SwitchManagement,
        ) -> StepOutcome<ControllerState>,
    ) -> Option<u64> {
        let n = &mut self.nodes[node];
        let management = n.bridge.as_mut().and_then(|b| b.management.as_mut());
        let (Some(management), Some(m)) = (management, n.mcu.as_mut()) else {
            unreachable!("a managed switch");
        };
        let moved = step(&mut m.machine, now as f64 * 1e-9, management);
        if let StepOutcome::Moved(state) = moved {
            self.obs.set(now, m.ids.state, state as usize as f64);
        }
        let due = m.machine.deadline_s(management);
        due.map(|s| s_to_ns(Seconds(s)).max(now + 1))
    }

    /// The CPU starts from reset.
    pub(super) fn mcu_boot(
        &mut self,
        now: u64,
        node: usize,
        resets_switch: bool,
        q: &mut EventQueue<Ev>,
    ) {
        self.mcu_stop(now, node, resets_switch);
        let boot_ns = s_to_ns(self.management(node).boot_time_s);
        self.mcu_at(now + boot_ns, node, McuEv::Booted, q);
    }

    /// Everything the CPU was doing and knew about gPTP is gone. `resets_switch`: what the switch
    /// core has, too.
    pub(super) fn mcu_stop(&mut self, now: u64, node: usize, resets_switch: bool) {
        self.mcu_dispatch(now, node, Restart {});
        let m = self.mcu(node);
        m.epoch += 1;
        m.down_since = Some(now);
        m.steps.clear();
        m.working = false;
        let waiting = m.ptp.drain(..).chain(m.other.drain(..));
        let mut lost: Vec<Task> = waiting.map(|w| w.task).collect();
        if let Some(r) = m.running.take() {
            m.stats[r.task.kind()].busy_ns += now - r.start;
            lost.push(r.task);
        }
        if resets_switch {
            m.forwarding = false;
            m.active.fill(false);
        }
        let (busy, queue) = (m.ids.busy, m.ids.queue);
        self.obs.set(now, busy, 0.0);
        self.obs.set(now, queue, 0.0);
        self.forget_groups(now, node, resets_switch);
        for task in lost {
            self.mcu_drop(now, node, task);
        }
        self.forget_gptp(now, node);
    }

    /// A restarted gPTP stack knows neither its links nor its grandmaster. The switch's hardware
    /// clocks run on at the last rate.
    pub(super) fn forget_gptp(&mut self, now: u64, node: usize) {
        for ix in 0..self.nodes[node].pdelay.len() {
            let pd = &mut self.nodes[node].pdelay[ix];
            pd.outstanding = false;
            pd.lost_run = 0;
            (pd.t1, pd.t4) = (None, None);
            pd.history.clear();
            self.set_as_capable(now, node, ix, |_| false);
        }
        for nd in &mut self.nodes[node].domains {
            (nd.sync_in, nd.fu_in) = (None, None);
            for d in &mut nd.downstream {
                d.pending = None;
            }
            if !nd.is_gm {
                nd.servo.react(now, &Restart {});
                if let Some(ids) = nd.ids {
                    self.obs
                        .set(now, ids.state, nd.servo.state() as usize as f64);
                }
            }
        }
    }

    /// The CPU runs: it writes the saved rules, then goes on with the events that came meanwhile.
    fn mcu_booted(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let due = self.mcu_move(now, node, |machine, now_s, management| {
            machine.advance(now_s, management)
        });
        if let Some(due) = due {
            // The boot time was changed meanwhile.
            return self.mcu_at(due, node, McuEv::Booted, q);
        }
        let m = self.mcu(node);
        if let Some(since) = m.down_since.take() {
            m.down_ns += now - since;
        }
        m.working = true;
        self.note_running(now, node);
        self.mcu_work(node, Vec::new(), |_, work| restore_settings(work));
        self.mcu_step(now, node, q);
        if self.directs_multicast(node) {
            self.cpu_learns_groups(now, node, q);
        }
    }

    // ---- results ----

    /// CPU time per second that gPTP (every message in time, every port asCapable), the
    /// background work and the groups without a place in the multicast table ask of a switch's
    /// controller.
    fn mcu_expected_load(&self, node: usize) -> f64 {
        let m = self.management(node);
        let (rx, tx, ts) = (
            m.ptp_receive.mean,
            m.ptp_transmit.mean,
            m.timestamp_read.mean,
        );
        let mut load = m
            .background_period_s
            .map_or(0.0, |p| m.background_work.mean / p);
        if let Some(control) = &m.multicast {
            load += self.software_forwarding_rate(node) * control.forward_work.mean.0;
        }
        for (n, rt) in self.nodes.iter().enumerate() {
            for pd in &rt.pdelay {
                if self.ports[pd.port].external_ptp_channel {
                    continue;
                }
                let rate = 1e9 / pd.interval_ns as f64;
                if n == node {
                    // Req out and stamped, Resp in with its stamp, Resp_Follow_Up in.
                    load += rate * (tx + ts + (rx + ts) + rx).0;
                }
                if pd.peer == node {
                    // Req in with its stamp, Resp out and stamped, Resp_Follow_Up out.
                    load += rate * ((rx + ts) + tx + ts + tx).0;
                }
            }
        }
        for (d, run) in self.gptp.domains.iter().enumerate() {
            let nd = &self.nodes[node].domains[d];
            let rate = 1e9 / run.sync_interval_ns as f64;
            if nd.upstream.is_some() {
                load += rate * ((rx + ts) + (rx + m.servo_update.mean)).0;
            }
            if nd.upstream.is_some() || nd.is_gm {
                // Sync out and stamped, Follow_Up out, for every port of the tree.
                load += rate * nd.downstream.len() as f64 * (tx + ts + tx).0;
            }
        }
        load
    }

    /// Every managed switch and the load its controller is asked for.
    pub(super) fn management_loads(&self) -> Vec<(usize, f64)> {
        (0..self.nodes.len())
            .filter(|&n| self.nodes[n].mcu.is_some())
            .map(|n| (n, self.mcu_expected_load(n)))
            .collect()
    }

    pub(super) fn management_summaries(&self) -> Vec<ManagementSummary> {
        let end = self.time.end_ns.max(1);
        let share = |ns: u64| ns as f64 / end as f64;
        self.management_loads()
            .into_iter()
            .map(|(n, expected_load)| {
                let node = &self.nodes[n];
                let m = node.mcu.as_ref().unwrap();
                let down_ns = m.down_ns + m.down_since.map_or(0, |t| end.saturating_sub(t));
                ManagementSummary {
                    path: format!("{}.management", node.path),
                    node: node.name.clone(),
                    port: self.management(n).port.clone(),
                    utilization: share(m.busy_ns(end)),
                    expected_load,
                    max_queue: m.queue_max,
                    dropped: m.dropped(),
                    port_utilization_in: share(m.in_busy_ns),
                    port_utilization_out: share(m.out_busy_ns),
                    sync_residence_max_s: m.residence_max_ns * 1e-9,
                    pdelay_turnaround_max_s: m.turnaround_max_ns * 1e-9,
                    reboots: m.reboots,
                    down_s: down_ns as f64 * 1e-9,
                    tasks: (m.stats.iter().zip(KINDS))
                        .filter(|(k, _)| k.done + k.dropped > 0)
                        .map(|(k, kind)| ManagementTaskSummary {
                            kind: kind.into(),
                            done: k.done,
                            dropped: k.dropped,
                            cpu_s: k.busy_ns as f64 * 1e-9,
                            wait_mean_s: k.wait_ns as f64 / k.done.max(1) as f64 * 1e-9,
                            wait_max_s: k.wait_max_ns as f64 * 1e-9,
                        })
                        .collect(),
                    multicast: m.groups.as_ref().map(GroupList::summary),
                }
            })
            .collect()
    }
}

/// What a run's controllers did that its reader should know.
pub(super) fn warnings(summaries: &[ManagementSummary]) -> Vec<String> {
    let mut out = Vec::new();
    for m in summaries {
        if m.dropped > 0 {
            out.push(format!(
                "{}: the controller lost {} tasks or messages (highest queue {}, CPU busy {:.0} %)",
                m.path,
                m.dropped,
                m.max_queue,
                m.utilization * 100.0
            ));
        }
        out.extend(m.multicast.iter().flat_map(|c| c.warnings(&m.path)));
        for (what, s) in [
            ("Sync residence time", m.sync_residence_max_s),
            ("Pdelay turnaround time", m.pdelay_turnaround_max_s),
        ] {
            if s > ANNEX_B_LIMIT_S {
                out.push(format!(
                    "{}: {what} up to {:.1} ms, above the 10 ms of IEEE 802.1AS Annex B",
                    m.path,
                    s * 1e3
                ));
            }
        }
    }
    out
}

/// The CPU load each managed switch of `spec` is asked for: (node index, load). A load of 1 is all
/// its time.
pub fn management_loads(spec: &NetSpec) -> Result<Vec<(usize, f64)>, String> {
    let managed = |n: &NodeSpec| n.bridge.as_ref().is_some_and(|b| b.management.is_some());
    if !spec.nodes.iter().any(managed) {
        return Ok(Vec::new());
    }
    Ok(NetSim::new(spec.clone())?.management_loads())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{ms, reference::EcuPart, Bridge, Network};

    /// Messages that a reboot or a full queue throws away give their values back.
    #[test]
    fn lost_messages_leave_nothing_behind() {
        let mut net = Network::new("lab");
        let event = |i: u32| ManagementEvent {
            name: format!("r{i}"),
            kind: ManagementEventKind::Reboot,
            at_s: Seconds(i as f64 * 0.013),
            ..ManagementEvent::default()
        };
        let slow = Dist {
            mean: ms(1.0),
            ..Dist::default()
        };
        let management = Some(SwitchManagement {
            ptp_receive: slow,
            ptp_transmit: slow,
            queue_limit: 4,
            boot_time_s: ms(2.0),
            events: (1..700).map(event).collect(),
            ..SwitchManagement::default()
        });
        net.add_node(
            "sw",
            Bridge {
                management,
                ..Bridge::with_ports(3)
            },
        );
        for (name, port) in [("a", "p1"), ("b", "p2"), ("c", "p3")] {
            net.add_node(name, EcuPart::default());
            net.connect(name, (name, "eth"), ("sw", port));
        }
        net.gptp.grandmaster = Some("a".into());
        net.gptp.profile.log_sync_interval = -7;
        net.gptp.profile.log_pdelay_req_interval = -5;
        net.sim.duration_s = Seconds(10.0);
        let mut sim = NetSim::new(net.to_spec().unwrap()).unwrap();
        let s = sim.run();
        assert_eq!(s.management[0].reboots, 699);
        assert!(s.management[0].dropped > 1000);
        let (places, free) = sim.gptp.in_flight.places();
        assert!(places < 40, "{places}");
        let distinct: BTreeSet<_> = free.iter().collect();
        assert_eq!(distinct.len(), free.len(), "given back twice");
    }
}
