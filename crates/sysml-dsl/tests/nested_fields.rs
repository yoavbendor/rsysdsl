//! Formulas that go into a part of a part (`subject.settings.limit_min`): the names in the SysML are
//! those of the definitions, and the units are converted as they are one level up. Also what a
//! guard may do with a number, and a typed time in an event.

use sysml_dsl::measures::Seconds;
use sysml_dsl::prelude::*;

#[sysml::package(name = "Pump")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("ISQ::*")]
#[sysml::import("SI::*")]
pub mod pump {
    use super::*;

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Tuning {
        #[sysml::attr(name = "deadBand", unit = "min", default = 2.0)]
        pub dead_band_min: f64,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Settings {
        #[sysml::attr(name = "limit", unit = "min", default = 50.0)]
        pub limit_min: f64,
        #[sysml::part(name = "fineTuning")]
        pub tuning: Tuning,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Pump {
        #[sysml::part]
        pub settings: Settings,
        #[sysml::attr(name = "lag", unit = "s")]
        pub lag_s: f64,
    }

    #[sysml::item]
    #[derive(Debug, Clone, Copy)]
    pub struct Measured {
        #[sysml::attr(name = "delay")]
        pub delay_s: Seconds,
        #[sysml::attr(name = "spread")]
        pub spread_s: Option<Seconds>,
    }

    /// The part of the lag above the limit, in seconds.
    #[sysml::calc]
    pub fn excess(pump: &Pump) -> f64 {
        pump.lag_s - pump.settings.limit_min
    }

    #[sysml::action]
    pub fn note(pump: &mut Pump, delay: Seconds, period: Seconds) {
        pump.lag_s = delay.value() * (delay / period) + pump.settings.tuning.dead_band_min;
    }

    #[sysml::state(subject = Pump)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Flow {
        #[sysml::transition(on = Measured, guard = event.delay_s.abs() > subject.settings.limit_min, to = Late)]
        Steady,
        #[sysml::transition(on = Measured, guard = event.delay_s.abs().max(subject.lag_s) <= subject.settings.tuning.dead_band_min, to = Steady)]
        Late,
    }
}

/// A module of a product line is a part too.
#[sysml::package(name = "Drills")]
pub mod drills {
    use super::*;

    #[sysml::module]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Drill {
        #[sysml::attr(name = "reach", unit = "m", default = 2.0)]
        pub reach_m: f64,
    }

    #[sysml::item]
    #[derive(Debug, Clone, Copy)]
    pub struct Contact {
        #[sysml::attr(unit = "km")]
        pub depth: f64,
    }

    #[sysml::state(subject = Drill)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Drilling {
        #[sysml::transition(on = Contact, guard = event.depth >= subject.reach_m, to = Done)]
        Down,
        Done,
    }
}

use pump::*;

fn measured(delay_s: Seconds) -> Measured {
    Measured {
        delay_s,
        spread_s: None,
    }
}

#[test]
fn the_names_are_those_of_the_definitions() {
    let text = sysml_emit::emit_model(&Model::new(vec![sysml_package()]));
    for line in [
        "attribute delay : DurationValue;",
        "attribute spread : DurationValue[0..1];",
        "in delay : DurationValue;",
        "= pump.lag - pump.settings.limit;",
        "assign pump.lag := delay * (delay / period) + pump.settings.fineTuning.deadBand;",
        "if RealFunctions::abs(payload.delay) > target.settings.limit then late;",
        "if RealFunctions::max(RealFunctions::abs(payload.delay), target.lag) <= target.settings.fineTuning.deadBand then steady;",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn a_nested_limit_is_converted_into_the_unit_of_the_left_side() {
    let mut pump = Pump {
        lag_s: 3300.0,
        ..Default::default()
    };
    assert_eq!(excess(&pump), 300.0);
    pump.lag_s = 0.0;

    let mut flow = Machine::resume(Flow::Steady, 0.0);
    let mut sees = |delay, state| {
        flow.dispatch(0.0, &measured(Seconds(delay)), &mut pump);
        assert_eq!(flow.state(), state, "{delay:?}");
    };
    sees(-2999.0, Flow::Steady);
    sees(-3001.0, Flow::Late);
    sees(121.0, Flow::Late);
    sees(-120.0, Flow::Steady);
}

#[test]
fn a_typed_time_has_its_unit_in_an_action() {
    let mut pump = Pump::default();
    note(&mut pump, Seconds(2.0), Seconds(4.0));
    assert_eq!(pump.lag_s, 1.0 + 120.0);
}

#[test]
fn a_state_machine_reads_a_module() {
    use drills::*;
    let mut drill = Drill::default();
    let mut drilling = Machine::resume(Drilling::Down, 0.0);
    drilling.dispatch(0.0, &Contact { depth: 0.001 }, &mut drill);
    assert_eq!(drilling.state(), Drilling::Down);
    drilling.dispatch(0.0, &Contact { depth: 0.002 }, &mut drill);
    assert_eq!(drilling.state(), Drilling::Done);
    let text = sysml_emit::emit_model(&Model::new(vec![drills::sysml_package()]));
    assert!(
        text.contains("if payload.depth >= target.reach then done;"),
        "{text}"
    );
}
