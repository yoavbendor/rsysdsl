//! Pure-Rust, zero-dependency, nanosecond-resolution Discrete-Event Simulation (DES) kernel.
//!
//! Complements the fixed-step ODE runner (`crate::Scenario`) and the explicit-state
//! model checker (`crate::bfs`) for timed packet networks, IEEE 802.1AS (gPTP) clock
//! synchronization, switch egress queuing, and event-driven protocols.
//!
//! All timestamps are exact integer nanoseconds (`SimTimeNs(u64)`) to avoid `f64` drift
//! across multi-scale runs (nanosecond packet serialization over tens of seconds of servo
//! convergence). Produces the exact same [`RunResult`] / [`RequirementResult`] / `VerificationReport`
//! contract as [`crate::run`], so `rsysdsl verify` and `rsysdsl trace-matrix` work unchanged.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use sysml_ir::Verdict;

use crate::monitor::MonitorState;
use crate::{EventKind, Monitor, RequirementResult, RunResult, Sampling, Trace, TraceEvent};

/// Exact monotonic simulation timestamp in integer nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SimTimeNs(pub u64);

impl SimTimeNs {
    pub const ZERO: Self = Self(0);

    #[inline]
    pub const fn from_ms(ms: u64) -> Self {
        Self(ms * 1_000_000)
    }

    #[inline]
    pub const fn from_s(s: u64) -> Self {
        Self(s * 1_000_000_000)
    }

    #[inline]
    pub fn as_ns(self) -> u64 {
        self.0
    }

    #[inline]
    pub fn as_s(self) -> f64 {
        self.0 as f64 * 1e-9
    }

    #[inline]
    pub const fn saturating_add_ns(self, delta_ns: u64) -> Self {
        Self(self.0.saturating_add(delta_ns))
    }
}

impl fmt::Display for SimTimeNs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ns", self.0)
    }
}

/// The number of the first event of [`EventQueue::schedule`]: those of
/// [`EventQueue::schedule_from_outside`] are below it.
const FIRST_OWN_SEQ: u64 = 1 << 63;

/// Deterministic min-heap event queue ordered by `(SimTimeNs, fifo_seq)`.
pub struct EventQueue<E> {
    /// Time, number and place in `events`. The events stay where they are while this is sorted:
    /// one can hold a whole frame.
    heap: BinaryHeap<Reverse<(SimTimeNs, u64, u32)>>,
    events: Vec<Option<E>>,
    /// Places in `events` without one.
    free: Vec<u32>,
    next_seq: u64,
    next_outside_seq: u64,
}

impl<E> Default for EventQueue<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E> EventQueue<E> {
    pub fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            events: Vec::new(),
            free: Vec::new(),
            next_seq: FIRST_OWN_SEQ,
            next_outside_seq: 0,
        }
    }

    /// Schedule `event` at absolute time `at`.
    pub fn schedule(&mut self, at: SimTimeNs, event: E) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.push(at, seq, event);
    }

    /// Schedule an event that comes from outside the simulation, as a packet of a live feed. It
    /// is before the simulation's own events of the same time, however early or late it was
    /// scheduled: that depends on how fast this computer reads the feed.
    pub fn schedule_from_outside(&mut self, at: SimTimeNs, event: E) {
        let seq = self.next_outside_seq;
        self.next_outside_seq += 1;
        self.push(at, seq, event);
    }

    fn push(&mut self, time: SimTimeNs, seq: u64, event: E) {
        let place = self.free.pop().unwrap_or_else(|| {
            self.events.push(None);
            self.events.len() as u32 - 1
        });
        self.events[place as usize] = Some(event);
        self.heap.push(Reverse((time, seq, place)));
    }

    /// Schedule `event` at `now + delay_ns`.
    pub fn schedule_after(&mut self, now: SimTimeNs, delay_ns: u64, event: E) {
        self.schedule(now.saturating_add_ns(delay_ns), event);
    }

    /// Pop the earliest scheduled event (FIFO on equal timestamps).
    pub fn pop(&mut self) -> Option<(SimTimeNs, E)> {
        let Reverse((time, _, place)) = self.heap.pop()?;
        self.free.push(place);
        Some((time, self.events[place as usize].take()?))
    }

    /// Timestamp of the next scheduled event without removing it.
    pub fn peek_time(&self) -> Option<SimTimeNs> {
        self.heap.peek().map(|Reverse((time, ..))| *time)
    }

    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }
}

/// What a fault does to the scenario and its queue of events.
type ApplyFault<S> = Box<dyn FnMut(&mut S, &mut EventQueue<<S as DesScenario>::Event>)>;

