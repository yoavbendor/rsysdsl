//! The gPTP servo as the model has it: [`ServoLoop`], [`ServoState`] and their actions. The
//! simulator runs these and has no rule of its own, so what is shown here is what a run does.

use sysml_dsl::prelude::{Machine, SysmlState};
use sysml_net::net::vocabulary::net_vocabulary::*;
use sysml_net::net::{ms, ns, us, Seconds};
use sysml_net::sim::SERVO_STATES;

struct Servo {
    loop_: ServoLoop,
    machine: Machine<ServoState>,
}

impl Servo {
    fn new(settings: ClockServo) -> Self {
        let loop_ = ServoLoop {
            settings,
            integral_ppm: 0.0,
            offset_removed: 0.0,
            consecutive_in_lock: 0,
        };
        let machine = Machine::resume(ServoState::Unlocked, 0.0);
        Self { loop_, machine }
    }

    /// A Sync 125 ms after the last one; what the servo does with it.
    fn sync(&mut self, offset_s: Seconds, rate_ratio: f64) -> (ServoState, f64, f64) {
        let event = SyncMeasured {
            offset_s,
            interval_s: ms(125.0),
            rate_ratio,
        };
        self.machine.dispatch(0.0, &event, &mut self.loop_);
        let servo = &self.loop_;
        (self.state(), servo.offset_removed, servo.integral_ppm)
    }

    fn state(&self) -> ServoState {
        self.machine.state()
    }

    /// Set once, then in lock for as many Syncs as that takes.
    fn locked() -> Self {
        let mut servo = Self::new(ClockServo::default());
        servo.sync(ms(5.0), 1.0);
        for _ in 0..3 {
            servo.sync(ns(0.0), 1.0);
        }
        assert_eq!(servo.state(), ServoState::Locked);
        servo
    }
}

#[test]
fn the_first_sync_sets_the_clock_and_its_frequency() {
    let mut servo = Servo::new(ClockServo::default());
    let (state, removed, ppm) = servo.sync(ns(10.0), 1.00002);
    assert_eq!((state, removed), (ServoState::Locking, 1.0));
    assert!((ppm - 20.0).abs() < 1e-6, "{ppm}");
    // No more than the clock can be steered.
    let mut servo = Servo::new(ClockServo::default());
    assert_eq!(servo.sync(ns(10.0), 1.1).2, 500.0);
}

#[test]
fn later_syncs_steer_by_the_pi_law() {
    let mut servo = Servo::locked();
    // 1 us in 125 ms is 8 ppm: `ki` of it comes off the frequency, `kp` of the offset off the time.
    let (state, removed, ppm) = servo.sync(us(1.0), 1.0);
    assert_eq!((state, removed), (ServoState::Locked, 0.7));
    assert!((ppm + 0.4 * 8.0).abs() < 1e-9, "{ppm}");
    // One Sync changes the frequency by 50 ppm at most.
    let (state, _, after) = servo.sync(us(-900.0), 1.0);
    assert_eq!(state, ServoState::Locking);
    assert!((after - ppm - 50.0).abs() < 1e-9, "{after}");
}

#[test]
fn the_lock_takes_three_syncs_in_a_row() {
    let mut servo = Servo::new(ClockServo::default());
    let states = [5000.0, 0.5, 0.5, 2.0, 0.5, 0.5, 0.5, 0.5, 2.0].map(|o| servo.sync(us(o), 1.0).0);
    use ServoState::{Locked, Locking};
    let expected = [
        Locking, Locking, Locking, Locking, Locking, Locking, Locked, Locked, Locking,
    ];
    assert_eq!(states, expected);
}

#[test]
fn a_large_offset_sets_the_clock_again() {
    let mut servo = Servo::locked();
    let (state, removed, _) = servo.sync(ms(1.1), 1.0);
    assert_eq!((state, removed), (ServoState::Locking, 1.0));
    assert_eq!(servo.loop_.consecutive_in_lock, 0);
}

#[test]
fn without_syncs_it_holds_the_frequency_until_they_are_back() {
    let mut servo = Servo::locked();
    let ppm = servo.sync(us(0.5), 1.0).2;
    servo.machine.dispatch(0.0, &SyncLost {}, &mut servo.loop_);
    assert_eq!(servo.state(), ServoState::Holdover);
    assert_eq!(servo.loop_.integral_ppm, ppm);

    // It counts from the start, and says `holdover` until it is in lock or sees that it is not.
    let states = [0.5, 0.5, 0.5].map(|o| servo.sync(us(o), 1.0).0);
    use ServoState::{Holdover, Locked, Locking};
    assert_eq!(states, [Holdover, Holdover, Locked]);
    servo.machine.dispatch(0.0, &SyncLost {}, &mut servo.loop_);
    assert_eq!(servo.sync(us(2.0), 1.0).0, Locking);
}

#[test]
fn a_restarted_stack_sets_the_clock_again() {
    let mut servo = Servo::locked();
    servo.machine.dispatch(0.0, &Restart {}, &mut servo.loop_);
    assert_eq!(servo.state(), ServoState::Unlocked);
    // Nothing to lose yet.
    servo.machine.dispatch(0.0, &SyncLost {}, &mut servo.loop_);
    assert_eq!(servo.state(), ServoState::Unlocked);
    assert_eq!(servo.sync(ns(1.0), 1.0).1, 1.0);
}

/// The observer writes the states by their place in this list.
#[test]
fn the_observed_names_are_those_of_the_model() {
    let states = ServoState::state_def().states;
    let names: Vec<_> = states.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, SERVO_STATES);
    assert_eq!(ServoState::Holdover as usize, 3);
}
