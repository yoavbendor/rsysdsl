//! The CPU and RAM of a station ([`crate::net::Processor`]).
//!
//! Three kinds of work share its cores: an Ethernet frame that came in is taken in, a run of a
//! pipeline works on its input, an Ethernet frame is built for the NIC. Each waits until a core
//! is free. Receiving and sending go first and interrupt a run, as an interrupt does; so does a
//! run of a higher priority. What was interrupted goes on later where it stopped.
//!
//! Four things take RAM, and what finds no room is lost:
//!
//! - a received Ethernet frame, until the stream's frame it belongs to is complete and used;
//! - the latest input of a periodic pipeline, until a newer one replaces it;
//! - a run of a pipeline: its working memory, and the input that triggered it;
//! - a frame to send, from its release until its last Ethernet frame has left the NIC.

use std::cmp::Reverse;

use super::*;
use crate::net::{Bytes, Processor, Workload};

/// Before every pipeline.
const NETWORK: u16 = 256;

type FrameKey = (u32, u32);

pub(super) enum Task {
    Receive {
        port: u32,
        frame: Frame,
    },
    /// `delay_ns`: the rest of the send path (`stack.txProcessing`), which is no CPU time.
    Send {
        port: u32,
        frame: Frame,
        delay_ns: u64,
    },
    Run(Run),
}

/// One run of a pipeline.
pub(super) struct Run {
    pipeline: u32,
    origin_ns: u64,
    since: u64,
    held_b: u64,
}

const KINDS: [&str; 3] = ["receive", "send", "pipeline"];
/// What can find no room in the RAM.
const LOST: [&str; 4] = [
    "received Ethernet frames",
    "inputs of pipelines",
    "runs of pipelines",
    "frames to send",
];

#[derive(Clone, Copy)]
enum Lost {
    Received,
    Input,
    Run,
    Output,
}

impl Task {
    fn kind(&self) -> usize {
        match self {
            Task::Receive { .. } => 0,
            Task::Send { .. } => 1,
            Task::Run(_) => 2,
        }
    }
}

struct Job {
    task: Task,
    rank: u16,
    /// Its place among the jobs of its rank.
    order: u64,
    since: u64,
    started: bool,
    left_ns: u64,
}

struct Running {
    job: Job,
    token: u32,
    start: u64,
}

#[derive(Default, Clone, Copy)]
struct KindStats {
    done: u64,
    busy_ns: u64,
    wait_ns: u64,
    wait_max_ns: u64,
}

struct Ids {
    busy: StateId,
    queue: StateId,
    memory: StateId,
    lost: StateId,
}

pub(super) struct CpuRt {
    rng: Rng,
    ids: Ids,
    cores: Vec<Option<Running>>,
    ready: BTreeMap<(Reverse<u16>, u64), Job>,
    order: u64,
    token: u32,
    used_b: u64,
    /// Received Ethernet frames by the stream's frame that they are part of.
    parts: HashMap<FrameKey, u64>,
    /// What is still to leave of each frame to send.
    outgoing: HashMap<FrameKey, u64>,
    /// What is on the wire of each port.
    on_wire: BTreeMap<usize, (FrameKey, u64)>,
    stats: [KindStats; 3],
    interrupted: u64,
    queue_max: usize,
    used_max_b: u64,
    lost: [u64; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessorTaskSummary {
    /// `receive`, `send` or `pipeline`.
    pub kind: String,
    pub done: u64,
    pub cpu_s: f64,
    pub wait_mean_s: f64,
    pub wait_max_s: f64,
}

/// What a station's CPU and RAM did over the whole run.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessorSummary {
    pub path: String,
    pub node: String,
    pub cores: usize,
    /// Part of the run the cores worked, all together.
    pub utilization: f64,
    /// The CPU time per second and core that the streams and pipelines ask for; from 1 on it
    /// cannot keep up.
    pub expected_load: f64,
    pub max_queue: usize,
    /// How often a run was interrupted.
    pub interrupted: u64,
    pub memory_b: u64,
    pub max_memory_b: u64,
    /// What found no room in the RAM.
    pub lost_received: u64,
    pub lost_inputs: u64,
    pub lost_runs: u64,
    pub lost_outputs: u64,
    pub tasks: Vec<ProcessorTaskSummary>,
}

pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    for n in &spec.nodes {
        let Some(p) = &n.processor else {
            continue;
        };
        let path = format!("{}.{}.processor", spec.system, n.name);
        if n.cores == Some(0) {
            return Err(format!("{path}: `cores` must be at least 1"));
        }
        if !(p.memory_b >= Bytes(1.0) && p.memory_b.is_finite()) {
            return Err(format!("{path}: `memory` must be at least 1 B"));
        }
        let positive = |r: Option<BitsPerSecond>| r.is_none_or(|r| r.0 > 0.0 && r.is_finite());
        if !positive(p.copy_rate_bps) {
            return Err(format!("{path}: `copyRate` must be above 0"));
        }
        for (i, w) in p.workloads.iter().enumerate() {
            let path = format!("{path}.{}", w.name);
            let mut pipelines = spec.pipelines.iter();
            if !pipelines.any(|p| p.name == w.name && p.ecu == n.name) {
                return Err(format!(
                    "{path}: there is no pipeline `{}` on `{}`",
                    w.name, n.name
                ));
            }
            if p.workloads[..i].iter().any(|other| other.name == w.name) {
                return Err(format!("{path}: the pipeline has two workloads"));
            }
            if !(w.memory_b >= Bytes(0.0) && w.memory_b.is_finite()) {
                return Err(format!("{path}: `memory` cannot be negative"));
            }
            if !positive(w.input_rate_bps) {
                return Err(format!("{path}: `inputRate` must be above 0"));
            }
        }
    }
    Ok(())
}

