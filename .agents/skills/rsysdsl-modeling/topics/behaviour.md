# Behaviour: what the system does

Do this once the parts are there. For each part ask what it does; for each sensor, event and fault, what follows.
`lifecycle/BEHAVIOUR.md` has the questions.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "PumpBehaviour")]
#[sysml::import("SI::*")]
pub mod pump_behaviour {
    use super::*;

    // What travels between actions, and the events.
    #[sysml::item]
    pub struct PressureReading {}
    #[sysml::item]
    pub struct ValveCommand {}
    #[sysml::item]
    pub struct StartPressed {}
    #[sysml::item]
    pub struct LeakFound {}

    #[sysml::action]
    pub struct ReadPressure {
        #[sysml::out_param]
        pub reading: PressureReading,
    }

    #[sysml::action]
    pub struct RegulatePressure {
        #[sysml::in_param]
        pub reading: PressureReading,
        #[sysml::out_param]
        pub command: ValveCommand,
        /// How long one cycle takes.
        #[sysml::attr(unit = "s", tbd_value = "cycle time not stated")]
        pub cycle_time: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::perform(read: ReadPressure)]
    #[sysml::perform(regulate: RegulatePressure)]
    #[sysml::exhibit(name = "mode", state = PumpMode)]
    pub struct PumpController {
        /// Source: Pump manual › Run (line 9): "stops after 90 s"
        #[sysml::attr(default = 90.0, unit = "s")]
        pub longest_run: f64,
    }

    #[sysml::state(subject = PumpController)]
    pub enum PumpMode {
        #[sysml::initial]
        #[sysml::transition(on = StartPressed, to = Running)]
        Off,
        #[sysml::transition(after = subject.longest_run, to = Off)]
        #[sysml::transition(on = LeakFound, to = Leaking)]
        Running,
        Leaking,
    }
}
```

- **An action** has inputs and outputs, typed by an item. One feeds the next when both name the same item. An output
  that nothing takes is a loose end: look it up in the source.
- How long, how hot, how much an action takes is an attribute of the action, with a value or `tbd_value`.
  `#[sysml::tbd]` is refused on an action.
- **A state machine** belongs to the part that has `#[sysml::exhibit(..)]`. `subject = ` only lets its conditions
  read that part.
- A transition has one trigger: `on = Event`, `after = <seconds>` or `when = <condition>`; with `on` also
  `guard = event.level > subject.limit`. What the source leaves out: `tbd = "reason"` on the transition.
- **A fault gets a state of its own.** Sent into the ordinary course, the run goes on as if nothing had happened
  (`skipped_steps` in `rsysdsl lint`).
- No state is called `Start` or `Done`; SysML has these already. Use `Starting`, `Finished`.
- "Not allowed while ..." is a `guard`, not a state.
- To make it run (valves that open, levels that rise), go on with `simulation.md`.
