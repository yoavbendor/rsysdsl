//! Whether the text of a requirement and its formulas have the same numbers: a text of 42 kg above a
//! limit of 45 kg.

use sysml_core::units::Dim;
use sysml_ir::expr::{parse_expr, BinOp, Expr};

use super::reqs::{unit_text, Requirement, Requirements};
use super::{warning, Finding};
use crate::ast::AttrValue;
use crate::expr_text::text_of;

/// A number with its unit.
struct Amount {
    /// As it is written.
    text: String,
    dim: Dim,
    /// In SI units, or as it is written in the unit `label`, which has no factor: `°C`.
    number: f64,
    label: String,
}

impl Amount {
    /// `None` for what has no unit of its own: a count or a share.
    fn new(number: f64, unit: &str, text: String) -> Option<Self> {
        let known = sysml_core::units::parse_unit(unit)?;
        let (number, label) = match known.scale {
            Some(scale) => (number * scale, String::new()),
            None => (number, unit.replace("degC", "°C")),
        };
        (!known.dim.eq(Dim::ONE)).then_some(Amount {
            text,
            dim: known.dim,
            number,
            label,
        })
    }

    /// Both can be compared.
    fn is_like(&self, other: &Amount) -> bool {
        self.dim.eq(other.dim) && self.label == other.label
    }

    fn is_same(&self, other: &Amount) -> bool {
        let (a, b) = (self.number, other.number);
        self.is_like(other) && (a - b).abs() <= 1e-6 * a.abs().max(b.abs())
    }
}

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let all = reqs.all.iter().enumerate();
    all.filter_map(|(at, r)| {
        let (said, limit) = difference(r)?;
        let problem = format!("the text says {said}, and the requirement asks for `{limit}`");
        let fix = "correct the one that is wrong";
        Some(warning(reqs, at, "req_text_differs", problem, fix))
    })
    .collect()
}

/// An amount of the text that is in no formula, and one of a formula that is not in the text.
fn difference(r: &Requirement) -> Option<(String, String)> {
    let written = written(r)?;
    let mut said = in_text(r.decl.doc.as_deref().unwrap_or_default());
    // A rationale can also have the numbers that the limit is computed from.
    let reasons = in_text(r.decl.rationale.as_deref().unwrap_or_default());
    let is_alone = |a: &Amount| reasons.iter().filter(|b| a.is_like(b)).count() == 1;
    let is_told = |a: &Amount| said.iter().any(|b| a.is_like(b));
    let alone: Vec<_> = reasons.iter().map(|a| is_alone(a) && !is_told(a)).collect();
    said.extend(
        reasons
            .into_iter()
            .zip(alone)
            .filter_map(|(a, is)| is.then_some(a)),
    );
    let is_in = |a: &Amount, list: &[Amount]| list.iter().any(|b| a.is_same(b));
    let mut only_said = said.iter().filter(|a| !is_in(a, &written));
    only_said.find_map(|a| {
        let mut only_written = written.iter().filter(|b| !is_in(b, &said));
        let other = only_written.find(|b| a.is_like(b))?;
        Some((a.text.clone(), other.text.clone()))
    })
}

/// The amounts in the formulas and attributes of `r`. `None` if it computes with them.
fn written(r: &Requirement) -> Option<Vec<Amount>> {
    let mut out = Vec::new();
    for (_, formula) in r.formulas.iter().chain(&r.conditions) {
        in_formula(formula, &mut out)?;
    }
    for attr in &r.decl.attrs {
        let AttrValue::Expr(value) = &attr.value else {
            continue;
        };
        let value = parse_expr(value).ok()?;
        match (number(&value), unit_text(attr)) {
            (Some(n), Some(unit)) => {
                out.extend(Amount::new(
                    n,
                    &unit,
                    format!("{} [{unit}]", text_of(&value)),
                ));
            }
            _ => in_formula(&value, &mut out)?,
        }
    }
    // Before something is measured it is 0.
    out.retain(|a| a.number != 0.0);
    Some(out)
}

