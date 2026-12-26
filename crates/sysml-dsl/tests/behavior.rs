//! One definition of a behavior: the code that runs and the SysML that is written.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Oven")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod oven {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Start {
        #[sysml::attr(dimensionless)]
        pub level: f64,
    }

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct Beep {
        #[sysml::attr(dimensionless)]
        pub volume: f64,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Oven {
        #[sysml::attr(default = 20.0, dimensionless)]
        pub temperature: f64,
        #[sysml::attr(default = 0.0, dimensionless)]
        pub power: f64,
        #[sysml::attr(default = 0, dimensionless)]
        pub starts: u32,
        #[sysml::attr(default = 1.5, unit = "s", ty = "ISQ::DurationValue")]
        pub warm_up: Quantity<f64>,
    }

    #[sysml::calc]
    pub fn limited(x: f64, highest: f64) -> f64 {
        if x > highest {
            highest
        } else {
            x
        }
    }

    /// Full power below 200 degrees, a tenth above.
    #[sysml::action]
    pub fn regulate(oven: &mut Oven, level: f64) {
        let full = limited(level, 1.0);
        if oven.temperature < 200.0 {
            oven.power = full;
        } else {
            oven.power = full * 0.1;
        }
    }

    #[sysml::action]
    pub fn switch_off(oven: &mut Oven) {
        oven.power = 0.0;
    }

    /// A tenth longer each time, up to 3 s.
    #[sysml::action]
    pub fn warm_up_longer(oven: &mut Oven) {
        oven.warm_up = oven.warm_up + Quantity::new(oven.warm_up.value() * 0.1, "s");
        if oven.warm_up > Quantity::new(3.0, "s") {
            oven.warm_up = Quantity::new(3.0, "s");
        }
    }

    #[sysml::action]
    pub fn count_start(oven: &mut Oven, level: f64, extra: f64) {
        oven.starts += 1;
        oven.power = level + extra;
    }

    /// Three beeps, each louder, then off.
    #[sysml::action]
    pub fn finish(oven: &mut Oven, speaker: &mut (impl Receives<Beep> + ?Sized)) {
        for i in 1..=3 {
            speaker.send(Beep {
                volume: i as f64 * 0.5,
            });
        }
        while oven.temperature > 100.0 {
            oven.temperature -= 30.0;
        }
        switch_off(oven);
        switch_off(&mut *oven);
    }

    #[sysml::state(subject = Oven)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Baking {
        #[sysml::initial]
        #[sysml::entry(switch_off(subject))]
        #[sysml::transition(on = Start, guard = event.level > 0.0, effect = count_start(subject, event.level, subject.temperature * 0.0), to = WarmUp)]
        Idle,
        #[sysml::transition(after = subject.warm_up, to = Hot)]
        WarmUp,
        #[sysml::during(regulate(subject, 1.0))]
        #[sysml::exit(switch_off(subject))]
        #[sysml::transition(when = subject.temperature >= 250.0, to = Idle)]
        #[sysml::transition(after = 60, to = Idle)]
        #[sysml::name("veryHot")]
        Hot,
    }
}

use oven::*;

struct Speaker(Vec<Beep>);
impl Receives<Beep> for Speaker {
    fn send(&mut self, item: Beep) {
        self.0.push(item);
    }
}

#[test]
fn a_machine_runs_its_times_conditions_and_actions() {
    let mut o = Oven {
        power: 9.0,
        ..Oven::default()
    };
    let mut m = Machine::<Baking>::start(10.0, &mut o);
    assert_eq!((m.state(), o.power), (Baking::Idle, 0.0), "entry action");
    assert!(m.dispatch(11.0, &Start { level: 0.0 }, &mut o).is_ignored());
    assert!(m.dispatch(11.0, &Start { level: 0.7 }, &mut o).moved());
    assert_eq!((o.starts, o.power), (1, 0.7), "effect");
    assert_eq!(m.deadline_s(&o), Some(12.5), "1.5 s after entry");
    assert!(m.advance(12.4, &mut o).is_ignored());
    assert_eq!(m.advance(12.5, &mut o), StepOutcome::Moved(Baking::Hot));
    assert_eq!(o.power, 1.0, "do action");
    o.temperature = 210.0;
    m.advance(13.0, &mut o);
    assert_eq!(o.power, 0.1);
    o.temperature = 260.0;
    m.advance(14.0, &mut o);
    assert_eq!((m.state(), o.power), (Baking::Idle, 0.0), "exit action");
    assert_eq!(m.deadline_s(&o), None);
}

