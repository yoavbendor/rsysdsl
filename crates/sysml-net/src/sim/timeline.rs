//! How far the run is, and what is still to come.

use super::*;

pub(super) struct Timeline {
    /// What is still to come; `None` until the run starts.
    queue: Option<EventQueue<Ev>>,
    /// What was added before the run started.
    early: Vec<(u64, Ev)>,
    /// The same, for what comes from outside the simulation.
    early_from_outside: Vec<(u64, Ev)>,
    /// True time the run has reached.
    pub(super) now_ns: u64,
    pub(super) end_ns: u64,
    /// Time between two samples of the clocks.
    pub(super) sample_ns: u64,
    pub(super) events_handled: u64,
}

impl Timeline {
    pub(super) fn new(sim: &SimSpec) -> Self {
        Self {
            queue: None,
            early: Vec::new(),
            early_from_outside: Vec::new(),
            now_ns: 0,
            end_ns: s_to_ns(sim.duration_s),
            sample_ns: s_to_ns(sim.trace_sample_interval_s).max(1_000),
            events_handled: 0,
        }
    }

    pub(super) fn started(&self) -> bool {
        self.queue.is_some()
    }

    /// Take the queue, to handle or change events together with the rest of the simulator.
    /// Give it back with [`Timeline::resume`].
    pub(super) fn suspend(&mut self) -> Option<EventQueue<Ev>> {
        self.queue.take()
    }

    pub(super) fn resume(&mut self, queue: EventQueue<Ev>) {
        self.queue = Some(queue);
    }

    /// Let `ev` happen at `at_ns`, or now if that has passed.
    pub(super) fn add(&mut self, at_ns: u64, ev: Ev) {
        match &mut self.queue {
            Some(q) => q.schedule(SimTimeNs(at_ns.max(self.now_ns)), ev),
            None => self.early.push((at_ns, ev)),
        }
    }

    /// Let `ev`, which comes from outside, happen at `at_ns`: before what the simulation itself
    /// does at that time.
    pub(super) fn add_outside(&mut self, at_ns: u64, ev: Ev) {
        match &mut self.queue {
            Some(q) => q.schedule_from_outside(SimTimeNs(at_ns.max(self.now_ns)), ev),
            None => self.early_from_outside.push((at_ns, ev)),
        }
    }

    /// Schedule what was added before the run started.
    pub(super) fn schedule_early(&mut self, q: &mut EventQueue<Ev>) {
        for (at_ns, ev) in self.early.drain(..) {
            q.schedule(SimTimeNs(at_ns), ev);
        }
        for (at_ns, ev) in self.early_from_outside.drain(..) {
            q.schedule_from_outside(SimTimeNs(at_ns), ev);
        }
    }
}
