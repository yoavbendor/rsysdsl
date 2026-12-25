// Not a test by itself: the frame of the program that `agreement.rs` writes.
#![allow(dead_code, unused, clippy::all)]
use std::collections::BTreeMap;
use sysml_dsl::ir::Model;
use sysml_dsl::prelude::*;
use sysml_analyze::expr_eval::{EvalError, Evaluator, Scope, Value};

#[sysml::package(name = "M")]
mod m {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy)]
    pub struct Event {
        #[sysml::attr(unit = "kg")]
        pub load: Quantity<f64>,
        #[sysml::attr(unit = "s")]
        pub wait: f64,
        #[sysml::attr(dimensionless)]
        pub share: f64,
        #[sysml::attr]
        pub on: bool,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Subject {
        #[sysml::attr(unit = "g")]
        pub limit: f64,
        #[sysml::attr(unit = "min")]
        pub delay: Quantity<f64>,
        #[sysml::attr(dimensionless)]
        pub gain: f64,
    }

// MODEL
}

#[derive(Debug, Clone, Copy)]
struct Point {
    load: f64,
    limit: f64,
    wait: f64,
    delay: f64,
    share: f64,
    gain: f64,
    steps: u32,
    count: u32,
    on: bool,
}

impl Point {
    fn event(&self) -> m::Event {
        m::Event { load: Quantity::new(self.load, "kg"), wait: self.wait, share: self.share, on: self.on }
    }
    fn subject(&self) -> m::Subject {
        m::Subject { limit: self.limit, delay: Quantity::new(self.delay, "min"), gain: self.gain }
    }
}

/// The names of a point, as a constraint and as a guard have them.
struct Names(BTreeMap<String, Value>);

impl Names {
    fn of(p: &Point) -> Self {
        let mut names = BTreeMap::new();
        let numbers = [
            ("payload", "load", p.load, Some("kg")),
            ("target", "limit", p.limit, Some("g")),
            ("payload", "wait", p.wait, Some("s")),
            ("target", "delay", p.delay, Some("min")),
            ("payload", "share", p.share, None),
            ("target", "gain", p.gain, None),
        ];
        for (root, name, value, unit) in numbers {
            names.insert(name.to_string(), Value::number(value, unit));
            names.insert(format!("{root}.{name}"), Value::number(value, unit));
            // What a calc calls them.
            let root = if root == "payload" { "event" } else { "subject" };
            names.insert(format!("{root}.{name}"), Value::number(value, unit));
        }
        names.insert("on".to_string(), Value::Bool(Some(p.on), Vec::new()));
        names.insert("payload.on".to_string(), Value::Bool(Some(p.on), Vec::new()));
        names.insert("event.on".to_string(), Value::Bool(Some(p.on), Vec::new()));
        Self(names)
    }
}

impl Scope for Names {
    fn lookup(&self, path: &[String], _: &Evaluator<'_>) -> Option<Result<Value, EvalError>> {
        self.0.get(&path.join(".")).cloned().map(Ok)
    }
}

struct Tally<'m> {
    ev: Evaluator<'m>,
    points: Vec<Point>,
    compared: usize,
    /// Results that say something: a finite number that is not 0, or `true`.
    telling: usize,
    differ: usize,
}

impl Tally<'_> {
    fn differs(&mut self, what: &str, p: &Point, rust: String, sysml: String) {
        self.differ += 1;
        if self.differ <= 8 {
            println!("{what}\n  at {p:?}\n  Rust {rust}, SysML {sysml}");
        }
    }

    fn calc(&mut self, name: &str, run: impl Fn(&Point) -> f64) {
        let calc = self.ev.calc(name).unwrap();
        for p in self.points.clone() {
            let numbers = [p.load, p.delay, p.limit, p.wait, p.gain, p.share, p.steps as f64, p.count as f64];
            let mut args: Vec<Value> = numbers.iter().map(|&n| Value::number(n, None)).collect();
            args.push(Value::Bool(Some(p.on), Vec::new()));
            let (rust, sysml) = (run(&p), self.ev.call_calc(calc, args));
            self.compared += 1;
            self.telling += (rust.is_finite() && rust != 0.0) as usize;
            let same = |x: f64| x == rust || x.is_nan() && rust.is_nan();
            if !sysml.as_ref().ok().and_then(Value::as_f64).is_some_and(same) {
                self.differs(&format!("{calc:?}"), &p, format!("{rust}"), format!("{sysml:?}"));
            }
        }
    }

    /// A calc of the event and the subject.
    fn form(&mut self, name: &str, run: impl Fn(&m::Event, &m::Subject) -> f64) {
        let calc = self.ev.calc(name).unwrap();
        for p in self.points.clone() {
            let mut names = Names::of(&p);
            for local in &calc.locals {
                let value = self.ev.value_of(&local.expr, &names).unwrap_or_else(|e| panic!("{e:?} in {calc:?}"));
                names.0.insert(local.name.clone(), value);
            }
            let (rust, sysml) = (run(&p.event(), &p.subject()), self.ev.value_of(&calc.result_expr, &names));
            self.compared += 1;
            self.telling += (rust.is_finite() && rust != 0.0) as usize;
            let same = |x: f64| x == rust || x.is_nan() && rust.is_nan();
            if !sysml.as_ref().ok().and_then(Value::as_f64).is_some_and(same) {
                self.differs(&format!("{calc:?}"), &p, format!("{rust}"), format!("{sysml:?}"));
            }
        }
    }

    fn truth(&mut self, text: &str, run: impl Fn(&Point) -> bool) {
        for p in self.points.clone() {
            let (rust, sysml) = (run(&p), self.ev.value_of(&text.into(), &Names::of(&p)));
            self.compared += 1;
            self.telling += rust as usize;
            if sysml.as_ref().ok().and_then(Value::truth) != Some(rust) {
                self.differs(text, &p, format!("{rust}"), format!("{sysml:?}"));
            }
        }
    }
}

fn points() -> Vec<Point> {
    let values = [0.0, 1.0, -2.0, 0.5, 3.0, 1000.0, 7.25, -0.125, 1e-3, 2.0, 42.0];
    let mut n = 0;
    let mut next = |step: usize| {
        n += step;
        values[n % values.len()]
    };
    (0..24)
        .map(|i| Point {
            load: next(1),
            limit: next(3),
            wait: next(5),
            delay: next(2),
            share: next(7),
            gain: next(4 + i % 3),
            steps: (i % 5) as u32,
            count: (i * i % 7) as u32,
            on: i % 3 == 0,
        })
        .collect()
}

fn main() {
    let model = Model::new(vec![m::sysml_package()]);
    let mut t = Tally { ev: Evaluator::new(&model), points: points(), compared: 0, telling: 0, differ: 0 };
// CHECKS
    println!("{} results compared, {} telling, {} differ", t.compared, t.telling, t.differ);
    println!("{}", sysml_emit::emit_model(&model));
}
