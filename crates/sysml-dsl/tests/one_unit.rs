//! Formulas with two units: Rust converts the right side into the unit of the left one, and gets
//! what the SysML text says, where the numbers are quantities.

use sysml_analyze::expr_eval::{Evaluator, MapScope, Value};
use sysml_dsl::prelude::*;

#[sysml::package(name = "Bakery")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("ISQ::*")]
#[sysml::import("SI::*")]
pub mod bakery {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Loaded {
        #[sysml::attr(unit = "g")]
        pub load: f64,
        #[sysml::attr(unit = "g")]
        pub tray: Quantity<f64>,
        #[sysml::attr(unit = "g")]
        pub count: u32,
    }

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Report {
        #[sysml::attr(unit = "h")]
        pub remaining: f64,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    #[sysml::exhibit(name = "mode", state = OvenMode)]
    pub struct Oven {
        #[sysml::attr(default = 2.0, unit = "kg")]
        pub limit: f64,
        #[sysml::attr(default = 0.0, unit = "s")]
        pub remaining: f64,
        #[sysml::attr(default = 1.5, unit = "min")]
        pub program: f64,
        #[sysml::attr(default = 0.5, unit = "min", ty = "ISQ::DurationValue")]
        pub pause: Quantity<f64>,
        #[sysml::attr(default = 10.0, unit = "s")]
        pub warning: Quantity<f64>,
        #[sysml::attr(default = 1.0, unit = "kW")]
        pub power: f64,
        #[sysml::attr(default = 0.0, unit = "kJ")]
        pub heat: f64,
        #[sysml::attr(default = "wheat")]
        pub flour: &'static str,
    }

    #[sysml::requirement(id = "R-1")]
    #[sysml::require_constraint(load + 2.0 * tray <= limit && load != empty)]
    #[derive(Debug, Clone, Copy)]
    pub struct MaxLoad {
        #[sysml::attr(default = 1.0, unit = "kg")]
        pub load: Quantity<f64>,
        #[sysml::attr(default = 250.0, unit = "g")]
        pub tray: f64,
        #[sysml::attr(default = 2.0, unit = "kg")]
        pub limit: f64,
        #[sysml::attr(default = 125.0, unit = "g")]
        pub empty: Quantity<f64>,
    }

    #[sysml::requirement(id = "R-2")]
    #[sysml::require_constraint(mass <= 900.0)]
    #[derive(Debug, Clone, Copy)]
    pub struct LightShelf {
        #[sysml::attr(unit = "g", evidence)]
        pub mass: f64,
    }

    #[sysml::part]
    #[sysml::satisfy(req = LightShelf, id = "R-2", bind(mass = self.weight))]
    #[derive(Debug, Clone, Copy)]
    pub struct Shelf {
        #[sysml::attr(default = 0.95, unit = "kg")]
        pub weight: f64,
    }

    /// In minutes, as its first part.
    #[sysml::calc]
    pub fn duration(oven: &Oven) -> f64 {
        let seconds = oven.remaining;
        oven.program + seconds
    }

    /// In seconds: `duration` is converted.
    #[sysml::calc]
    pub fn longest(oven: &Oven, other: &Oven) -> f64 {
        let longer = (oven.remaining + duration(oven)).max(duration(other));
        if oven.remaining == other.program {
            longer
        } else {
            other.program * 2.0
        }
    }

    /// In kW. The oven wants kJ per second, which is the same.
    #[sysml::calc(rate_of = Oven::heat)]
    pub fn heating(oven: &Oven) -> f64 {
        oven.power
    }

    /// In kJ per minute.
    #[sysml::calc(rate_of = Oven::heat)]
    pub fn slow_heating(oven: &Oven) -> f64 {
        6.0 * (oven.heat + 10.0) / oven.program
    }

    /// In the unit that it is given.
    #[sysml::calc]
    pub fn half_of(time: f64) -> f64 {
        time * 0.5
    }

    /// In kJ: what `half_of` returns is in minutes here.
    #[sysml::calc]
    pub fn heat_until_ready(oven: &Oven) -> f64 {
        oven.heat + oven.power * half_of(oven.program)
    }

    #[sysml::action]
    pub fn start(oven: &mut Oven, extra: f64) {
        oven.remaining = oven.program;
        oven.remaining += oven.program + extra;
        oven.warning = Quantity::new(1.0, "min");
        if oven.remaining > oven.program {
            oven.pause = oven.pause + oven.warning;
        }
    }

    #[sysml::action]
    pub fn report(oven: &mut Oven, display: &mut (impl Receives<Report> + ?Sized)) {
        display.send(Report {
            remaining: oven.remaining,
        });
    }

    #[sysml::state(subject = Oven)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OvenMode {
        #[sysml::initial]
        #[sysml::transition(on = Loaded, guard = event.load + event.tray + event.count > subject.limit, to = Overloaded)]
        #[sysml::transition(on = Loaded, effect = start(subject, subject.pause + subject.warning), to = Baking)]
        Ready,
        #[sysml::transition(when = subject.remaining < subject.program, to = Ready)]
        #[sysml::transition(after = subject.program + subject.warning, to = Ready)]
        Baking,
        #[sysml::transition(after = subject.pause, to = Ready)]
        Overloaded,
    }
}

use bakery::*;

/// The last report.
#[derive(Default)]
struct Display(Option<Report>);

impl Receives<Report> for Display {
    fn send(&mut self, item: Report) {
        self.0 = Some(item);
    }
}