#[test]
fn an_action_runs_its_steps() {
    let mut o = Oven {
        temperature: 180.0,
        power: 1.0,
        ..Oven::default()
    };
    let mut speaker = Speaker(Vec::new());
    finish(&mut o, &mut speaker);
    assert_eq!((o.temperature, o.power), (90.0, 0.0));
    let volumes: Vec<f64> = speaker.0.iter().map(|b| b.volume).collect();
    assert_eq!(volumes, [0.5, 1.0, 1.5]);
}

#[test]
fn an_action_sets_a_value_with_its_unit() {
    let mut o = Oven {
        warm_up: Quantity::seconds(2.0),
        ..Oven::default()
    };
    warm_up_longer(&mut o);
    assert_eq!(o.warm_up, Quantity::seconds(2.2));
    o.warm_up = Quantity::seconds(2.9);
    warm_up_longer(&mut o);
    assert_eq!(o.warm_up, Quantity::seconds(3.0));
}

#[test]
fn the_same_behavior_is_in_the_sysml() {
    let text = sysml_emit::emit_model(&Model::new(vec![oven::sysml_package()]));
    for part in [
        "\
    action def Finish {
        inout oven : Oven;
        inout speaker : Occurrences::Occurrence;
        doc /* Three beeps, each louder, then off. */
        for i in 1 .. 3 {
            send new Beep(volume = i * 0.5) to speaker;
        }
        then while oven.temperature > 100.0 {
            assign oven.temperature := oven.temperature - 30.0;
        }
        then action switchOff : SwitchOff {
            inout oven = Finish::oven;
        }
        then action switchOff2 : SwitchOff {
            inout oven = Finish::oven;
        }
    }
",
        "\
        attribute full = limited(level, 1.0);
        then if oven.temperature < 200.0 {
            assign oven.power := full;
        } else {
            assign oven.power := full * 0.1;
        }
",
        "\
        state idle {
            entry action switchOff : SwitchOff {
                inout oven = target;
            }
        }
",
        "\
        assign oven.warmUp := oven.warmUp + (oven.warmUp * 0.1) [s];
        then if oven.warmUp > 3.0 [s] {
            assign oven.warmUp := 3.0 [s];
        }
",
        "        transition first warmUp accept after target.warmUp then veryHot;\n",
        "        transition first veryHot accept when target.temperature >= 250.0 then idle;\n",
        "        transition first veryHot accept after 60.0 [s] then idle;\n",
        "\
        transition first idle accept payload : Start if payload.level > 0.0 do action countStart : CountStart {
            inout oven = target;
            in level = payload.level;
            in extra = target.temperature * 0.0;
        } then warmUp;
",
    ] {
        assert!(text.contains(part), "{part}\nis not in\n{text}");
    }
    reads_back(&text);
}

/// The text is valid SysML, and reading it gives the same model.
fn reads_back(text: &str) {
    let report =
        sysml_analyze::validate::validate_sysml_units(&[("oven.sysml".into(), text.into())]);
    assert!(report.valid, "{:#?}", report);
    let lifted = sysml_lift::lift_sysml_units(&[("oven.sysml".into(), text.into())]);
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    assert_eq!(sysml_emit::emit_model(&lifted.model), text);
}

#[sysml::package(name = "Valve")]
#[sysml::import("ScalarValues::*")]
pub mod valve {
    use super::*;

    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Valve {
        #[sysml::attr(dimensionless)]
        pub resets: u32,
    }

    #[sysml::action]
    pub fn reset(valve: &mut Valve) {
        valve.resets = valve.resets + 1;
    }

    #[sysml::state(subject = Valve)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Flow {
        #[sysml::initial]
        #[sysml::exit(reset(subject))]
        #[sysml::entry(reset(subject))]
        #[sysml::transition(after = 1.0, effect = reset(subject), to = Open)]
        Shut,
        Open,
    }
}

/// Two usages in one state cannot have one name, whatever the order they are written in.
#[test]
fn one_action_may_run_on_entry_and_on_exit() {
    let text = sysml_emit::emit_model(&Model::new(vec![valve::sysml_package()]));
    for part in [
        "entry action reset : Reset {",
        "exit action reset2 : Reset {",
        "do action reset : Reset {",
    ] {
        assert!(text.contains(part), "{part} is not in\n{text}");
    }
    reads_back(&text);
    let mut valve = valve::Valve::default();
    let mut flow = Machine::<valve::Flow>::start(0.0, &mut valve);
    flow.advance(1.0, &mut valve);
    assert_eq!((flow.state(), valve.resets), (valve::Flow::Open, 3));
}
