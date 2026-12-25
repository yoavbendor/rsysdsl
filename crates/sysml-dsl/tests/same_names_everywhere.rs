//! Two packages with the same names for definitions of every kind. The first refers to those of
//! the second in every way there is: what the Rust code names is what the model means.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Left")]
#[sysml::import("ScalarValues::*")]
pub mod left {
    use super::*;

    /// How fast.
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub enum Mode {
        #[default]
        Slow,
        Fast,
    }

    /// Said by a fan.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Beep {
        #[sysml::attr(default = 1.0, dimensionless)]
        pub volume: f64,
    }

    /// Where beeps leave.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Speaker {
        #[sysml::out_item]
        pub beep: Beep,
    }

    /// How beeps travel.
    #[sysml::interface]
    #[derive(Debug, Clone, Copy)]
    pub struct Wire {
        #[sysml::end]
        pub from: Speaker,
        #[sysml::end]
        pub to: Conjugated<Speaker>,
    }

    /// More of it.
    #[sysml::calc]
    pub fn scale(x: f64) -> f64 {
        x * 1.0
    }

    /// Moves air.
    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Fan {
        #[sysml::attr(default = 1.0, dimensionless)]
        pub speed: f64,
    }

    /// Changes the speed.
    #[sysml::action]
    pub fn stop(fan: &mut Fan) {
        fan.speed = 1.0;
    }

    /// Turns.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Spin {}

    /// Is quiet.
    #[sysml::requirement(id = "L-1")]
    #[sysml::subject(ty = Fan)]
    #[sysml::require_constraint(speed <= limit)]
    pub struct Quiet {
        #[sysml::attr(default = 1.0, dimensionless)]
        pub speed: f64,
        #[sysml::attr(default = 2.0, dimensionless)]
        pub limit: f64,
    }

    /// What the fan does.
    #[sysml::state(subject = Fan)]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Running {
        #[sysml::initial]
        #[sysml::transition(on = Beep, to = On)]
        Off,
        On,
    }

    /// A louder beep.
    #[sysml::item]
    #[sysml::specializes(crate::right::Beep)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct LoudBeep {}

    /// Carries a beep.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Horn {
        #[sysml::out_item]
        pub beep: crate::right::Beep,
    }

    /// Between two speakers.
    #[sysml::interface]
    #[derive(Debug, Clone, Copy)]
    pub struct Cable {
        #[sysml::end]
        pub from: crate::right::Speaker,
        #[sysml::end]
        pub to: Conjugated<crate::right::Speaker>,
    }

    /// Twice the scale.
    #[sysml::calc]
    pub fn double(x: f64) -> f64 {
        crate::right::scale(x) * 2.0
    }

    /// Both scales.
    #[sysml::calc]
    pub fn sum(x: f64) -> f64 {
        crate::right::scale(x) + scale(x)
    }

    /// Sets the speed and says so.
    #[sysml::action]
    pub fn announce(
        fan: &mut crate::right::Fan,
        mode: crate::right::Mode,
        speaker: &mut impl Receives<crate::right::Beep>,
    ) {
        fan.speed = crate::right::scale(1.0);
        if mode == crate::right::Mode::Fast {
            speaker.send(crate::right::Beep { volume: 3.0 });
        }
        crate::right::stop(fan);
    }

    /// A quieter one.
    #[sysml::requirement(id = "L-2")]
    #[sysml::subject(ty = crate::right::Fan)]
    #[sysml::specializes(crate::right::Quiet)]
    #[sysml::require_constraint(loudness <= 2.0)]
    pub struct Silent {
        #[sysml::attr(default = 1.0, dimensionless)]
        pub loudness: f64,
    }

    /// What the other fan does.
    #[sysml::state(subject = crate::right::Fan)]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Blowing {
        #[sysml::initial]
        #[sysml::entry(crate::right::stop(subject))]
        #[sysml::transition(on = crate::right::Beep, effect = crate::right::stop(subject), to = On)]
        Off,
        On,
    }

    /// A kind of the other fan.
    #[sysml::part]
    #[sysml::specializes(crate::right::Fan)]
    #[sysml::satisfy(crate::right::Quiet)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct QuietFan {}

    /// Fans of both packages.
    #[sysml::part]
    #[sysml::perform(spin: crate::right::Spin)]
    #[sysml::connect(interface = crate::right::Wire, name = "wire", from = horn, to = ear)]
    #[derive(Debug, Clone, Default)]
    pub struct Cabinet {
        #[sysml::part]
        pub theirs: crate::right::Fan,
        #[sysml::part]
        pub many: Vec<crate::right::Fan>,
        #[sysml::part]
        pub ours: Fan,
        #[sysml::port]
        pub horn: crate::right::Speaker,
        #[sysml::port]
        pub ear: Conjugated<crate::right::Speaker>,
        #[sysml::item]
        pub beep: crate::right::Beep,
        #[sysml::attr(default = crate::right::Mode::Fast)]
        pub mode: crate::right::Mode,
    }
}

