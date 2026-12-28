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