/// Time to go through `bytes` at `rate`, if there is one.
fn copy_s(bytes: f64, rate: Option<BitsPerSecond>) -> Seconds {
    Seconds(rate.map_or(0.0, |rate| bytes * 8.0 / rate.0))
}

/// The mean CPU time (s) of one Ethernet frame of `bytes` that costs `work`.
fn frame_s(p: &Processor, work: &Dist, bytes: f64) -> f64 {
    (work.mean + copy_s(bytes, p.copy_rate_bps)).0
}

impl CpuRt {
    pub(super) fn new(cores: Option<u32>, path: &str, seed: u64, obs: &mut Observer) -> Self {
        let path = format!("{path}.processor");
        let cores = cores.unwrap_or(1) as usize;
        Self {
            rng: Rng::for_path(seed, &path),
            ids: Ids {
                busy: obs.num(format!("{path}.busyCores"), "1", 0.0),
                queue: obs.num(format!("{path}.queue"), "1", 0.0),
                memory: obs.num(format!("{path}.memoryUsed"), "B", 0.0),
                lost: obs.num(format!("{path}.lost"), "1", 0.0),
            },
            cores: (0..cores).map(|_| None).collect(),
            ready: BTreeMap::new(),
            order: 0,
            token: 0,
            used_b: 0,
            parts: HashMap::new(),
            outgoing: HashMap::new(),
            on_wire: BTreeMap::new(),
            stats: Default::default(),
            interrupted: 0,
            queue_max: 0,
            used_max_b: 0,
            lost: [0; 4],
        }
    }

    fn show(&mut self, now: u64, obs: &mut Observer) {
        let busy = self.cores.iter().flatten().count();
        obs.set(now, self.ids.busy, busy as f64);
        obs.set(now, self.ids.queue, self.ready.len() as f64);
        self.queue_max = self.queue_max.max(self.ready.len());
    }

    fn take(&mut self, now: u64, bytes: u64, obs: &mut Observer) {
        self.used_b += bytes;
        self.used_max_b = self.used_max_b.max(self.used_b);
        obs.set(now, self.ids.memory, self.used_b as f64);
    }

    fn free(&mut self, now: u64, bytes: u64, obs: &mut Observer) {
        self.used_b -= bytes;
        obs.set(now, self.ids.memory, self.used_b as f64);
    }