/// A nanosecond-triggered fault for a [`DesScenario`].
pub struct DesFault<S: DesScenario> {
    pub at_ns: SimTimeNs,
    pub name: String,
    pub apply: ApplyFault<S>,
}

impl<S: DesScenario> DesFault<S> {
    pub fn at(
        at_ns: SimTimeNs,
        name: impl Into<String>,
        apply: impl FnMut(&mut S, &mut EventQueue<S::Event>) + 'static,
    ) -> Self {
        Self {
            at_ns,
            name: name.into(),
            apply: Box::new(apply),
        }
    }
}

/// A runnable discrete-event verification scenario.
///
/// Reuses [`Monitor`], [`Trace`], [`RunResult`], [`RequirementResult`], and [`crate::Registry`]
/// so DES scenarios integrate directly with `rsysdsl verify` and `rsysdsl trace-matrix`.
pub trait DesScenario: Sized + 'static {
    type Event;

    /// Scenario name used in traces and verdicts.
    fn name(&self) -> &str;

    /// Maximum simulated duration in nanoseconds.
    fn duration_ns(&self) -> SimTimeNs;

    /// Requirement IDs this scenario verifies. Defaults to the monitors' IDs.
    fn requirement_ids(&self) -> Vec<String> {
        self.monitors()
            .iter()
            .map(|m| m.requirement_id().to_string())
            .collect()
    }

    /// Schedule initial events (timers, traffic generators, initial handshakes).
    fn initialize(&mut self, queue: &mut EventQueue<Self::Event>);

    /// Handle one event at `now`; may schedule follow-up events on `queue`.
    fn handle_event(
        &mut self,
        now: SimTimeNs,
        event: Self::Event,
        queue: &mut EventQueue<Self::Event>,
    );

    /// Optional periodic trace & `EveryStep` monitor sampling interval in nanoseconds.
    ///
    /// - `Some(dt_ns)`: samples at `t = 0`, `dt_ns`, `2 * dt_ns`, ... (keeps traces compact
    ///   even when hundreds of thousands of packet events occur).
    /// - `None`: samples at `t = 0` and after every handled event.
    fn sample_interval_ns(&self) -> Option<u64> {
        None
    }

    /// Early termination condition checked after each event.
    fn is_done(&self, _now: SimTimeNs) -> bool {
        false
    }

    /// End-of-run hook invoked once before `AtEnd` monitors are sampled.
    fn finalize(&mut self, _now: SimTimeNs) {}

    /// Named scalar signals recorded into the trace at every sample.
    fn signals(&self) -> Vec<(&'static str, f64)> {
        Vec::new()
    }

    /// Current discrete mode (e.g. `sysml_state_name()`); changes are logged as trace events.
    fn mode(&self) -> Option<&str> {
        None
    }

    /// Requirement monitors.
    fn monitors(&self) -> Vec<Monitor<Self>>;

    /// Scheduled fault injections.
    fn faults(&self) -> Vec<DesFault<Self>> {
        Vec::new()
    }
}

fn note_des_mode<S: DesScenario>(s: &S, t_s: f64, last: &mut Option<String>, trace: &mut Trace) {
    if let Some(mode) = s.mode() {
        if last.as_deref() != Some(mode) {
            trace.events.push(TraceEvent {
                t_s,
                kind: EventKind::Mode,
                name: mode.to_string(),
            });
            *last = Some(mode.to_string());
        }
    }
}

fn sample_every_step<S: DesScenario>(
    scenario: &S,
    now: SimTimeNs,
    monitors: &[Monitor<S>],
    stats: &mut [MonitorState],
    last_mode: &mut Option<String>,
    trace: &mut Trace,
) {
    let t_s = now.as_s();
    trace.record(t_s, scenario.signals());
    note_des_mode(scenario, t_s, last_mode, trace);
    for (m, st) in monitors.iter().zip(stats.iter_mut()) {
        if m.sampling == Sampling::EveryStep {
            st.sample(m, scenario, t_s);
        }
    }
}

