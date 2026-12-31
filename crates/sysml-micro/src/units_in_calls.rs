//! Calculations with units, as SysML writes them. A parameter in SysML says no unit, so a `calc` works
//! with bare numbers there. `calc total(a: kg, b: g) -> kg { a + b }` has to be `a + b / 1000.0`, and
//! who calls it with grams for `a` has to write `total(x / 1000.0, y) [kg]`.

use std::cell::Cell;

use sysml_core::units::DimVal;
use sysml_ir::expr::{BinOp, Expr};
use sysml_ir::names::last;
use sysml_ir::{AttributeUsage, CalcDef, Formula, Model, Package, PackageMember};

use crate::check_types::{unit_said, SymIndex};
use crate::expr_text::text_of;
use crate::infer::{unit_in, unit_named, CalcSig, CalcSigs, Env};
use crate::subject;
use crate::wasm_expr::{argument_units, factor};
use crate::wasm_math::called_name;

/// Writes the conversions in all but the laws, which are on their part. `calcs` have the full names.
pub(crate) fn write_conversions(model: &mut Model, calcs: &CalcSigs) {
    let before = model.clone();
    let idx = SymIndex::build(&before);
    let called = by_name(calcs);
    let own = |p: &&Package| !p.comes_with_the_tool();
    let packages = before.packages.iter().filter(own);
    let changed = model.packages.iter_mut().filter(|p| own(&&**p));
    for (package, new) in packages.zip(changed) {
        in_package(&idx, &called, package, new);
    }
}

/// `calcs` by their names alone, as a formula calls them.
pub(crate) fn by_name(calcs: &CalcSigs) -> CalcSigs {
    let short = |(path, sig): (&String, &CalcSig)| (last(path).to_string(), sig.clone());
    calcs.iter().map(short).collect()
}

fn in_package<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    package: &'a Package,
    new: &mut Package,
) {
    let written = |env| Written {
        idx,
        calcs,
        env,
        is_converted: Cell::new(false),
    };
    for (member, new) in package.members.iter().zip(&mut new.members) {
        match (member, new) {
            (PackageMember::Package(p), PackageMember::Package(new)) => {
                in_package(idx, calcs, p, new);
            }
            (PackageMember::PartDef(d), PackageMember::PartDef(new)) => {
                let env = Env {
                    parts: vec![("self", d.name.as_str())],
                    ..Env::default()
                };
                written(env).values(&d.attributes, &mut new.attributes);
            }
            (PackageMember::RequirementDef(d), PackageMember::RequirementDef(new)) => {
                let named = |a: &'a AttributeUsage| {
                    Some((a.known_as()?.to_string(), unit_named(unit_said(a))))
                };
                let written = written(Env {
                    values: d.attributes.iter().filter_map(named).collect(),
                    parts: subject::names_in_requirement(d),
                    ..Env::default()
                });
                written.values(&d.attributes, &mut new.attributes);
                let required = d.require_constraints.iter();
                let required = required.zip(&mut new.require_constraints);
                let assumed = d.assume_constraints.iter();
                let conditions = required.chain(assumed.zip(&mut new.assume_constraints));
                conditions.for_each(|(old, new)| written.formula(old, DimVal::WILDCARD, new));
            }
            (PackageMember::VerificationDef(d), PackageMember::VerificationDef(new)) => {
                let written = written(Env {
                    parts: subject::names_of(&d.subject),
                    ..Env::default()
                });
                let passes = d.pass_if.iter().zip(&mut new.pass_if);
                passes.for_each(|(old, new)| written.formula(old, DimVal::WILDCARD, new));
            }
            (PackageMember::CalcDef(d), PackageMember::CalcDef(new)) if d.rate_of.is_none() => {
                if let Some(calc) = calcs
                    .get(&d.name)
                    .and_then(|sig| in_numbers(written(Env::default()), d, sig))
                {
                    *new = calc;
                }
            }
            _ => {}
        }
    }
}

/// `calc` with every conversion written; `None` if it needs none.
fn in_numbers<'a>(
    mut written: Written<'_, 'a>,
    calc: &'a CalcDef,
    sig: &'a CalcSig,
) -> Option<CalcDef> {
    for (p, (_, unit)) in calc.params.iter().zip(&sig.params) {
        let unit = unit_named(Some(unit.as_str()));
        written.env.values.insert(p.name.clone(), unit);
    }
    let mut out = calc.clone();
    for (local, new) in calc.locals.iter().zip(&mut out.locals) {
        let tree = local.expr.tree().ok()?;
        new.expr = Formula::from(text_of(&written.number(tree)));
        let unit = written.unit(tree);
        written.env.values.insert(local.name.clone(), unit);
    }
    let returns = unit_named(Some(&sig.returns));
    let result = written.number_in(calc.result_expr.tree().ok()?, returns);
    out.result_expr = Formula::from(text_of(&result));
    written.is_converted.get().then_some(out)
}

struct Written<'i, 'a> {
    idx: &'i SymIndex<'a>,
    calcs: &'a CalcSigs,
    env: Env<'a>,
    /// Whether a conversion was needed.
    is_converted: Cell<bool>,
}