    /// Start the jobs that may, each on a free core or in place of a lower one.
    /// `(core, token, end)` of each.
    fn dispatch(&mut self, now: u64) -> Vec<(u32, u32, u64)> {
        let mut started = Vec::new();
        while let Some(core) = self.core_for_next() {
            let (_, mut job) = self.ready.pop_first().expect("a job that waits");
            if let Some(lower) = self.cores[core].take() {
                self.interrupt(now, lower);
            }
            if !job.started {
                job.started = true;
                let wait = now - job.since;
                let k = &mut self.stats[job.task.kind()];
                k.wait_ns += wait;
                k.wait_max_ns = k.wait_max_ns.max(wait);
            }
            self.token += 1;
            started.push((core as u32, self.token, now + job.left_ns));
            self.cores[core] = Some(Running {
                job,
                token: self.token,
                start: now,
            });
        }
        started
    }

    /// Where the first job that waits can run now: a free core, or the one that does the lowest
    /// work, the latest of several.
    fn core_for_next(&self) -> Option<usize> {
        let (&(Reverse(rank), _), _) = self.ready.first_key_value()?;
        if let Some(free) = self.cores.iter().position(|c| c.is_none()) {
            return Some(free);
        }
        let running = self.cores.iter().flatten().enumerate();
        let (core, lowest) = running.min_by_key(|(_, r)| (r.job.rank, Reverse(r.job.order)))?;
        (lowest.job.rank < rank).then_some(core)
    }

    fn interrupt(&mut self, now: u64, r: Running) {
        let mut job = r.job;
        let ran = now - r.start;
        self.stats[job.task.kind()].busy_ns += ran;
        job.left_ns -= ran;
        // What comes in the same instant was as early.
        self.interrupted += u64::from(ran > 0);
        self.ready.insert((Reverse(job.rank), job.order), job);
    }

    /// The task that `core` has done, unless it was interrupted or thrown away meanwhile.
    fn finish(&mut self, now: u64, core: usize, token: u32) -> Option<Task> {
        let r = self.cores[core].take_if(|r| r.token == token)?;
        let k = &mut self.stats[r.job.task.kind()];
        k.done += 1;
        k.busy_ns += now - r.start;
        Some(r.job.task)
    }

    /// Everything it had to do, in the order it came; it has nothing in its RAM then.
    fn reset(&mut self, now: u64) -> Vec<Task> {
        for r in self.cores.iter().flatten() {
            self.stats[r.job.task.kind()].busy_ns += now - r.start;
        }
        let running = self.cores.iter_mut().filter_map(Option::take);
        let mut jobs: Vec<Job> = running.map(|r| r.job).collect();
        jobs.extend(std::mem::take(&mut self.ready).into_values());
        jobs.sort_by_key(|j| j.order);
        self.parts.clear();
        self.outgoing.clear();
        self.on_wire.clear();
        self.used_b = 0;
        jobs.into_iter().map(|j| j.task).collect()
    }

    fn warnings(&self, path: &str) -> impl Iterator<Item = String> + use<'_> {
        let path = path.to_string();
        let lost = self.lost.iter().zip(LOST).filter(|(n, _)| **n > 0);
        lost.map(move |(n, what)| format!("{path}: no room in the RAM for {n} {what}"))
    }
}

impl NetSim {
    fn cpu(&mut self, node: usize) -> Option<(&mut CpuRt, &mut Observer)> {
        let cpu = self.nodes[node].cpu.as_deref_mut()?;
        Some((cpu, &mut self.obs))
    }

    fn processor(&self, node: usize) -> &Processor {
        let p = self.spec.nodes[node].processor.as_ref();
        p.expect("a station with a processor")
    }

    /// Room for `bytes`, or one more loss.
    fn has_room(&mut self, now: u64, node: usize, bytes: u64, what: Lost) -> bool {
        let cap = self.processor(node).memory_b.0 as u64;
        let Some((cpu, obs)) = self.cpu(node) else {
            return true;
        };
        if cpu.used_b + bytes <= cap {
            return true;
        }
        cpu.lost[what as usize] += 1;
        obs.add(now, cpu.ids.lost, 1.0);
        false
    }

    fn submit(
        &mut self,
        now: u64,
        node: usize,
        (task, rank, work): (Task, u16, Seconds),
        q: &mut EventQueue<Ev>,
    ) {
        let Some((cpu, _)) = self.cpu(node) else {
            return;
        };
        cpu.order += 1;
        let order = cpu.order;
        let job = Job {
            task,
            rank,
            order,
            since: now,
            started: false,
            left_ns: s_to_ns(work),
        };
        cpu.ready.insert((Reverse(rank), order), job);
        self.dispatch(now, node, q);
    }

