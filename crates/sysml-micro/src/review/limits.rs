//! What a requirement demands, as sums of values with a limit: `2.0 * mass + load <= 5.0 [kg]`.

use std::collections::BTreeMap;

use sysml_core::units::DimVal;
use sysml_ir::expr::{parse_expr, BinOp, Expr};

use super::reqs::{unit_text, Named, Quantity, Requirement, Requirements};
use crate::ast::{AttrDecl, AttrValue};

/// One condition that a requirement sets, with numbers in SI units.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Demand {
    /// The sum is at most 0, or below 0.
    Sum { sum: Sum, is_below: bool },
    /// The sum is 0.
    Zero(Sum),
    /// The value is this one: `true`, `Mode::Off`, a text. Or, with `false`, any other.
    Is(Quantity, String, bool),
}

#[derive(Debug, Clone)]
pub(crate) struct Statement<'a> {
    pub demand: Demand,
    /// The `require` that it comes from.
    pub text: &'a str,
}

/// Values with their factors, and a number.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Sum {
    pub terms: BTreeMap<Quantity, f64>,
    pub number: f64,
    /// No unit was given for the number.
    is_bare: bool,
}

impl Sum {
    fn number(number: f64) -> Self {
        Self {
            number,
            is_bare: true,
            ..Self::default()
        }
    }

    fn of(quantity: Quantity) -> Self {
        Self {
            terms: BTreeMap::from([(quantity, 1.0)]),
            ..Self::default()
        }
    }

    pub fn times(mut self, factor: f64) -> Self {
        self.terms.values_mut().for_each(|f| *f *= factor);
        self.number *= factor;
        self
    }

    fn plus(mut self, other: Self) -> Self {
        for (quantity, factor) in other.terms {
            *self.terms.entry(quantity).or_default() += factor;
        }
        self.terms.retain(|_, factor| *factor != 0.0);
        self.number += other.number;
        self.is_bare &= other.is_bare;
        self
    }
}

/// What a list of formulas says, and whether that is all of it.
pub(crate) struct Statements<'a> {
    pub list: Vec<Statement<'a>>,
    pub is_all: bool,
}

/// The demands of `r`.
pub(crate) fn statements<'a>(reqs: &Requirements<'a>, r: &Requirement<'a>) -> Statements<'a> {
    let mut out = said_by(reqs, r, &r.formulas);
    out.is_all &= r.formulas.len() == r.decl.requires.len();
    out
}

/// What has to hold for `r` to apply.
pub(crate) fn conditions<'a>(reqs: &Requirements<'a>, r: &Requirement<'a>) -> Statements<'a> {
    let mut out = said_by(reqs, r, &r.conditions);
    out.is_all &= r.conditions.len() == r.decl.assumes.len();
    out
}

fn said_by<'a>(
    reqs: &Requirements<'a>,
    r: &Requirement<'a>,
    formulas: &[(&'a str, Expr)],
) -> Statements<'a> {
    let reader = Reader { reqs, r };
    let (mut list, mut is_all) = (Vec::new(), true);
    for (text, formula) in formulas {
        let mut demands = Vec::new();
        is_all &= reader.demands(formula, true, &mut demands);
        list.extend(demands.into_iter().map(|demand| Statement { demand, text }));
    }
    Statements { list, is_all }
}

/// The attributes of `r` that stand for something of the design, and nothing says for what.
pub(crate) fn placeholders<'a>(reqs: &Requirements<'a>, r: &Requirement<'a>) -> Vec<&'a str> {
    let reader = Reader { reqs, r };
    let mut out = Vec::new();
    for (_, formula) in &r.formulas {
        reader.each_comparison(formula, &mut |a, b| {
            let sums = [a, b].map(|e| reader.sum(e, 0));
            if sums.iter().flatten().any(|s| !s.terms.is_empty()) {
                return;
            }
            out.extend([a, b].iter().filter_map(|e| reader.placeholder(e)));
        });
    }
    out
}

struct Reader<'r, 'a> {
    reqs: &'r Requirements<'a>,
    r: &'r Requirement<'a>,
}

