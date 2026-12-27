//! The macros write each expression twice: as Rust, which runs, and as SysML, which people read and
//! the audit evaluates. This test writes hundreds of random ones, compiles them, and compares what
//! Rust computes with what the SysML evaluator makes of the text, on many inputs.
//!
//! `AGREEMENT_SEED` and `AGREEMENT_COUNT` choose other expressions and more of them.

mod common;

use std::fmt::Write;

use sysml_analyze::expr_eval::{Evaluator, Value};

/// What an expression is. The macros refuse sums and comparisons of two dimensions, so the generator
/// has to know them. Masses are in kg and g, times in s and min.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Mass,
    Time,
    Ratio,
}
use Kind::*;
const KINDS: [Kind; 3] = [Mass, Time, Ratio];

/// Where an expression stands: other names, and in a calc more things are allowed.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// A calc of plain numbers.
    Calc,
    /// A calc of the event and the subject, whose fields have units.
    Form,
    Constraint,
    Guard,
}

impl Place {
    fn is_calc(self) -> bool {
        matches!(self, Place::Calc | Place::Form)
    }
}

/// How strongly the outermost operator of a text binds, as in Rust.
const ANY: u8 = 0;
const OR: u8 = 1;
const AND: u8 = 2;
const COMPARE: u8 = 3;
const SUM: u8 = 4;
const PRODUCT: u8 = 5;
const SIGN: u8 = 6;
const ATOM: u8 = 7;

struct Gen {
    state: u64,
    place: Place,
    /// `let`s of the calc so far.
    locals: Vec<(String, Kind)>,
    /// How many calcs there are to call.
    calcs: usize,
}

type Text = (String, u8);