    fn dispatch(&mut self, now: u64, node: usize, q: &mut EventQueue<Ev>) {
        let Some((cpu, obs)) = self.cpu(node) else {
            return;
        };
        for (core, token, end) in cpu.dispatch(now) {
            let node = node as u32;
            q.schedule(SimTimeNs(end), Ev::Cpu { node, core, token });
        }
        cpu.show(now, obs);
    }

    pub(super) fn on_cpu(
        &mut self,
        now: u64,
        node: usize,
        core: usize,
        token: u32,
        q: &mut EventQueue<Ev>,
    ) {
        let Some(task) = self.cpu(node).and_then(|(c, _)| c.finish(now, core, token)) else {
            return;
        };
        match task {
            Task::Receive { port, frame } => self.frame_taken_in(now, port as usize, frame, q),
            Task::Send {
                port,
                frame,
                delay_ns,
            } => self.enqueue_after(now, delay_ns, port as usize, frame, q),
            Task::Run(run) => {
                if let Some((cpu, obs)) = self.cpu(node) {
                    cpu.free(now, run.held_b, obs);
                }
                let took = now - run.since;
                self.on_pipeline_complete(now, run.pipeline, run.origin_ns, took, q);
            }
        }
        self.dispatch(now, node, q);
    }

    // ---- receiving ----

    /// An Ethernet frame for this station came in. False if the station has no processor, and
    /// the frame is with its application at once.
    pub(super) fn cpu_receives(
        &mut self,
        now: u64,
        port: usize,
        frame: &Frame,
        q: &mut EventQueue<Ev>,
    ) -> bool {
        let node = self.ports[port].node;
        if self.nodes[node].cpu.is_none() {
            return false;
        }
        let bytes = u64::from(frame.bytes);
        if !self.has_room(now, node, bytes, Lost::Received) {
            self.refuse_at_stack(now, node, frame, Note::MemoryFull);
            return true;
        }
        if let Some((cpu, obs)) = self.cpu(node) {
            cpu.take(now, bytes, obs);
        }
        let work = self.frame_work(node, frame, |p| p.receive_work);
        let (port, frame) = (port as u32, frame.clone());
        self.submit(now, node, (Task::Receive { port, frame }, NETWORK, work), q);
        true
    }

    /// The CPU time to receive or to send `frame`.
    fn frame_work(
        &mut self,
        node: usize,
        frame: &Frame,
        work: impl Fn(&Processor) -> Dist,
    ) -> Seconds {
        let p = self.processor(node);
        let copy = copy_s(f64::from(frame.bytes), p.copy_rate_bps);
        let work = work(p);
        let drawn = self.cpu(node).map(|(cpu, _)| cpu.rng.sample(&work));
        drawn.unwrap_or_default() + copy
    }

    fn frame_taken_in(&mut self, now: u64, port: usize, frame: Frame, q: &mut EventQueue<Ev>) {
        let node = self.ports[port].node;
        let bytes = u64::from(frame.bytes);
        let key = match frame.payload {
            Payload::Data { stream, frame, .. } => Some((stream, frame)),
            _ => None,
        };
        // Its stream's frame may have been lost while it waited.
        let wanted = |(s, k): &FrameKey| self.streams[*s as usize].frames.contains_key(k);
        let key = key.filter(wanted);
        let Some((cpu, obs)) = self.cpu(node) else {
            return;
        };
        match key {
            Some(key) => *cpu.parts.entry(key).or_default() += bytes,
            None => cpu.free(now, bytes, obs),
        }
        self.application_gets(now, port, frame, q);
    }

    /// The frame `key` of a stream is complete and used, or lost: its listener forgets its parts.
    pub(super) fn forget_parts(&mut self, now: u64, si: usize, k: u32) {
        let listener = self.streams[si].listener;
        if let Some((cpu, obs)) = self.cpu(listener) {
            if let Some(bytes) = cpu.parts.remove(&(si as u32, k)) {
                cpu.free(now, bytes, obs);
            }
        }
    }

