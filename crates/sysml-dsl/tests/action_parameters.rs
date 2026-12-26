//! What is said of a parameter of an action is in the model, as it is for any other attribute.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Heating")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[allow(dead_code)]
pub mod heating {
    use super::*;

    /// Water.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Water {}

    /// How hard to heat.
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub enum Level {
        #[default]
        Low,
        High,
    }

    /// Heats the water.
    #[sysml::action]
    #[derive(Debug, Clone, Default)]
    pub struct Heat {
        /// How long it takes.
        #[sysml::attr(default = 25.0, unit = "s")]
        pub shot_time: f64,
        #[sysml::in_param(value = 93.0, unit = "°C")]
        pub limit: f64,
        #[sysml::attr(default = Level::High)]
        pub level: Level,
        #[sysml::attr(default = 2, dimensionless)]
        pub cups: u32,
        #[sysml::in_param]
        #[sysml::attr(unit = "W", tbd_value = "not in the source")]
        pub power: f64,
        #[sysml::attr(default = 3.0, unit = "bar", custom_unit = "the source uses it")]
        pub pressure: f64,
        /// What comes in.
        pub water: Option<Water>,
        #[sysml::out_param]
        pub plain: f64,
    }

    /// Counts.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Counter {
        #[sysml::attr(default = 0.0, dimensionless)]
        pub count: f64,
    }

    /// Adds to the counter.
    #[sysml::action]
    pub fn add(
        counter: &mut Counter,
        /// How much at once.
        #[sysml::attr(default = 1.0, dimensionless)]
        step: f64,
    ) {
        counter.count += step;
    }

    /// A timer.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Timer {
        #[sysml::attr(default = 1.0, unit = "min")]
        pub minutes: f64,
    }

    /// Adds seconds.
    #[sysml::action]
    pub fn extend(timer: &mut Timer, #[sysml::attr(default = 30.0, unit = "s")] more: f64) {
        timer.minutes += more;
    }

    /// The machine.
    #[sysml::part]
    #[sysml::perform(heat: Heat)]
    #[derive(Debug, Clone, Default)]
    pub struct Machine {}
}

fn model() -> Model {
    Model::new(vec![heating::sysml_package()])
}

#[test]
fn values_units_and_descriptions_are_written() {
    let text = sysml_emit::emit_model(&model());
    println!("{text}");
    for line in [
        "in shotTime : Real default 25.0 [s] {",
        "doc /* How long it takes. */",
        "in limit : Real = 93.0 [",
        "in level : Level default Level::",
        "in cups : Integer default 2;",
        "in power : Real {",
        "in pressure : Real default 3.0 [",
        "in water : Water[0..1] {",
        "doc /* What comes in. */",
        "out plain : Real;",
        "inout counter : Counter;",
        "in step : Real default 1.0 {",
        "doc /* How much at once. */",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    let audit = sysml_analyze::audit_model_with_stdlib("heating", &model(), None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}

#[test]
fn an_open_value_is_in_the_ledger() {
    let open: Vec<_> = sysml_ir::tbd::collect_tbd_ledger(&model())
        .into_iter()
        .map(|e| e.element)
        .collect();
    assert_eq!(open, ["Heating::Heat::power", "Heating::Heat::pressure"]);
}

/// The default is what the model says; a call still gives its own value.
#[test]
fn a_function_with_a_described_parameter_runs() {
    let mut counter = heating::Counter::default();
    heating::add(&mut counter, 2.0);
    assert_eq!(counter.count, 2.0);
}

/// The unit that a parameter declares is the one that the formula converts from.
#[test]
fn a_declared_unit_is_converted() {
    let mut timer = heating::Timer { minutes: 1.0 };
    heating::extend(&mut timer, 30.0);
    assert_eq!(timer.minutes, 1.5);
}

/// Text to Rust and back: nothing is lost, and nothing is reported as lost.
#[test]
fn the_text_can_be_lifted() {
    let source = sysml_emit::emit_model(&model());
    let report = sysml_lift::lift_sysml_source("m.sysml", &source);
    assert!(report.unsupported.is_empty(), "{:#?}", report.unsupported);
    let written = sysml_emit::emit_model(&report.model);
    assert_eq!(written, source);
}
