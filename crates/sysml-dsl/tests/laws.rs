//! A law in Rust: rustc checks the feature it moves, the simulation integrates it and the SysML
//! says what it is. The names are those of the model where Rust uses others.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use sysml_dsl::ir::Model;
use sysml_emit::emit_model;

#[sysml_dsl::sysml::package(name = "Tank")]
mod tank {
    use sysml_dsl::prelude::*;

    #[sysml::part]
    #[derive(Debug, Clone)]
    pub struct Boiler {
        #[sysml::attr(name = "temperature", unit = "K")]
        pub temperature_k: Quantity<f64>,
        #[sysml::attr(name = "losses", unit = "W/K")]
        pub losses_w_per_k: f64,
        #[sysml::attr(unit = "J/K")]
        pub capacity: f64,
        #[sysml::attr(name = "patience", unit = "s")]
        pub patience_s: f64,
        #[sysml::attr(name = "isHot")]
        pub hot: bool,
    }

    /// The heater warms, the walls cool.
    #[sysml::calc(rate_of = Boiler::temperature_k)]
    pub fn heating(boiler: &Boiler, power: f64, room: f64) -> f64 {
        let loss = boiler.losses_w_per_k * (boiler.temperature_k.value() - room);
        (power - loss) / boiler.capacity
    }

    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Level {
        #[default]
        Low,
        #[sysml::name = "full"]
        High,
    }

    #[sysml::item]
    #[derive(Debug, Clone)]
    pub struct KnobTurned {
        #[sysml::attr]
        pub to: Level,
        #[sysml::attr(unit = "s")]
        pub power: f64,
    }

    /// `event` and `to` are words of SysML.
    #[sysml::action]
    pub fn turn(event: &KnobTurned, boiler: &mut Boiler) {
        if event.to == Level::High {
            boiler.patience_s = event.power;
        } else if event.to == Level::Low {
            boiler.patience_s = 0.0;
        }
    }

    #[sysml::action]
    pub fn check(boiler: &mut Boiler) {
        boiler.hot = boiler.temperature_k.value() > 350.0;
    }

    #[sysml::state(subject = Boiler)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BoilerState {
        #[sysml::transition(after = subject.patience_s, guard = subject.hot, to = Ready)]
        #[sysml::during(check(subject))]
        Heating,
        Ready,
    }
}

use tank::{heating_step, Boiler};

fn boiler() -> Boiler {
    Boiler {
        temperature_k: sysml_dsl::Quantity::new(300.0, "K"),
        losses_w_per_k: 2.0,
        capacity: 100.0,
        patience_s: 10.0,
        hot: false,
    }
}

#[test]
fn a_law_is_integrated() {
    let mut one = boiler();
    heating_step(&mut one, 200.0, 300.0, 50.0);
    // Steady at 300 + 200 / 2 = 400 K, time constant 100 / 2 = 50 s.
    let exact = 400.0 - 100.0 * (-1.0f64).exp();
    assert!((one.temperature_k.value() - exact).abs() < 1e-9);
    let mut many = boiler();
    for _ in 0..500 {
        heating_step(&mut many, 200.0, 300.0, 0.1);
    }
    assert!((many.temperature_k.value() - exact).abs() < 1e-8);
}

#[test]
fn enum_values_and_words_of_sysml() {
    let mut b = boiler();
    let to = tank::Level::High;
    tank::turn(&tank::KnobTurned { to, power: 7.0 }, &mut b);
    assert_eq!(b.patience_s, 7.0);
    let to = tank::Level::Low;
    tank::turn(&tank::KnobTurned { to, power: 7.0 }, &mut b);
    assert_eq!(b.patience_s, 0.0);
}

#[test]
fn the_model_has_the_law_and_its_own_names() {
    let text = emit_model(&Model::new(vec![tank::sysml_package()]));
    if let Ok(path) = std::env::var("LAWS_OUT") {
        std::fs::write(path, &text).unwrap();
    }
    for line in [
        "@LawMetadata::RateOf { feature = \"Boiler::temperature\"; }",
        "in boiler : Boiler;",
        "attribute loss = boiler.losses * (boiler.temperature - room);",
        "assign boiler.isHot := boiler.temperature > 350.0;",
        "after target.patience",
        "if 'event'.'to' == Level::full {",
        "if 'event'.'to' == Level::low {",
        "assign boiler.patience := 'event'.power;",
        "if target.isHot",
        "library package LawMetadata {",
    ] {
        assert!(text.contains(line), "missing `{line}` in:\n{text}");
    }
}