    // ---- pipelines ----

    /// Room for the input that a periodic pipeline keeps, in place of the one before.
    pub(super) fn keeps_input(&mut self, now: u64, node: usize, old: u64, new: u64) -> bool {
        if self.nodes[node].cpu.is_none() {
            return true;
        }
        if !self.has_room(now, node, new.saturating_sub(old), Lost::Input) {
            return false;
        }
        if let Some((cpu, obs)) = self.cpu(node) {
            cpu.free(now, old, obs);
            cpu.take(now, new, obs);
        }
        true
    }

    fn workload(&self, node: usize, pipeline: usize) -> Workload {
        let name = &self.spec.pipelines[pipeline].name;
        let mut loads = self.processor(node).workloads.iter();
        loads.find(|w| w.name == *name).cloned().unwrap_or_default()
    }

    /// The pipeline takes on a run on `input_b` bytes, `held_b` of which are not in the RAM yet.
    /// False if there is no room for it.
    pub(super) fn cpu_runs(
        &mut self,
        now: u64,
        (node, pipeline): (usize, usize),
        origin_ns: u64,
        (input_b, held_b): (u64, u64),
        q: &mut EventQueue<Ev>,
    ) -> bool {
        let w = self.workload(node, pipeline);
        let held_b = held_b + w.memory_b.0 as u64;
        if !self.has_room(now, node, held_b, Lost::Run) {
            return false;
        }
        let work = self.spec.pipelines[pipeline].processing_delay;
        let Some((cpu, obs)) = self.cpu(node) else {
            return false;
        };
        cpu.take(now, held_b, obs);
        let work = cpu.rng.sample(&work) + copy_s(input_b as f64, w.input_rate_bps);
        let run = Task::Run(Run {
            pipeline: pipeline as u32,
            origin_ns,
            since: now,
            held_b,
        });
        self.submit(now, node, (run, u16::from(w.priority), work), q);
        true
    }

    // ---- sending ----

    /// Room for frame `k` of stream `si`, which its talker is about to send.
    pub(super) fn holds_output(&mut self, now: u64, si: usize, k: u32, wire_b: u64) -> bool {
        let talker = self.streams[si].talker;
        if self.nodes[talker].cpu.is_none() {
            return true;
        }
        let bytes = wire_b * self.first_ports(si).1.len() as u64;
        if !self.has_room(now, talker, bytes, Lost::Output) {
            return false;
        }
        if let Some((cpu, obs)) = self.cpu(talker) {
            cpu.take(now, bytes, obs);
            cpu.outgoing.insert((si as u32, k), bytes);
        }
        true
    }

    /// An Ethernet frame for the NIC, after `delay_ns`: at once, or when the CPU has built it.
    pub(super) fn send_from(
        &mut self,
        now: u64,
        port: usize,
        frame: Frame,
        delay_ns: u64,
        q: &mut EventQueue<Ev>,
    ) {
        let node = self.ports[port].node;
        if self.nodes[node].cpu.is_none() {
            return self.enqueue_after(now, delay_ns, port, frame, q);
        }
        let work = self.frame_work(node, &frame, |p| p.send_work);
        let port = port as u32;
        let task = Task::Send {
            port,
            frame,
            delay_ns,
        };
        self.submit(now, node, (task, NETWORK, work), q);
    }

    /// A frame starts on the wire of `port`; its bytes are free when it is over.
    pub(super) fn cpu_transmits(&mut self, port: usize, frame: &Frame) {
        let Payload::Data {
            stream, frame: k, ..
        } = frame.payload
        else {
            return;
        };
        if let Some((cpu, _)) = self.cpu(self.ports[port].node) {
            let bytes = u64::from(frame.bytes);
            cpu.on_wire.insert(port, ((stream, k), bytes));
        }
    }

    pub(super) fn cpu_transmitted(&mut self, now: u64, port: usize) {
        if let Some((cpu, obs)) = self.cpu(self.ports[port].node) {
            if let Some((key, bytes)) = cpu.on_wire.remove(&port) {
                cpu.sent(now, key, bytes, obs);
            }
        }
    }

