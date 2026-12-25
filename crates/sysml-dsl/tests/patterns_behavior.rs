//! The PATTERNS.md Pattern 12 snippet compiles here, runs as documented and passes the strict
//! OMG audit. Its text is checked against PATTERNS.md so the two cannot drift apart.

use sysml_dsl::prelude::*;

// --- BEGIN PATTERN 12 ---
#[sysml::package(name = "KettleModel")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kettle_model {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct StartPressed {
        #[sysml::attr(unit = "K")]
        pub wanted: f64,
    }

    /// Tells the display that the water is ready.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Ready {
        #[sysml::attr(unit = "K")]
        pub temperature: f64,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    #[sysml::exhibit(name = "mode", state = KettleMode)]
    pub struct Kettle {
        #[sysml::attr(default = 293.0, unit = "K")]
        pub temperature: f64,
        #[sysml::attr(default = 373.0, unit = "K")]
        pub target: f64,
        #[sysml::attr(default = 0.0, unit = "W")]
        pub heater_power: f64,
        #[sysml::attr(default = 4200.0, unit = "J/K")]
        pub heat_capacity: f64,
        #[sysml::attr(default = 300.0, unit = "s")]
        pub longest_heating: f64,
    }

    /// How fast the water warms, in K/s. The simulator integrates it.
    #[sysml::calc(rate_of = Kettle::temperature)]
    pub fn warming(kettle: &Kettle, losses: f64) -> f64 {
        (kettle.heater_power - losses) / kettle.heat_capacity
    }

    #[sysml::action]
    pub fn heat(kettle: &mut Kettle, wanted: f64) {
        kettle.target = wanted;
        kettle.heater_power = 2000.0;
    }

    #[sysml::action]
    pub fn stop(kettle: &mut Kettle) {
        kettle.heater_power = 0.0;
    }

    /// An action may send events; who receives them is a parameter.
    #[sysml::action]
    pub fn announce(kettle: &mut Kettle, display: &mut (impl Receives<Ready> + ?Sized)) {
        if kettle.temperature >= kettle.target {
            display.send(Ready {
                temperature: kettle.temperature,
            });
        }
    }

    #[sysml::state(subject = Kettle)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum KettleMode {
        #[sysml::initial]
        #[sysml::entry(stop(subject))]
        #[sysml::transition(on = StartPressed, effect = heat(subject, event.wanted), to = Heating)]
        Off,
        #[sysml::exit(stop(subject))]
        #[sysml::transition(when = subject.temperature >= subject.target, to = Off)]
        #[sysml::transition(after = subject.longest_heating, to = Fault)]
        Heating,
        Fault,
    }
}
// --- END PATTERN 12 ---

use kettle_model::*;

#[test]
fn pattern12_snippet_matches_patterns_md() {
    let snippet = include_str!("patterns_behavior.rs")
        .split("// --- BEGIN PATTERN 12 ---\n")
        .nth(1)
        .and_then(|s| s.split("// --- END PATTERN 12 ---").next())
        .unwrap();
    let doc = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    assert!(
        doc.contains(snippet.trim()),
        "PATTERNS.md Pattern 12 differs from the compiled snippet"
    );
}

#[test]
fn pattern12_audits_strict() {
    let model = Model::new(vec![kettle_model::sysml_package()]);
    let audit = sysml_analyze::audit_model_with_stdlib("kettle", &model, None, None, true);
    let text = sysml_emit::emit_model(&model);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}

/// The run that Pattern 12 describes.
#[test]
fn pattern12_heats_and_stops() {
    let mut kettle = Kettle::default();
    let mut mode = Machine::<KettleMode>::start(0.0, &mut kettle);
    assert!(mode
        .dispatch(0.0, &StartPressed { wanted: 333.0 }, &mut kettle)
        .moved());
    let mut now = 0.0;
    while mode.state() == KettleMode::Heating {
        now += 1.0;
        warming_step(&mut kettle, 100.0, 1.0);
        mode.advance(now, &mut kettle);
    }
    // 40 K * 4200 J/K / 1900 W = 88.4 s.
    assert_eq!(
        (mode.state(), now, kettle.heater_power),
        (KettleMode::Off, 89.0, 0.0)
    );
    let mut seen = Display::default();
    announce(&mut kettle, &mut seen);
    assert_eq!(seen.0, 1);

    // Too much is lost: the time limit ends the heating.
    mode.dispatch(100.0, &StartPressed { wanted: 373.0 }, &mut kettle);
    assert_eq!(mode.deadline_s(&kettle), Some(400.0));
    assert!(mode.advance(400.0, &mut kettle).moved());
    assert_eq!(
        (mode.state(), kettle.heater_power),
        (KettleMode::Fault, 0.0)
    );
}

#[derive(Default)]
struct Display(u32);
impl Receives<Ready> for Display {
    fn send(&mut self, _: Ready) {
        self.0 += 1;
    }
}