impl<'a> Reader<'_, 'a> {
    /// Adds what `e` demands, or its opposite. `false`: some of it cannot be told so.
    fn demands(&self, e: &Expr, holds: bool, out: &mut Vec<Demand>) -> bool {
        match e {
            Expr::Not(e) => self.demands(e, !holds, out),
            Expr::Bin(BinOp::And, a, b) if holds => {
                self.demands(a, holds, out) & self.demands(b, holds, out)
            }
            Expr::Bin(BinOp::Or, a, b) if !holds => {
                self.demands(a, holds, out) & self.demands(b, holds, out)
            }
            Expr::Bin(op, a, b) => {
                let demand = self.comparison(if holds { *op } else { opposite(*op) }, a, b);
                let is_told = demand.is_some();
                out.extend(demand);
                is_told
            }
            Expr::Ref(path) => match self.reqs.named(self.r, path) {
                Named::Of(q) => {
                    out.push(Demand::Is(q, "true".into(), holds));
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn comparison(&self, op: BinOp, a: &Expr, b: &Expr) -> Option<Demand> {
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let choice = self.choice(a, b).or_else(|| self.choice(b, a));
            if let Some((quantity, value)) = choice {
                // `x == false` is `not x`, so that the two can be compared.
                return Some(match value.as_str() {
                    "false" => Demand::Is(quantity, "true".into(), op == BinOp::Ne),
                    _ => Demand::Is(quantity, value, op == BinOp::Eq),
                });
            }
        }
        let (a, b) = (self.sum(a, 0)?, self.sum(b, 0)?);
        let (small, large) = match op {
            BinOp::Lt | BinOp::Le | BinOp::Eq => (a, b),
            BinOp::Gt | BinOp::Ge => (b, a),
            _ => return None,
        };
        let sum = small.plus(large.times(-1.0));
        if sum.terms.is_empty() {
            return None;
        }
        Some(match op {
            BinOp::Eq => Demand::Zero(sum),
            _ => Demand::Sum {
                sum,
                is_below: matches!(op, BinOp::Lt | BinOp::Gt),
            },
        })
    }

    /// `mode == Mode::Off`, `isOpen == false`.
    fn choice(&self, a: &Expr, b: &Expr) -> Option<(Quantity, String)> {
        let Expr::Ref(path) = a else { return None };
        let Named::Of(quantity) = self.reqs.named(self.r, path) else {
            return None;
        };
        let value = match b {
            Expr::Bool(b) => b.to_string(),
            Expr::Str(text) => format!("\"{text}\""),
            Expr::Ref(path) => match self.reqs.named(self.r, path) {
                Named::Literal(_) => sysml_ir::names::last(&path[0]).to_string(),
                _ => return None,
            },
            _ => return None,
        };
        Some((quantity, value))
    }

    fn sum(&self, e: &Expr, depth: usize) -> Option<Sum> {
        match e {
            Expr::Num { value, .. } => Some(Sum::number(*value)),
            Expr::WithUnit(e, unit) => in_unit(self.sum(e, depth)?, Some(unit)),
            Expr::Neg(e) => Some(self.sum(e, depth)?.times(-1.0)),
            Expr::Bin(BinOp::Add, a, b) => Some(self.sum(a, depth)?.plus(self.sum(b, depth)?)),
            Expr::Bin(BinOp::Sub, a, b) => {
                Some(self.sum(a, depth)?.plus(self.sum(b, depth)?.times(-1.0)))
            }
            Expr::Bin(BinOp::Mul, a, b) => product(self.sum(a, depth)?, self.sum(b, depth)?),
            Expr::Bin(BinOp::Div, a, b) => quotient(self.sum(a, depth)?, self.sum(b, depth)?),
            Expr::Ref(path) => match self.reqs.named(self.r, path) {
                Named::Of(quantity) => Some(Sum::of(quantity)),
                Named::Local(attr) => self.local(attr, depth),
                _ => None,
            },
            _ => None,
        }
    }

    /// An attribute of the requirement itself: its number, or a value of its own.
    fn local(&self, attr: &AttrDecl, depth: usize) -> Option<Sum> {
        if attr.is_evidence || matches!(attr.value, AttrValue::None | AttrValue::Tbd(_)) {
            return Some(Sum::of(Quantity {
                item: self.r.path.clone(),
                name: attr.name.clone(),
            }));
        }
        let AttrValue::Expr(value) = &attr.value else {
            return None;
        };
        // An attribute can be computed from itself by mistake.
        let value = (depth < 8).then(|| parse_expr(value).ok())??;
        in_unit(self.sum(&value, depth + 1)?, unit_text(attr).as_deref())
    }

    fn each_comparison(&self, e: &Expr, see: &mut dyn FnMut(&Expr, &Expr)) {
        match e {
            Expr::Not(e) => self.each_comparison(e, see),
            Expr::Bin(BinOp::And | BinOp::Or, a, b) => {
                self.each_comparison(a, see);
                self.each_comparison(b, see);
            }
            Expr::Bin(_, a, b) => see(a, b),
            _ => {}
        }
    }

    /// The attribute that `e` names, if it is 0 and nothing gives it another value.
    fn placeholder(&self, e: &Expr) -> Option<&'a str> {
        let Expr::Ref(path) = e else { return None };
        let attr = self.r.decl.attrs.iter().find(|a| a.name == path[0])?;
        let is_zero = self.local(attr, 0)?.number == 0.0;
        (is_zero && !attr.is_evidence).then_some(attr.name.as_str())
    }
}

/// The value that the design gives to `q`, in SI units: a number, or what it computes from others.
pub(crate) fn designed(reqs: &Requirements, q: &Quantity) -> Option<f64> {
    value_of(reqs, q, 0)
        .filter(|v| v.terms.is_empty())
        .map(|v| v.number)
}

fn value_of(reqs: &Requirements, q: &Quantity, depth: usize) -> Option<Sum> {
    let attr = reqs.declared_value(q)?;
    let AttrValue::Expr(value) = &attr.value else {
        return None;
    };
    // A value can be computed from itself by mistake.
    let value = (depth < 8).then(|| parse_expr(value).ok())??;
    let sum = design_sum(reqs, &q.item, &value, depth + 1)?;
    in_unit(sum, unit_text(attr).as_deref())
}

fn design_sum(reqs: &Requirements, item: &str, e: &Expr, depth: usize) -> Option<Sum> {
    let of = |e: &Expr| design_sum(reqs, item, e, depth);
    match e {
        Expr::Num { value, .. } => Some(Sum::number(*value)),
        Expr::WithUnit(e, unit) => in_unit(of(e)?, Some(unit)),
        Expr::Neg(e) => Some(of(e)?.times(-1.0)),
        Expr::Bin(BinOp::Add, a, b) => Some(of(a)?.plus(of(b)?)),
        Expr::Bin(BinOp::Sub, a, b) => Some(of(a)?.plus(of(b)?.times(-1.0))),
        Expr::Bin(BinOp::Mul, a, b) => product(of(a)?, of(b)?),
        Expr::Bin(BinOp::Div, a, b) => quotient(of(a)?, of(b)?),
        Expr::Ref(path) => value_of(reqs, &reqs.inside(item, path), depth),
        _ => None,
    }
}

/// `None` if both are more than a number.
fn product(a: Sum, b: Sum) -> Option<Sum> {
    let (factor, of) = if a.terms.is_empty() { (a, b) } else { (b, a) };
    let is_bare = factor.is_bare && of.is_bare;
    let factor = factor.terms.is_empty().then_some(factor.number)?;
    Some(Sum {
        is_bare,
        ..of.times(factor)
    })
}

fn quotient(a: Sum, b: Sum) -> Option<Sum> {
    let is_number = b.terms.is_empty() && b.number != 0.0;
    let is_bare = a.is_bare && b.is_bare;
    is_number.then(|| Sum {
        is_bare,
        ..a.times(1.0 / b.number)
    })
}

/// `sum` with its number in SI. `None`: no factor converts the unit, as with `°C`. A share `[1]` is a
/// plain number: `0.5 [1] * 10.0` can still be of any unit.
fn in_unit(mut sum: Sum, unit: Option<&str>) -> Option<Sum> {
    let unit = unit.filter(|unit| *unit != "1");
    if let (Some(unit), true) = (unit, sum.is_bare) {
        sum = sum.times(DimVal::from_unit(unit).unit.scale?);
        sum.is_bare = false;
    }
    Some(sum)
}

fn opposite(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Ge,
        BinOp::Le => BinOp::Gt,
        BinOp::Gt => BinOp::Le,
        BinOp::Ge => BinOp::Lt,
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        other => other,
    }
}
