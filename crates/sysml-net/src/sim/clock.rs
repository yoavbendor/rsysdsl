//! Random draws and clocks: an oscillator that drifts, read with resolution and jitter.

use super::*;
use crate::net::vocabulary::net_vocabulary::{ServoLoop, ServoState};
use sysml_dsl::core_contracts::{Machine, StepOutcome, SysmlItemCore};

/// SplitMix64, seeded from (run seed, entity path): adding an entity never reshuffles another.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn for_path(seed: u64, path: &str) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in path.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Rng(h ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in (0, 1).
    pub fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) * (1.0 / (1u64 << 53) as f64)
    }
    pub fn symmetric(&mut self, bound: f64) -> f64 {
        (2.0 * self.unit() - 1.0) * bound
    }
    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.unit(), self.unit());
        (-2.0 * math::ln(u1)).sqrt() * math::cos(std::f64::consts::TAU * u2)
    }
    /// Sample a duration distribution, clamped at >= 0 and at `bound` if set.
    pub fn sample(&mut self, d: &Dist) -> Seconds {
        let x = match d.kind {
            DistKind::Fixed => d.mean,
            DistKind::Uniform => d.mean + Seconds(self.symmetric(d.spread.0)),
            DistKind::Normal => d.mean + d.spread * self.normal(),
            DistKind::Exponential => -d.mean * math::ln(self.unit()),
        };
        let x = x.max(Seconds(0.0));
        if d.bound > Seconds(0.0) {
            x.min(d.bound)
        } else {
            x
        }
    }
}

pub(super) fn s_to_ns(s: Seconds) -> u64 {
    (s.0 * 1e9).round().max(0.0) as u64
}

/// Local oscillator: piecewise linear in true time, steered by the servo.
#[derive(Debug, Clone)]
pub(super) struct Clock {
    pub(super) base_t: u64,
    pub(super) base_l: f64,
    pub(super) drift_ppm: f64,
    pub(super) adj_ppm: f64,
    pub(super) res_ns: f64,
    pub(super) jitter: Dist,
}

impl Clock {
    pub(super) fn rate(&self) -> f64 {
        1.0 + (self.drift_ppm + self.adj_ppm) * 1e-6
    }
    pub(super) fn read(&self, t: u64) -> f64 {
        self.base_l + (t as f64 - self.base_t as f64) * self.rate()
    }
    pub(super) fn rebase(&mut self, t: u64) {
        self.base_l = self.read(t);
        self.base_t = t;
    }
    pub(super) fn set_adj(&mut self, t: u64, adj_ppm: f64) {
        self.rebase(t);
        self.adj_ppm = adj_ppm;
    }
    pub(super) fn step(&mut self, t: u64, delta_ns: f64) {
        self.rebase(t);
        self.base_l += delta_ns;
    }
    /// Earliest true time at which the local clock reads `local` (assuming no further steering).
    pub(super) fn true_at(&self, local: f64) -> u64 {
        let dt = (local - self.base_l) / self.rate();
        (self.base_t as f64 + dt).ceil().max(0.0) as u64
    }
    /// The clock's reading at `t`, quantized to the resolution, plus a given capture error.
    pub(super) fn stamp(&self, t: u64, jitter_ns: f64) -> f64 {
        let l = self.read(t);
        let q = if self.res_ns > 0.0 {
            (l / self.res_ns).floor() * self.res_ns
        } else {
            l
        };
        q + jitter_ns
    }
}

/// One hardware capture of an ingress event read on both of a node's clocks: the free-running
/// oscillator (protocol timestamps) and the disciplined clock (what the servo compares). It is
/// one capture, so it has one capture error (jitter), drawn once.
pub(super) fn capture(osc: &Clock, clock: &Clock, t: u64, rng: &mut Rng) -> (f64, f64) {
    let jitter_ns = rng.sample(&osc.jitter) * 1e9;
    (osc.stamp(t, jitter_ns.0), clock.stamp(t, jitter_ns.0))
}

/// The oscillator of a modelled clock at the start of the run (and its unoverridden drawn drift).
pub(super) fn oscillator(c: &PtpClock, rng: &mut Rng) -> (Clock, f64) {
    // Both draws always happen, so setting one exact value leaves every other draw as it was.
    let drawn_drift = rng.symmetric(c.nominal_drift_ppm);
    let drawn_off = rng.symmetric(c.initial_offset_s.0);
    let osc = Clock {
        base_t: 0,
        base_l: c.start_offset_s.unwrap_or(Seconds(drawn_off)).as_ns(),
        drift_ppm: c.drift_ppm.unwrap_or(drawn_drift),
        adj_ppm: 0.0,
        res_ns: c.timestamp_resolution_s.as_ns(),
        jitter: c.timestamp_jitter,
    };
    (osc, drawn_drift)
}

/// The servo of one clock in one domain. What it does is in the model: [`ServoLoop`],
/// [`ServoState`] and their actions.
#[derive(Debug, Clone)]
pub(super) struct Servo {
    pub(super) run: ServoLoop,
    machine: Machine<ServoState>,
    pub(super) last_sync_t: Option<u64>,
}

impl Servo {
    pub(super) fn new(settings: &ClockServo) -> Self {
        Self {
            run: ServoLoop {
                settings: settings.clone(),
                integral_ppm: 0.0,
                offset_removed: 0.0,
                consecutive_in_lock: 0,
            },
            machine: Machine::resume(ServoState::Unlocked, 0.0),
            last_sync_t: None,
        }
    }
    /// It steers nothing: its clock is the grandmaster.
    pub(super) fn is_reference(&mut self) {
        self.machine = Machine::resume(ServoState::Locked, 0.0);
    }
    pub(super) fn state(&self) -> ServoState {
        self.machine.state()
    }
    /// Whether the event made it take a transition.
    pub(super) fn react<E: SysmlItemCore>(&mut self, now: u64, event: &E) -> bool {
        let taken = self
            .machine
            .dispatch(now as f64 * 1e-9, event, &mut self.run);
        matches!(taken, StepOutcome::Moved(_))
    }
}