fn oven() -> Oven {
    Oven::default()
}

fn loaded(load: f64, tray: f64, count: u32) -> Loaded {
    Loaded {
        load,
        tray: Quantity::new(tray, "g"),
        count,
    }
}

#[test]
fn a_constraint_converts() {
    let of = |tray| MaxLoad {
        tray,
        ..MaxLoad::default()
    };
    assert!(of(250.0).evaluate());
    assert!(of(500.0).evaluate());
    assert!(!of(501.0).evaluate());
    let empty = MaxLoad {
        load: Quantity::new(0.125, "kg"),
        ..MaxLoad::default()
    };
    assert!(!empty.evaluate());
}

#[test]
fn a_calc_converts_and_says_its_unit() {
    let mut oven = oven();
    oven.remaining = 30.0;
    assert_eq!(duration(&oven), 2.0);
    let other = Oven {
        program: 0.5,
        ..oven
    };
    // 30 s + 2 min, against 1 min.
    assert_eq!(longest(&oven, &other), 150.0);
    let long = Oven {
        program: 9.0,
        remaining: 540.0,
        ..oven
    };
    assert_eq!(
        longest(&oven, &long),
        1080.0,
        "18 min in the unit of the first branch"
    );
}

#[test]
fn a_number_that_is_passed_keeps_its_unit() {
    let oven = oven();
    // 1 kW for 0.75 min.
    assert_eq!(heat_until_ready(&oven), 45.0);
}

#[test]
fn an_action_converts() {
    let mut oven = oven();
    start(&mut oven, 5.0);
    // 90 s, and then 1.5 min + 5 (a number without a unit).
    assert_eq!(oven.remaining, 480.0);
    assert_eq!((oven.warning.value, oven.warning.unit), (60.0, "s"));
    assert_eq!((oven.pause.value, oven.pause.unit), (1.5, "min"));
    let mut display = Display::default();
    report(&mut oven, &mut display);
    assert_eq!(display.0.unwrap().remaining, 480.0 / 3600.0);
}

#[test]
fn guards_and_times_convert() {
    let mut oven = oven();
    let mut mode = Machine::<OvenMode>::start(0.0, &mut oven);
    mode.dispatch(0.0, &loaded(1500.0, 400.0, 200), &mut oven);
    assert_eq!(mode.state(), OvenMode::Overloaded);
    // A pause of half a minute.
    mode.advance(29.0, &mut oven);
    assert_eq!(mode.state(), OvenMode::Overloaded);
    mode.advance(30.0, &mut oven);
    assert_eq!(mode.state(), OvenMode::Ready);
    mode.dispatch(30.0, &loaded(1500.0, 400.0, 100), &mut oven);
    assert_eq!(mode.state(), OvenMode::Baking);
    // 90 s, 1.5 min, and 0.5 min + 10 s.
    assert!((oven.remaining - 220.0).abs() < 1e-9, "{}", oven.remaining);
    // 1.5 min + 60 s.
    mode.advance(179.0, &mut oven);
    assert_eq!(mode.state(), OvenMode::Baking);
    mode.advance(180.0, &mut oven);
    assert_eq!(mode.state(), OvenMode::Ready);
}

#[test]
fn a_law_changes_its_feature_in_the_unit_of_the_feature() {
    let mut oven = oven();
    heating_step(&mut oven, 10.0);
    assert!((oven.heat - 10.0).abs() < 1e-9, "{}", oven.heat);
    oven.heat = 0.0;
    slow_heating_step(&mut oven, 0.001);
    // 40 kJ per minute.
    assert!(
        (oven.heat - 0.001 * 40.0 / 60.0).abs() < 1e-7,
        "{}",
        oven.heat
    );
}

/// The text has the formulas as they were written, and means the same.
#[test]
fn the_sysml_text_has_no_factors() {
    let model = Model::new(vec![bakery::sysml_package()]);
    let text = sysml_emit::emit_model(&model);
    for formula in [
        "load + 2.0 * tray <= limit and load != empty",
        "oven.program + seconds",
        "assign oven.remaining := oven.program;",
        "payload.load + payload.tray + payload.count > target.limit",
        "accept after (target.program + target.warning) [min] then ready",
        "accept after target.pause then ready",
        "accept when target.remaining < target.program then ready",
    ] {
        assert!(text.contains(formula), "{formula}\n{text}");
    }
    let audit = sysml_analyze::audit_model_with_stdlib("bakery", &model, None, None, true);
    let found = |rule: &str| audit.findings.iter().any(|f| f.rule == rule);
    let findings = &audit.findings;
    assert!(!found("requirement-evaluation-error"), "{findings:?}");
    assert!(!found("openmbee:semantics"), "{findings:?}");
    // The shelf of 0.95 kg is too heavy.
    assert!(found("requirement-fails"), "{findings:?}");

    let evaluator = Evaluator::new(&model);
    let mut scope = MapScope::default();
    for (name, value, unit) in [
        ("load", 1.0, "kg"),
        ("tray", 501.0, "g"),
        ("limit", 2.0, "kg"),
        ("empty", 125.0, "g"),
    ] {
        let value = Value::number(value, Some(unit));
        scope.0.insert(name.into(), value);
    }
    let formula = &MaxLoad::requirement_def().require_constraints[0];
    let value = evaluator.value_of(formula, &scope).unwrap();
    assert_eq!(value.truth(), Some(false));
}