impl<'a> Written<'_, 'a> {
    fn unit(&self, expr: &'a Expr) -> DimVal<'a> {
        unit_in(self.idx, self.calcs, &self.env, expr)
    }

    fn values(&self, old: &'a [AttributeUsage], new: &mut [AttributeUsage]) {
        for (old, new) in old.iter().zip(new) {
            if let (Some(value), Some(new)) = (&old.value, &mut new.value) {
                self.formula(value, unit_named(old.unit.as_deref()), new);
            }
        }
    }

    /// Writes the calls in `old`, whose value is wanted in `unit`, to `new`.
    fn formula(&self, old: &'a Formula, unit: DimVal<'a>, new: &mut Formula) {
        let Ok(tree) = old.tree() else { return };
        let changed = match (self.calls(tree), tree) {
            // The attribute says the unit already.
            (Expr::WithUnit(call, _), Expr::Call(..))
                if factor(self.unit(tree), unit).is_none() =>
            {
                *call
            }
            (changed, _) => changed,
        };
        if changed != *tree {
            *new = Formula::from(text_of(&changed));
        }
    }

    /// `expr`, with the unit of each call and the conversions of what it takes.
    fn calls(&self, expr: &'a Expr) -> Expr {
        let Some((sig, args)) = called(self.calcs, expr) else {
            return map(expr, |e| self.calls(e));
        };
        let taken = args.iter().zip(&sig.params);
        let taken = taken.map(|(arg, (_, unit))| {
            converted(
                self.calls(arg),
                factor(self.unit(arg), unit_named(Some(unit))),
            )
        });
        call_with_unit(expr, taken.collect(), sig)
    }

    fn number_in(&self, expr: &'a Expr, unit: DimVal<'a>) -> Expr {
        let factor = factor(self.unit(expr), unit);
        self.is_converted
            .set(self.is_converted.get() || factor.is_some());
        converted(self.number(expr), factor)
    }

    /// `expr` without units, as a number in the unit that [`Written::unit`] tells: what `Gen::number`
    /// computes.
    fn number(&self, expr: &'a Expr) -> Expr {
        let in_unit = |args: &'a [Expr], units: Vec<DimVal<'a>>| {
            let args = args.iter().zip(units);
            args.map(|(arg, unit)| self.number_in(arg, unit)).collect()
        };
        match expr {
            Expr::WithUnit(e, _) => self.number(e),
            Expr::Bin(op, l, r)
                if !matches!(op, BinOp::Mul | BinOp::Div | BinOp::And | BinOp::Or) =>
            {
                let left = self.unit(l);
                Expr::Bin(
                    *op,
                    Box::new(self.number(l)),
                    Box::new(self.number_in(r, left)),
                )
            }
            Expr::If(c, t, e) => {
                let left = self.unit(t);
                let (then, other) = (self.number(t), self.number_in(e, left));
                Expr::If(Box::new(self.number(c)), Box::new(then), Box::new(other))
            }
            Expr::Call(name, args) => {
                let units = match called(self.calcs, expr) {
                    Some((sig, _)) => sig
                        .params
                        .iter()
                        .map(|(_, u)| unit_named(Some(u)))
                        .collect(),
                    None => {
                        let units: Vec<_> = args.iter().map(|a| self.unit(a)).collect();
                        argument_units(called_name(name), args, &units)
                    }
                };
                Expr::Call(name.clone(), in_unit(args, units))
            }
            other => map(other, |e| self.number(e)),
        }
    }
}

/// The `calc` of the model that `expr` calls, and with what.
pub(crate) fn called<'a, 'e>(
    calcs: &'a CalcSigs,
    expr: &'e Expr,
) -> Option<(&'a CalcSig, &'e [Expr])> {
    match expr {
        Expr::Call(name, args) => Some((calcs.get(last(name))?, args)),
        _ => None,
    }
}

/// `call` with other `args`, and the unit in which `sig` gives its result.
pub(crate) fn call_with_unit(call: &Expr, args: Vec<Expr>, sig: &CalcSig) -> Expr {
    let name = match call {
        Expr::Call(name, _) => name.clone(),
        _ => String::new(),
    };
    let call = Expr::Call(name, args);
    match sig.returns.trim() {
        "" | "1" => call,
        unit => Expr::WithUnit(Box::new(call), unit.to_string()),
    }
}

/// `expr` times and per `factor`, as [`factor`] gives it.
pub(crate) fn converted(expr: Expr, factor: Option<(f64, f64)>) -> Expr {
    let by = |op, expr: Expr, value: f64| match value {
        1.0 => expr,
        _ => {
            let text = format!("{value:?}");
            Expr::Bin(op, Box::new(expr), Box::new(Expr::Num { value, text }))
        }
    };
    let (times, per) = factor.unwrap_or((1.0, 1.0));
    by(BinOp::Div, by(BinOp::Mul, expr, times), per)
}

/// `expr` with `f` of each expression in it.
pub(crate) fn map<'a>(expr: &'a Expr, f: impl Fn(&'a Expr) -> Expr) -> Expr {
    let new = |e: &'a Expr| Box::new(f(e));
    match expr {
        Expr::WithUnit(e, unit) => Expr::WithUnit(new(e), unit.clone()),
        Expr::Neg(e) => Expr::Neg(new(e)),
        Expr::Not(e) => Expr::Not(new(e)),
        Expr::Bin(op, l, r) => Expr::Bin(*op, new(l), new(r)),
        Expr::If(c, t, e) => Expr::If(new(c), new(t), new(e)),
        Expr::Call(name, args) => Expr::Call(name.clone(), args.iter().map(f).collect()),
        other => other.clone(),
    }
}