fn in_formula(e: &Expr, out: &mut Vec<Amount>) -> Option<()> {
    match e {
        Expr::WithUnit(inner, unit) => {
            out.extend(Amount::new(number(inner)?, unit, text_of(e)));
            Some(())
        }
        // `-20.0 [°C]` is the opposite of `20.0 [°C]`.
        Expr::Neg(inner) if matches!(**inner, Expr::WithUnit(..)) => {
            let first = out.len();
            in_formula(inner, out)?;
            for amount in &mut out[first..] {
                amount.number = -amount.number;
                amount.text.insert(0, '-');
            }
            Some(())
        }
        Expr::Bin(BinOp::Mul | BinOp::Div, ..) | Expr::Call(..) => None,
        _ => e.parts().into_iter().try_for_each(|e| in_formula(e, out)),
    }
}

fn number(e: &Expr) -> Option<f64> {
    match e {
        Expr::Num { value, .. } => Some(*value),
        Expr::Neg(e) => number(e).map(|n| -n),
        _ => None,
    }
}

const NUMBERS: [&str; 12] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve",
];

/// Units as they are said, in the singular.
const UNITS: [(&str, &str); 30] = [
    ("second", "s"),
    ("sec", "s"),
    ("millisecond", "ms"),
    ("minute", "min"),
    ("hour", "h"),
    ("hr", "h"),
    ("metre", "m"),
    ("meter", "m"),
    ("millimetre", "mm"),
    ("millimeter", "mm"),
    ("centimetre", "cm"),
    ("centimeter", "cm"),
    ("kilometre", "km"),
    ("kilometer", "km"),
    ("gram", "g"),
    ("kilogram", "kg"),
    ("kilo", "kg"),
    ("watt", "W"),
    ("kilowatt", "kW"),
    ("volt", "V"),
    ("ampere", "A"),
    ("amp", "A"),
    ("newton", "N"),
    ("joule", "J"),
    ("pascal", "Pa"),
    ("hertz", "Hz"),
    ("kelvin", "K"),
    ("litre", "L"),
    ("liter", "L"),
    ("ohm", "ohm"),
];

/// Each number of a text that has a unit after it: `42 kg`, `1,500 W`, `two hours`, `60°C`.
fn in_text(text: &str) -> Vec<Amount> {
    let bare = |w| str::trim_matches(w, |c| ".,;:!?\"'()".contains(c));
    let words: Vec<&str> = text.split_whitespace().map(bare).collect();
    let mut out = Vec::new();
    for (i, word) in words.iter().enumerate() {
        let is_of_number = |c: char| c.is_ascii_digit() || ".,-".contains(c);
        let end = word.find(|c| !is_of_number(c)).unwrap_or(word.len());
        let (digits, rest) = word.split_at(end);
        let spoken = NUMBERS.iter().position(|n| n.eq_ignore_ascii_case(word));
        let number = match spoken {
            Some(at) => Some(at as f64 + 1.0),
            None => number_in(digits),
        };
        let Some(number) = number else { continue };
        let after = match rest.is_empty() || spoken.is_some() {
            true => &words[i + 1..],
            false => &words[i..],
        };
        let Some(first) = after.first() else { continue };
        let first = if after.len() == words.len() - i {
            rest
        } else {
            first
        };
        let (unit, more) = unit_of(first, &after[1..]);
        let said = [&[first], &after[1..1 + more]].concat().join(" ");
        let shown = if spoken.is_some() { word } else { digits };
        out.extend(Amount::new(number, &unit, format!("{shown} {said}")));
    }
    out
}

/// `1,500` and `2.5`, not `3.4.1` or `5-10`.
fn number_in(digits: &str) -> Option<f64> {
    let groups: Vec<_> = digits.split(',').collect();
    let is_grouped = groups[1..]
        .iter()
        .all(|g| g.split('.').next().is_some_and(|g| g.len() == 3));
    is_grouped.then(|| groups.concat().parse().ok())?
}

/// The symbol of a unit that is written or said, and how many words of `next` belong to it.
fn unit_of(first: &str, next: &[&str]) -> (String, usize) {
    let symbol = |word: &str| {
        let low = word.to_lowercase();
        let one = low.strip_suffix('s').unwrap_or(&low);
        let is_it = |(said, _): &&(&str, &str)| *said == low || *said == one;
        let known = UNITS.iter().find(is_it);
        known.map_or_else(
            || word.replace('²', "^2").replace('³', "^3"),
            |(_, symbol)| symbol.to_string(),
        )
    };
    match next {
        ["per", of, ..] => (format!("{}/{}", symbol(first), symbol(of)), 2),
        _ => (symbol(first), 0),
    }
}