    /// A frame that waited at `port`, or came to it, was dropped.
    pub(super) fn cpu_dropped(&mut self, now: u64, port: usize, frame: &Frame) {
        if let (
            Payload::Data {
                stream, frame: k, ..
            },
            Some((cpu, obs)),
        ) = (frame.payload, self.cpu(self.ports[port].node))
        {
            cpu.sent(now, (stream, k), u64::from(frame.bytes), obs);
        }
    }

    // ---- power ----

    /// The station lost its power: all that the CPU had to do and all that the RAM held is gone.
    pub(super) fn cpu_stop(&mut self, now: u64, node: usize) {
        let Some((cpu, obs)) = self.cpu(node) else {
            return;
        };
        let tasks = cpu.reset(now);
        cpu.free(now, 0, obs);
        cpu.show(now, obs);
        for task in tasks {
            match task {
                Task::Receive { frame, .. } => {
                    self.refuse_at_stack(now, node, &frame, Note::NodeNotRunning);
                }
                Task::Send { port, frame, .. } => {
                    let (port, why) = (port as usize, Note::NodeNotRunning);
                    let at = self.nodes[node].loc_stack;
                    self.log(now, EventKind::Drop, at, &frame, 0, 0.0, why);
                    self.mark_lost(now, &frame, port);
                }
                Task::Run(run) => self.pipelines.give_up(now, run.pipeline, &mut self.obs),
            }
        }
        self.pipelines.forget_inputs(node);
    }

    // ---- results ----

    /// How often a second stream `si` sends a frame. `depth`: pipelines still to look through.
    fn frames_per_s(&self, si: usize, depth: usize) -> f64 {
        let s = &self.streams[si];
        if !s.pipeline_triggered {
            return 1e9 / s.period_local_ns;
        }
        let of = |p: &&PipelineSpec| p.emits.contains(&s.name);
        let pipelines = self.spec.pipelines.iter().filter(of);
        pipelines.map(|p| self.runs_per_s(p, depth)).sum()
    }

    fn runs_per_s(&self, p: &PipelineSpec, depth: usize) -> f64 {
        let Some(depth) = depth.checked_sub(1) else {
            return 0.0;
        };
        let inputs = match &p.trigger {
            PipelineTrigger::Periodic { fps, .. } => fps.0,
            PipelineTrigger::MipiChannel { channel } => {
                let mut channels = self.spec.mipi_channels.iter();
                let channel = channels.find(|c| c.name == *channel);
                channel.map_or(0.0, |c| c.frame_rate_hz.0)
            }
            PipelineTrigger::EthStream { stream } => {
                let si = self.streams.iter().position(|s| s.name == *stream);
                si.map_or(0.0, |si| self.frames_per_s(si, depth))
            }
        };
        inputs / f64::from(p.decimation)
    }

    /// The mean size of what a run of `p` works on.
    fn input_b(&self, p: &PipelineSpec) -> f64 {
        let stream = |name: &String| {
            let s = self.spec.streams.iter().find(|s| s.name == *name);
            s.map_or(0.0, |s| s.traffic.mean_bytes_per_frame().0)
        };
        let channel = |name: &String| {
            let c = self.spec.mipi_channels.iter().find(|c| c.name == *name);
            c.map_or(0.0, |c| c.bytes_per_frame.0)
        };
        match &p.trigger {
            PipelineTrigger::MipiChannel { channel: c } => channel(c),
            PipelineTrigger::EthStream { stream: s } => stream(s),
            PipelineTrigger::Periodic { inputs, .. } => (inputs.iter())
                .map(|i| match i {
                    PipelineInput::MipiChannel { channel: c } => channel(c),
                    PipelineInput::EthStream { stream: s } => stream(s),
                })
                .sum(),
        }
    }