impl Gen {
    /// A number below `n` (splitmix64).
    fn below(&mut self, n: usize) -> usize {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    /// `e` as an operand that has to bind at least like `min`.
    fn operand(&self, (e, binds): Text, min: u8) -> String {
        match binds < min {
            true => format!("({e})"),
            false => e,
        }
    }

    fn field(&mut self, event: &[&str], subject: &[&str]) -> Text {
        let all = [event, subject].concat();
        let name = self.pick(&all);
        let text = match self.place {
            Place::Guard if event.contains(&name) => format!("event.{name}"),
            Place::Guard => format!("subject.{name}"),
            Place::Form if event.contains(&name) => match name {
                "load" => "event.load.value()".to_string(),
                _ => format!("event.{name}"),
            },
            Place::Form if name == "delay" => "subject.delay.value()".to_string(),
            Place::Form => format!("subject.{name}"),
            _ => name.to_string(),
        };
        (text, ATOM)
    }

    fn leaf(&mut self, kind: Kind) -> Text {
        let locals: Vec<String> = self
            .locals
            .iter()
            .filter(|l| l.1 == kind)
            .map(|l| l.0.clone())
            .collect();
        if !locals.is_empty() && self.below(2) == 0 {
            return (locals[self.below(locals.len())].clone(), ATOM);
        }
        // A number has no unit: `2.0 * share` is no mass.
        if kind == Ratio && self.below(4) == 0 {
            let literal = self.pick(&["0.5", "2.0", "3.0", "1e-3", "7.25", "1000.0", "0.0"]);
            // `(0.5).round()` needs to know the type.
            let ty = if self.place.is_calc() { "_f64" } else { "" };
            return (format!("{literal}{ty}"), ATOM);
        }
        match kind {
            Mass => self.field(&["load"], &["limit"]),
            Time => self.field(&["wait"], &["delay"]),
            Ratio if !self.place.is_calc() && self.below(4) == 0 => {
                (self.pick(&["2", "10"]).into(), ATOM)
            }
            Ratio if self.place == Place::Calc && self.below(3) == 0 => (
                self.pick(&["(count as f64)", "((count + 2 * steps) as f64)"])
                    .into(),
                ATOM,
            ),
            Ratio => self.field(&["share"], &["gain"]),
        }
    }

    fn number(&mut self, kind: Kind, depth: usize) -> Text {
        if depth == 0 {
            return self.leaf(kind);
        }
        let d = depth - 1;
        match self.below(12) {
            0 | 1 => {
                let op = self.pick(&["+", "-"]);
                let l = self.number(kind, d);
                let r = self.number(kind, d);
                self.infix(l, op, r, SUM)
            }
            2 | 3 => {
                let (l, r) = match self.below(2) {
                    0 => (self.number(kind, d), self.number(Ratio, d)),
                    _ => (self.number(Ratio, d), self.number(kind, d)),
                };
                self.infix(l, "*", r, PRODUCT)
            }
            4 => {
                let (l, r) = (self.number(kind, d), self.number(Ratio, d));
                self.infix(l, "/", r, PRODUCT)
            }
            5 if kind == Ratio => {
                let of = KINDS[self.below(3)];
                let (l, r) = (self.number(of, d), self.number(of, d));
                self.infix(l, "/", r, PRODUCT)
            }
            6 => {
                let e = self.number(kind, d);
                (format!("-{}", self.operand(e, SIGN)), SIGN)
            }
            7 | 8 => {
                let c = self.truth(d);
                let (a, b) = (self.number(kind, d), self.number(kind, d));
                let (a, b) = (self.plain(a), self.plain(b));
                let otherwise = match b.0.starts_with("if ") {
                    true => b.0,
                    false => format!("{{ {} }}", b.0),
                };
                (format!("if {} {{ {} }} else {otherwise}", c.0, a.0), ANY)
            }
            9 | 10 if self.place != Place::Constraint => self.function(kind, d),
            _ => self.leaf(kind),
        }
    }

    /// In guards and constraints a field can be a `Quantity`, which rustc does not let stand beside a
    /// `f64` in the branches of an `if` and around `==`. A product is always a `f64`.
    fn plain(&mut self, e: Text) -> Text {
        match !self.place.is_calc() && e.1 == ATOM {
            true => (format!("1.0 * {}", e.0), PRODUCT),
            false => e,
        }
    }

    fn infix(&mut self, l: Text, op: &str, r: Text, binds: u8) -> Text {
        let l = self.operand(l, binds);
        // Rust reads `a * if c { b } else { d } + e` without parentheses.
        let r = match r.1 == ANY && self.below(2) == 0 {
            true => r.0,
            false => self.operand(r, binds + 1),
        };
        (format!("{l} {op} {r}"), binds)
    }

    /// What a constraint cannot do: call a method, and in a calc another calc.
    fn function(&mut self, kind: Kind, d: usize) -> Text {
        let e = self.number(kind, d);
        let of = self.operand(e, ATOM);
        let text = match self.below(6) {
            0 | 1 => {
                let (method, other) = (self.pick(&["min", "max"]), self.number(kind, d));
                format!("{of}.{method}({})", other.0)
            }
            2 if kind == Ratio => format!("{of}.floor()"),
            3 if kind == Ratio => format!("{of}.abs().sqrt()"),
            4 if kind == Ratio => format!("{of}.round()"),
            5 if self.calcs > 0 && self.place == Place::Calc => {
                let i = self.below(self.calcs.min(40));
                format!(
                    "calc_{i}({}, delay, limit, wait, gain, share, steps, count, on)",
                    of
                )
            }
            _ => format!("{of}.abs()"),
        };
        (text, ATOM)
    }

    fn truth(&mut self, depth: usize) -> Text {
        if depth > 0 {
            let d = depth - 1;
            match self.below(8) {
                0 | 1 => {
                    let (l, r) = (self.truth(d), self.truth(d));
                    return self.logic(l, "&&", r, AND);
                }
                2 | 3 => {
                    let (l, r) = (self.truth(d), self.truth(d));
                    return self.logic(l, "||", r, OR);
                }
                4 => {
                    let e = self.truth(d);
                    return (format!("!{}", self.operand(e, SIGN)), SIGN);
                }
                5 => return self.field(&["on"], &["on"]),
                _ => {}
            }
        }
        let kind = KINDS[self.below(3)];
        let op = self.pick(&["<", "<=", ">", ">=", "==", "!="]);
        let l = self.number(kind, depth);
        let r = match self.below(6) {
            0 => (self.pick(&["0.0", "1.5", "40.0"]).to_string(), ATOM),
            _ => self.number(kind, depth),
        };
        let (l, r) = match op {
            "==" | "!=" => (self.plain(l), self.plain(r)),
            _ => (l, r),
        };
        let (l, r) = (self.operand(l, SUM), self.operand(r, SUM));
        (format!("{l} {op} {r}"), COMPARE)
    }

    fn logic(&mut self, l: Text, op: &str, r: Text, binds: u8) -> Text {
        let (l, r) = (self.operand(l, binds), self.operand(r, binds + 1));
        (format!("{l} {op} {r}"), binds)
    }

    fn calc(&mut self, i: usize) -> String {
        self.locals.clear();
        let mut body = String::new();
        for n in 0..self.below(3) {
            let kind = KINDS[self.below(3)];
            let value = self.number(kind, 2).0;
            let _ = writeln!(body, "        let part_{n}: f64 = {value};");
            self.locals.push((format!("part_{n}"), kind));
        }
        let kind = KINDS[self.below(3)];
        let result = self.number(kind, 4).0;
        self.locals.clear();
        if self.place == Place::Form {
            return format!(
                "    #[sysml::calc]
    pub fn form_{i}(event: &Event, subject: &Subject) -> f64 {{
{body}        {result}
    }}\n"
            );
        }
        self.calcs = i + 1;
        format!(
            "    #[sysml::calc]
    pub fn calc_{i}(load: f64, delay: f64, limit: f64, wait: f64, gain: f64, share: f64, steps: u32, count: u32, on: bool) -> f64 {{
{body}        {result}
    }}\n"
        )
    }
}

/// The program: the model, and a `main` that prints how many results it compared and each that differs.
fn program(seed: u64, count: usize) -> String {
    let place = Place::Calc;
    let mut g = Gen {
        state: seed,
        place,
        locals: Vec::new(),
        calcs: 0,
    };
    let mut model = String::new();
    let mut checks = String::new();
    for i in 0..count {
        model += &g.calc(i);
        let _ = writeln!(checks, "    t.calc(\"calc{i}\", |p| m::calc_{i}(p.load, p.delay, p.limit, p.wait, p.gain, p.share, p.steps, p.count, p.on));");
    }
    for i in 0..count / 2 {
        g.place = Place::Form;
        model += &g.calc(i);
        let _ = writeln!(checks, "    t.form(\"form{i}\", m::form_{i});");
        g.place = Place::Constraint;
        let e = g.truth(4).0;
        let _ = writeln!(
            model,
            "    #[sysml::requirement(id = \"R-{i}\")]
    #[sysml::require_constraint({e})]
    #[derive(Debug, Clone, Copy)]
    pub struct Req{i} {{
        #[sysml::attr(unit = \"kg\")] pub load: Quantity<f64>,
        #[sysml::attr(unit = \"g\")] pub limit: f64,
        #[sysml::attr(unit = \"s\")] pub wait: f64,
        #[sysml::attr(unit = \"min\")] pub delay: Quantity<f64>,
        #[sysml::attr(dimensionless)] pub share: f64,
        #[sysml::attr(dimensionless)] pub gain: f64,
        #[sysml::attr] pub on: bool,
    }}"
        );
        let _ = writeln!(checks, "    t.truth(&m::Req{i}::requirement_def().require_constraints[0], |p| m::Req{i} {{ load: Quantity::new(p.load, \"kg\"), limit: p.limit, wait: p.wait, delay: Quantity::new(p.delay, \"min\"), share: p.share, gain: p.gain, on: p.on }}.evaluate());");
        g.place = Place::Guard;
        let e = g.truth(4).0;
        let _ = writeln!(
            model,
            "    #[sysml::state(subject = Subject)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Mode{i} {{
        #[sysml::initial]
        #[sysml::transition(on = Event, guard = {e}, to = Yes)]
        No,
        Yes,
    }}"
        );
        let _ = writeln!(checks, "    t.truth(m::Mode{i}::state_def().transitions[0].guard.as_ref().unwrap(), |p| m::Mode{i}::No.step_with(&p.event(), &p.subject()) == Ok(m::Mode{i}::Yes));");
    }
    include_str!("common/agreement_main.rs")
        .replace("// MODEL", &model)
        .replace("// CHECKS", &checks)
}

