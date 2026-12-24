//! Running a `#[sysml::state]` enum: its triggers, times, conditions and actions.

use crate::quantity::Quantity;
use crate::traits::{const_str_eq, StepOutcome, SysmlItemCore, UnitOfField};

/// What `#[sysml::state]` generates for an enum. Use it through [`Machine`].
pub trait SysmlMachine: Copy + PartialEq + 'static {
    /// The part its guards read and its actions change.
    type Subject;

    fn initial() -> Self;
    /// The `entry` action of the state.
    fn enter(self, subject: &mut Self::Subject);
    /// The `do` action of the state.
    fn during(self, subject: &mut Self::Subject);
    /// The `exit` action of the state.
    fn leave(self, subject: &mut Self::Subject);
    /// Seconds after entry when the first timed transition of the state is due.
    fn after_s(self, subject: &Self::Subject) -> Option<f64>;
    /// The first transition without an event that can be taken after `elapsed_s` in this state,
    /// with its exit, effect and entry actions done.
    fn elapse(self, elapsed_s: f64, subject: &mut Self::Subject) -> Option<Self>;
    /// The same for an event.
    fn react<E: SysmlItemCore>(self, event: &E, subject: &mut Self::Subject) -> Option<Self>;
}

/// A state machine in one of its states, since a time.
///
/// Transitions run the source state's `exit` action, their effect and the target's `entry`
/// action, in that order, on the subject.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Machine<M> {
    state: M,
    since_s: f64,
}

impl<M: SysmlMachine> Machine<M> {
    /// Enter the initial state.
    pub fn start(now_s: f64, subject: &mut M::Subject) -> Self {
        let state = M::initial();
        state.enter(subject);
        Self::resume(state, now_s)
    }

    /// Be in `state` since `since_s`, without its entry action.
    pub fn resume(state: M, since_s: f64) -> Self {
        Self { state, since_s }
    }

    pub fn state(&self) -> M {
        self.state
    }

    pub fn since_s(&self) -> f64 {
        self.since_s
    }

    /// When the next timed transition is due. An event-driven simulation calls
    /// [`Machine::advance`] then; one with fixed steps at every step.
    pub fn deadline_s(&self, subject: &M::Subject) -> Option<f64> {
        self.state.after_s(subject).map(|s| self.since_s + s)
    }

    /// An event arrives. One that no transition of the state accepts is `Ignored`.
    pub fn dispatch<E: SysmlItemCore>(
        &mut self,
        now_s: f64,
        event: &E,
        subject: &mut M::Subject,
    ) -> StepOutcome<M> {
        let next = self.state.react(event, subject);
        self.take(now_s, next)
    }

    /// Time has passed: take the transitions that a time, a condition or nothing at all
    /// triggers, then do the `do` action of the state.
    pub fn advance(&mut self, now_s: f64, subject: &mut M::Subject) -> StepOutcome<M> {
        let mut outcome = StepOutcome::Ignored;
        // A cycle of transitions that take no time ends here and goes on at the next call.
        for _ in 0..64 {
            let next = self.state.elapse(now_s - self.since_s, subject);
            match self.take(now_s, next) {
                StepOutcome::Ignored => break,
                moved => outcome = moved,
            }
        }
        self.state.during(subject);
        outcome
    }

    fn take(&mut self, now_s: f64, next: Option<M>) -> StepOutcome<M> {
        match next {
            Some(state) => {
                *self = Self::resume(state, now_s);
                StepOutcome::Moved(state)
            }
            None => StepOutcome::Ignored,
        }
    }
}

/// Has `after_s` passed? Times that are sums of steps end a little early or late.
#[doc(hidden)]
pub fn after_elapsed(elapsed_s: f64, after_s: f64) -> bool {
    elapsed_s >= after_s - 1e-9
}

/// The earlier of the times.
#[doc(hidden)]
pub fn earliest(times: &[f64]) -> Option<f64> {
    times.iter().copied().reduce(f64::min)
}

/// A value of `after = ...`: a number of seconds, or a quantity with a unit of time.
pub trait Seconds {
    fn seconds(self) -> f64;
    /// What the SysML text needs behind the value to be a duration.
    const SYSML_UNIT: &'static str;
}

impl Seconds for f64 {
    fn seconds(self) -> f64 {
        self
    }
    const SYSML_UNIT: &'static str = " [s]";
}

impl Seconds for u32 {
    fn seconds(self) -> f64 {
        self as f64
    }
    const SYSML_UNIT: &'static str = " [s]";
}

impl Seconds for Quantity<f64> {
    fn seconds(self) -> f64 {
        const UNITS: [(&str, f64); 7] = [
            ("s", 1.0),
            ("ms", 1e-3),
            ("us", 1e-6),
            ("ns", 1e-9),
            ("min", 60.0),
            ("h", 3600.0),
            ("d", 86400.0),
        ];
        match UNITS.iter().find(|(u, _)| const_str_eq(u, self.unit)) {
            Some((_, scale)) => self.value * scale,
            None => panic!("`after` needs a time, not a value in `{}`", self.unit),
        }
    }
    const SYSML_UNIT: &'static str = "";
}

/// The unit the value of a closure needs in SysML text.
#[doc(hidden)]
pub fn seconds_unit<S, T: Seconds>(_: fn(&S) -> T) -> &'static str {
    T::SYSML_UNIT
}

/// `after = subject.delay`: a plain number there is taken as seconds.
#[doc(hidden)]
pub const fn assert_in_seconds(units: &[UnitOfField], field: &str) {
    let mut i = 0;
    while i < units.len() {
        if const_str_eq(units[i].field, field) && !const_str_eq(units[i].unit, "s") {
            panic!("`after` needs seconds, and this field has another unit: give it `unit = \"s\"`, or make it a `Quantity<f64>`");
        }
        i += 1;
    }
}

/// Where `#[sysml::action]` functions `send` items: a queue, a port, a list in a test.
pub trait Receives<T> {
    fn send(&mut self, item: T);
}