    /// The CPU time per second and core that the model asks of `node`.
    fn expected_cpu_load(&self, node: usize) -> f64 {
        let p = self.processor(node);
        let depth = self.spec.pipelines.len() + 1;
        let mut load = 0.0;
        for (si, s) in self.streams.iter().enumerate() {
            let traffic = &self.spec.streams[s.spec_ix].traffic;
            if self.spec.streams[s.spec_ix].discovery.is_some() {
                continue;
            }
            let frames = s.plan.wire_frames(s.ip, s.mtu, s.vlan) as f64;
            let each_b = s.plan.wire_b as f64 / frames;
            let share = traffic.mean_bytes_per_frame() / traffic.bytes_per_frame;
            let per_s = self.frames_per_s(si, depth) * frames * share;
            if s.listener == node {
                load += per_s * frame_s(p, &p.receive_work, each_b);
            }
            let sends = s.mcast.is_none_or(|(_, first)| first);
            if s.talker == node && sends {
                let ports = self.first_ports(si).1.len() as f64;
                load += per_s * ports * frame_s(p, &p.send_work, each_b);
            }
        }
        for (i, run) in self.spec.pipelines.iter().enumerate() {
            if run.ecu == self.nodes[node].name {
                let input = copy_s(self.input_b(run), self.workload(node, i).input_rate_bps);
                load += self.runs_per_s(run, depth) * (run.processing_delay.mean + input).0;
            }
        }
        load / f64::from(self.spec.nodes[node].cores.unwrap_or(1))
    }

    fn processor_loads(&self) -> Vec<(usize, f64)> {
        (0..self.nodes.len())
            .filter(|&n| self.nodes[n].cpu.is_some())
            .map(|n| (n, self.expected_cpu_load(n)))
            .collect()
    }

    pub(super) fn processor_summaries(&self) -> Vec<ProcessorSummary> {
        let end = self.time.end_ns.max(1);
        let loads = self.processor_loads().into_iter();
        loads
            .filter_map(|(n, expected_load)| {
                let cpu = self.nodes[n].cpu.as_deref()?;
                Some(ProcessorSummary {
                    path: format!("{}.processor", self.nodes[n].path),
                    node: self.nodes[n].name.clone(),
                    memory_b: self.processor(n).memory_b.0 as u64,
                    expected_load,
                    ..cpu.summary(end)
                })
            })
            .collect()
    }

    pub(super) fn processor_warnings(&self) -> Vec<String> {
        let nodes = self.nodes.iter();
        nodes
            .filter_map(|n| Some((n.cpu.as_deref()?, format!("{}.processor", n.path))))
            .flat_map(|(cpu, path)| cpu.warnings(&path))
            .collect()
    }
}

impl CpuRt {
    fn sent(&mut self, now: u64, key: FrameKey, bytes: u64, obs: &mut Observer) {
        let Some(left) = self.outgoing.get_mut(&key) else {
            return;
        };
        let bytes = bytes.min(*left);
        *left -= bytes;
        if *left == 0 {
            self.outgoing.remove(&key);
        }
        self.free(now, bytes, obs);
    }

    fn summary(&self, end: u64) -> ProcessorSummary {
        let running = self.cores.iter().flatten().map(|r| end - r.start);
        let busy = self.stats.iter().map(|k| k.busy_ns).chain(running);
        let [lost_received, lost_inputs, lost_runs, lost_outputs] = self.lost;
        ProcessorSummary {
            path: String::new(),
            node: String::new(),
            cores: self.cores.len(),
            utilization: busy.sum::<u64>() as f64 / (end * self.cores.len() as u64) as f64,
            expected_load: 0.0,
            max_queue: self.queue_max,
            interrupted: self.interrupted,
            memory_b: 0,
            max_memory_b: self.used_max_b,
            lost_received,
            lost_inputs,
            lost_runs,
            lost_outputs,
            tasks: (self.stats.iter().zip(KINDS))
                .filter(|(k, _)| k.done > 0)
                .map(|(k, kind)| ProcessorTaskSummary {
                    kind: kind.into(),
                    done: k.done,
                    cpu_s: k.busy_ns as f64 * 1e-9,
                    wait_mean_s: k.wait_ns as f64 / k.done as f64 * 1e-9,
                    wait_max_s: k.wait_max_ns as f64 * 1e-9,
                })
                .collect(),
        }
    }
}

/// The expected load of the stations that have a processor, by node index.
pub fn processor_loads(spec: &NetSpec) -> Result<Vec<(usize, f64)>, String> {
    if spec.nodes.iter().all(|n| n.processor.is_none()) {
        return Ok(Vec::new());
    }
    Ok(NetSim::new(spec.clone())?.processor_loads())
}