#[test]
fn rust_and_sysml_compute_the_same() {
    let env = |name: &str, default: u64| match std::env::var(name) {
        Ok(value) => value.parse().unwrap(),
        Err(_) => default,
    };
    let (seed, count) = (
        env("AGREEMENT_SEED", 1),
        env("AGREEMENT_COUNT", 300) as usize,
    );
    let program = program(seed, count);
    if let Ok(path) = std::env::var("AGREEMENT_KEEP") {
        std::fs::write(path, &program).unwrap();
    }
    let said = common::run_generated("agreement", &program);
    let (results, sysml) = said.split_once("package M").unwrap();
    println!("{results}");
    assert!(results.ends_with(", 0 differ\n"), "seed {seed}:\n{results}");

    // The full SysML parser reads the text, and writes one of the same meaning.
    let sysml = format!("package M{sysml}");
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &sysml);
    assert!(
        lifted.parse_errors.is_empty(),
        "seed {seed}: {:?}",
        lifted.parse_errors
    );
    let again = sysml_emit::emit_model(&lifted.model);
    let again = sysml_lift::lift_sysml_source("again.sysml", &again).model;
    let (first, second) = (Evaluator::new(&lifted.model), Evaluator::new(&again));
    for i in 0..count {
        let name = format!("calc{i}");
        for n in 0..8 {
            let args = || -> Vec<Value> {
                let number =
                    |k: usize| Value::number([1.0, -2.0, 0.5, 3.0, 7.25][(n + k * k) % 5], None);
                (0..8)
                    .map(number)
                    .chain([Value::Bool(Some(n % 2 == 0), Vec::new())])
                    .collect()
            };
            let value = |ev: &Evaluator<'_>| {
                let calc = ev.calc(&name).unwrap();
                ev.call_calc(calc, args())
                    .unwrap_or_else(|e| panic!("{e:?} in {calc:?}"))
                    .as_f64()
            };
            let (a, b) = (value(&first).unwrap(), value(&second).unwrap());
            assert!(
                a == b || a.is_nan() && b.is_nan(),
                "seed {seed}, {name}: {a} and {b}"
            );
        }
    }
}