/// Run a [`DesScenario`] to completion (`duration_ns()`, empty queue, or `is_done`).
pub fn run_des<S: DesScenario>(scenario: &mut S) -> RunResult {
    let duration = scenario.duration_ns();
    let sample_dt = scenario.sample_interval_ns();
    if let Some(dt) = sample_dt {
        assert!(dt > 0, "DesScenario::sample_interval_ns() must be positive");
    }

    let mut queue = EventQueue::new();
    scenario.initialize(&mut queue);

    let monitors = scenario.monitors();
    let requirement_ids = scenario.requirement_ids();
    let mut faults = scenario.faults();
    faults.sort_by_key(|f| f.at_ns);
    let mut next_fault = 0usize;

    let mut stats: Vec<MonitorState> = monitors.iter().map(|_| MonitorState::new()).collect();
    let mut trace = Trace::default();
    let mut last_mode: Option<String> = None;

    // Apply any t = 0 faults before the initial sample.
    while next_fault < faults.len() && faults[next_fault].at_ns == SimTimeNs::ZERO {
        let f = &mut faults[next_fault];
        (f.apply)(scenario, &mut queue);
        trace.events.push(TraceEvent {
            t_s: 0.0,
            kind: EventKind::Fault,
            name: f.name.clone(),
        });
        next_fault += 1;
    }

    // Initial sample at t = 0.
    sample_every_step(
        scenario,
        SimTimeNs::ZERO,
        &monitors,
        &mut stats,
        &mut last_mode,
        &mut trace,
    );

    let mut sample_k: u64 = 1;
    let mut next_sample_ns = sample_dt.map(SimTimeNs);
    let mut now = SimTimeNs::ZERO;
    let mut events_processed: usize = 0;
    let mut stopped_early = false;

    loop {
        if scenario.is_done(now) {
            stopped_early = now < duration;
            break;
        }

        let next_fault_t = faults.get(next_fault).map(|f| f.at_ns);
        let next_event_t = queue.peek_time();

        // Earliest pending action at or before `duration`.
        let mut next_t: Option<SimTimeNs> = None;
        for cand in [next_fault_t, next_event_t, next_sample_ns]
            .into_iter()
            .flatten()
        {
            if cand <= duration {
                next_t = Some(next_t.map_or(cand, |cur| cur.min(cand)));
            }
        }

        let Some(t) = next_t else {
            now = duration;
            break;
        };

        assert!(
            t >= now,
            "DES event scheduled in the past: {t} < current time {now}"
        );
        now = t;

        // 1. Due faults at `now` fire before events and samples at `now`.
        let mut fault_fired = false;
        while next_fault < faults.len() && faults[next_fault].at_ns == now {
            let f = &mut faults[next_fault];
            (f.apply)(scenario, &mut queue);
            trace.events.push(TraceEvent {
                t_s: now.as_s(),
                kind: EventKind::Fault,
                name: f.name.clone(),
            });
            next_fault += 1;
            fault_fired = true;
        }

        // 2. Handle one event at `now` if due.
        let mut event_handled = false;
        if queue.peek_time() == Some(now) {
            if let Some((_, ev)) = queue.pop() {
                scenario.handle_event(now, ev, &mut queue);
                events_processed += 1;
                event_handled = true;
                note_des_mode(scenario, now.as_s(), &mut last_mode, &mut trace);
            }
        }

        // 3. Sampling: either periodic (`Some(dt)`) or per-event (`None`).
        if let Some(dt) = sample_dt {
            if next_sample_ns == Some(now) && queue.peek_time() != Some(now) {
                sample_every_step(
                    scenario,
                    now,
                    &monitors,
                    &mut stats,
                    &mut last_mode,
                    &mut trace,
                );
                sample_k += 1;
                next_sample_ns = sample_k.checked_mul(dt).map(SimTimeNs);
            }
        } else if event_handled || fault_fired {
            sample_every_step(
                scenario,
                now,
                &monitors,
                &mut stats,
                &mut last_mode,
                &mut trace,
            );
        }
    }

    let end_s = now.as_s();
    scenario.finalize(now);
    note_des_mode(scenario, end_s, &mut last_mode, &mut trace);

    let name = scenario.name().to_string();
    let verdicts: Vec<RequirementResult> = monitors
        .iter()
        .zip(stats)
        .map(|(m, mut st)| {
            if m.sampling == Sampling::AtEnd {
                st.sample(m, scenario, end_s);
            }
            st.into_verdict(m, scenario, &name)
        })
        .collect();

    RunResult {
        scenario: name,
        requirement_ids,
        dt_s: sample_dt.unwrap_or(0) as f64 * 1e-9,
        steps: events_processed,
        end_time_s: end_s,
        stopped_early,
        status: Verdict::all(verdicts.iter().map(|v| v.status)),
        verdicts,
        trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_queue_orders_by_time_then_fifo_seq() {
        let mut q = EventQueue::new();
        q.schedule(SimTimeNs::from_ms(10), "t10_a");
        q.schedule(SimTimeNs::from_ms(5), "t5_a");
        q.schedule(SimTimeNs::from_ms(10), "t10_b");
        q.schedule(SimTimeNs::from_ms(5), "t5_b");
        q.schedule(SimTimeNs(1_000), "t0.001");

        let mut out = Vec::new();
        while let Some((t, ev)) = q.pop() {
            out.push((t.as_ns(), ev));
        }
        assert_eq!(
            out,
            vec![
                (1_000, "t0.001"),
                (5_000_000, "t5_a"),
                (5_000_000, "t5_b"),
                (10_000_000, "t10_a"),
                (10_000_000, "t10_b"),
            ]
        );
    }

    /// The places of events that are gone are used again, the last one first: that must not
    /// change the order of the new ones.
    #[test]
    fn events_of_one_time_stay_in_order_in_used_places() {
        for outside in [false, true] {
            let mut q = EventQueue::new();
            for i in 0..3 {
                q.schedule(SimTimeNs(i), i);
            }
            while q.pop().is_some() {}
            for i in 0..3 {
                match outside {
                    true => q.schedule_from_outside(SimTimeNs(9), i),
                    false => q.schedule(SimTimeNs(9), i),
                }
            }
            let order: Vec<u64> = std::iter::from_fn(|| q.pop()).map(|(_, e)| e).collect();
            assert_eq!(order, [0, 1, 2]);
        }
    }

    #[test]
    fn a_time_says_its_unit() {
        assert_eq!(SimTimeNs::from_s(3), SimTimeNs(3_000_000_000));
        assert_eq!(SimTimeNs::from_ms(3), SimTimeNs(3_000_000));
        assert_eq!(SimTimeNs(5).to_string(), "5ns");
    }

    /// A scenario that says only what it has to: three events, 1 ms apart.
    struct Plain {
        seen: u32,
        faulted_first: bool,
        fault_at: Option<u64>,
    }

    impl DesScenario for Plain {
        type Event = ();

        fn name(&self) -> &str {
            "plain"
        }

        fn duration_ns(&self) -> SimTimeNs {
            SimTimeNs::from_ms(3)
        }

        fn initialize(&mut self, queue: &mut EventQueue<()>) {
            assert!(queue.is_empty());
            for ms in 1..=3 {
                queue.schedule(SimTimeNs::from_ms(ms), ());
            }
            assert!(!queue.is_empty() && queue.len() == 3);
        }

        fn handle_event(&mut self, _: SimTimeNs, _: (), _: &mut EventQueue<()>) {
            self.seen += 1;
        }

        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![Monitor::new("REQ-FAULTED", |s: &Self| s.faulted_first)]
        }

        fn faults(&self) -> Vec<DesFault<Self>> {
            let fault = self.fault_at.map(|at| {
                DesFault::at(SimTimeNs(at), "early", |s: &mut Self, _| {
                    s.faulted_first = s.seen == 0;
                })
            });
            fault.into_iter().collect()
        }
    }

    fn plain(fault_at: Option<u64>) -> RunResult {
        run_des(&mut Plain {
            seen: 0,
            faulted_first: false,
            fault_at,
        })
    }

    #[test]
    fn a_scenario_that_says_little_runs_all_its_events() {
        let r = plain(None);
        assert_eq!((r.steps, r.stopped_early, r.end_time_s), (3, false, 0.003));
        assert_eq!(r.requirement_ids, ["REQ-FAULTED"]);
        // At the start and after every event.
        assert_eq!(r.trace.time_s.len(), 4);
        assert!(r.trace.signals.is_empty() && r.trace.events.is_empty());
        assert!(!r.status.is_pass());
    }

    #[test]
    fn a_fault_at_the_start_is_there_before_anything_is_judged() {
        let r = plain(Some(0));
        assert!(r.status.is_pass());
        assert_eq!((r.steps, r.trace.events.len()), (3, 1));
        // A moment later the start has been judged without it.
        assert!(!plain(Some(1)).status.is_pass());
    }

    #[test]
    fn a_run_that_is_done_in_its_last_moment_did_not_stop_early() {
        // A ping every millisecond of ten.
        let pings = |max_pings| {
            run_des(&mut PingPongScenario {
                pings: 0,
                max_pings,
                interval_ns: 1_000_000,
                sample_ns: None,
                faulted: false,
                mode: "Init",
            })
        };
        assert!(!pings(10).stopped_early);
        assert!(pings(9).stopped_early);
    }

    struct PingPongScenario {
        pings: u64,
        max_pings: u64,
        interval_ns: u64,
        sample_ns: Option<u64>,
        faulted: bool,
        mode: &'static str,
    }

    impl DesScenario for PingPongScenario {
        type Event = &'static str;

        fn name(&self) -> &str {
            "ping_pong"
        }

        fn duration_ns(&self) -> SimTimeNs {
            SimTimeNs::from_ms(10)
        }

        fn initialize(&mut self, queue: &mut EventQueue<Self::Event>) {
            queue.schedule(SimTimeNs::from_ms(1), "ping");
        }

        fn handle_event(
            &mut self,
            now: SimTimeNs,
            _event: Self::Event,
            queue: &mut EventQueue<Self::Event>,
        ) {
            self.pings += 1;
            if self.pings >= 3 {
                self.mode = "Active";
            }
            if self.pings < self.max_pings {
                queue.schedule_after(now, self.interval_ns, "ping");
            }
        }

        fn sample_interval_ns(&self) -> Option<u64> {
            self.sample_ns
        }

        fn is_done(&self, _now: SimTimeNs) -> bool {
            self.pings >= self.max_pings
        }

        fn signals(&self) -> Vec<(&'static str, f64)> {
            vec![("pings", self.pings as f64)]
        }

        fn mode(&self) -> Option<&str> {
            Some(self.mode)
        }

        fn monitors(&self) -> Vec<Monitor<Self>> {
            vec![
                Monitor::new("REQ-COUNT", |s: &Self| s.pings >= 5)
                    .at_end()
                    .with_margin(|s: &Self| s.pings as f64 - 5.0)
                    .with_evidence(|s: &Self| json!({ "pings": s.pings, "faulted": s.faulted })),
                Monitor::new("REQ-NO-FAULT", |s: &Self| !s.faulted)
                    .evidence_at_violation()
                    .with_evidence(|s: &Self| json!({ "pings_at_fault": s.pings })),
            ]
        }

        fn faults(&self) -> Vec<DesFault<Self>> {
            vec![DesFault::at(
                SimTimeNs::from_ms(5),
                "inject_fault",
                |s: &mut Self, _| {
                    s.faulted = true;
                },
            )]
        }
    }

    #[test]
    fn what_comes_from_outside_is_first_whenever_it_was_scheduled() {
        let order = |outside_last: bool| {
            let mut q = EventQueue::new();
            let at = SimTimeNs(5);
            if !outside_last {
                q.schedule_from_outside(at, "packet 1");
            }
            q.schedule(at, "timer");
            q.schedule(SimTimeNs(4), "before");
            if outside_last {
                q.schedule_from_outside(at, "packet 1");
            }
            q.schedule_from_outside(at, "packet 2");
            std::iter::from_fn(move || q.pop())
                .map(|(_, e)| e)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(true), ["before", "packet 1", "packet 2", "timer"]);
        assert_eq!(order(true), order(false));
    }

    #[test]
    fn des_runs_events_faults_and_monitors_deterministically() {
        let make = || PingPongScenario {
            pings: 0,
            max_pings: 20,
            interval_ns: 1_000_000,
            sample_ns: Some(2_000_000),
            faulted: false,
            mode: "Init",
        };

        let r1 = run_des(&mut make());
        let r2 = run_des(&mut make());
        assert_eq!(r1.to_json(), r2.to_json(), "DES must be byte-deterministic");

        assert_eq!(r1.steps, 10);
        assert!(!r1.stopped_early);
        assert!(r1.verdict("REQ-COUNT").unwrap().status.is_pass());
        let nf = r1.verdict("REQ-NO-FAULT").unwrap();
        assert!(!nf.status.is_pass());
        // Fault injected at 5 ms, observed at the 6 ms periodic sample.
        assert!((nf.first_violation_s.unwrap() - 0.006).abs() < 1e-12);
        // Compact trace: 0, 2, 4, 6, 8, 10 ms = 6 samples (not 11).
        assert_eq!(r1.trace.time_s.len(), 6);
        assert!(r1
            .trace
            .events
            .iter()
            .any(|e| e.kind == EventKind::Fault && e.name == "inject_fault"));
        assert!(r1
            .trace
            .events
            .iter()
            .any(|e| e.kind == EventKind::Mode && e.name == "Active"));
    }

    #[test]
    fn des_early_stop_sets_stopped_early() {
        let mut sc = PingPongScenario {
            pings: 0,
            max_pings: 3,
            interval_ns: 1_000_000,
            sample_ns: None,
            faulted: false,
            mode: "Init",
        };
        let r = run_des(&mut sc);
        assert!(r.stopped_early);
        assert_eq!(r.steps, 3);
        assert!((r.end_time_s - 0.003).abs() < 1e-12);
        assert!(r.verdict("REQ-NO-FAULT").unwrap().status.is_pass());
        assert!(!r.verdict("REQ-COUNT").unwrap().status.is_pass());
    }
}