#[sysml::package(name = "Right")]
#[sysml::import("ScalarValues::*")]
pub mod right {
    use super::*;

    /// How fast.
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub enum Mode {
        #[default]
        Slow,
        Fast,
    }

    /// Said by a fan.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Beep {
        #[sysml::attr(default = 100.0, dimensionless)]
        pub volume: f64,
    }

    /// Where beeps leave.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Speaker {
        #[sysml::out_item]
        pub beep: Beep,
    }

    /// How beeps travel.
    #[sysml::interface]
    #[derive(Debug, Clone, Copy)]
    pub struct Wire {
        #[sysml::end]
        pub from: Speaker,
        #[sysml::end]
        pub to: Conjugated<Speaker>,
    }

    /// More of it.
    #[sysml::calc]
    pub fn scale(x: f64) -> f64 {
        x * 100.0
    }

    /// Moves air.
    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Fan {
        #[sysml::attr(default = 100.0, dimensionless)]
        pub speed: f64,
    }

    /// Changes the speed.
    #[sysml::action]
    pub fn stop(fan: &mut Fan) {
        fan.speed = 100.0;
    }

    /// Turns.
    #[sysml::action]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Spin {}

    /// Is quiet.
    #[sysml::requirement(id = "R-1")]
    #[sysml::subject(ty = Fan)]
    #[sysml::require_constraint(speed <= limit)]
    pub struct Quiet {
        #[sysml::attr(default = 1.0, dimensionless)]
        pub speed: f64,
        #[sysml::attr(default = 2.0, dimensionless)]
        pub limit: f64,
    }

    /// What the fan does.
    #[sysml::state(subject = Fan)]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Running {
        #[sysml::initial]
        #[sysml::transition(on = Beep, to = On)]
        Off,
        On,
    }
}

fn text() -> String {
    sysml_emit::emit_model(&Model::new(vec![
        left::sysml_package(),
        right::sysml_package(),
    ]))
}

#[test]
fn each_reference_means_what_the_rust_code_names() {
    let text = text();
    for line in [
        "item def LoudBeep :> Right::Beep {",
        "out item beep : Right::Beep;",
        "end 'from' : Right::Speaker;",
        "end 'to' : ~Right::Speaker;",
        "return result : Real = Right::scale(x) * 2.0;",
        "return result : Real = Right::scale(x) + scale(x);",
        "inout fan : Right::Fan;",
        "in mode : Right::Mode;",
        "assign fan.speed := Right::scale(1.0);",
        "if mode == Right::Mode::fast {",
        "send new Right::Beep(volume = 3.0) to speaker;",
        "then action stop : Right::Stop {",
        "requirement def <'L-2'> Silent :> Right::Quiet {",
        "subject 'subject' : Right::Fan;",
        "ref part target : Right::Fan;",
        "entry action stop : Right::Stop {",
        "accept payload : Right::Beep do action stop : Right::Stop {",
        "part def QuietFan :> Right::Fan {",
        "satisfy requirement : Right::Quiet;",
        "attribute mode : Right::Mode default Right::Mode::fast;",
        "part theirs : Right::Fan;",
        "part many[*] : Right::Fan;",
        "part ours : Fan;",
        "port horn : Right::Speaker;",
        "port ear : ~Right::Speaker;",
        "item beep : Right::Beep;",
        "perform action spin : Right::Spin;",
        "interface wire : Right::Wire connect horn to ear;",
    ] {
        assert!(text.contains(line), "`{line}` is not in\n{text}");
    }
}

/// Nothing in it can mean two definitions, and a reader finds the same ones.
#[test]
fn the_checks_and_a_reader_agree() {
    let model = Model::new(vec![left::sysml_package(), right::sysml_package()]);
    let names = sysml_ir::scope::unique_names(&model);
    assert_eq!(names.ambiguous, Vec::<String>::new());
    let audit = sysml_emit::audit_model_with_stdlib("fans", &model, None, None, true);
    assert_eq!(audit.validation_errors, 0, "{audit:#?}");
}
