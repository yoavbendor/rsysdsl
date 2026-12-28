# Simulation: make the model run

One definition is the model and the code that runs: a function changes a part, a state machine calls it, a law says
how a value changes over time, and a test lets it run.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "TankRun")]
#[sysml::import("SI::*")]
pub mod tank_run {
    use super::*;

    #[sysml::item]
    pub struct StartPressed {}

    #[sysml::part]
    #[sysml::exhibit(name = "mode", state = TankMode)]
    pub struct Tank {
        /// Changes during the run, so a plain number with a unit.
        #[sysml::attr(default = 0.0, unit = "m")]
        pub level: f64,
        #[sysml::attr(default = 2.0, unit = "m")]
        pub full_level: f64,
        #[sysml::attr(default = 0.0, unit = "m/s")]
        pub inflow: f64,
        #[sysml::attr(default = 90.0, unit = "s")]
        pub longest_fill: f64,
    }

    /// The law: how fast the level rises. It also makes `rising_step(&mut tank, dt_s)`.
    #[sysml::calc(rate_of = Tank::level)]
    pub fn rising(tank: &Tank) -> f64 {
        tank.inflow
    }

    #[sysml::action]
    pub fn open_valve(tank: &mut Tank) {
        tank.inflow = 0.05;
    }

    #[sysml::action]
    pub fn close_valve(tank: &mut Tank) {
        tank.inflow = 0.0;
    }

    #[sysml::state(subject = Tank)]
    pub enum TankMode {
        #[sysml::initial]
        #[sysml::transition(on = StartPressed, to = Filling)]
        Idle,
        #[sysml::entry(open_valve(subject))]
        #[sysml::exit(close_valve(subject))]
        #[sysml::transition(when = subject.level >= subject.full_level, to = Idle)]
        #[sysml::transition(after = subject.longest_fill, to = Fault)]
        Filling,
        Fault,
    }
}

#[test]
fn the_tank_fills_and_the_valve_closes() {
    use tank_run::*;
    let mut tank = Tank::default();
    let mut mode = Machine::<TankMode>::start(0.0, &mut tank);
    mode.dispatch(0.0, &StartPressed {}, &mut tank);
    for second in 1..=60 {
        rising_step(&mut tank, 1.0);
        mode.advance(f64::from(second), &mut tank);
    }
    assert_eq!(mode.state(), TankMode::Idle);
    assert!(tank.level >= tank.full_level && tank.inflow == 0.0);
}
```

| You want | Write |
| --- | --- |
| something on entering, during, on leaving a state | `#[sysml::entry(f(subject))]`, `during`, `exit`: one of each |
| something on a transition | `effect = f(subject, event.wanted)` |
| to send an event | a parameter `display: &mut (impl Receives<Ready> + ?Sized)` and `display.send(Ready {})` |
| the time of the next `after` | `mode.deadline_s(&tank)` |

- An attribute that an action sets is a plain `f64`, `bool` or integer with a `unit`, not a `Quantity`.
- **Waiting is a state.** An action has no wait in it.
- When a state switches several parts, one action does it all. Its subject is the part that holds them.
- `fill` and a struct `Fill` are the same name in SysML: call the action `start_filling`.
- Attributes with `tbd_value` start as "not a number". The test sets them, in variables named `assumed_...`.
- **Run the whole cycle and each fault.** Look at the values, not only at the state. If the run is wrong, look in the
  source: never change the model only to make a test pass.
- In `rsysdsl new` crates such tests go in `tests/run.rs`. Read `lifecycle/RUN.md` for the questions to ask.
- Networks have their own simulator (`rsysdsl net-watch`, see `communication.md`). A page that shows a run:
  `.agents/skills/rsysdsl-simulation/SKILL.md`.
