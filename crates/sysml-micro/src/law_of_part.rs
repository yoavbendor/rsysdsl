//! The laws of a model as SysML and Rust write them. A `calc` in `.msysml` takes the values of a part
//! in units of its own: `calc warm(power: W, cap: J/K) -> K/s`. A parameter in SysML says no unit, so
//! there the law is on the part, whose values have theirs: `in tank : Tank; tank.power / tank.cap`.

use std::collections::BTreeMap;

use sysml_core::units::{Dim, DimKind, DimVal};
use sysml_ir::expr::{BinOp, Expr};
use sysml_ir::names::{last, owner_and_name};
use sysml_ir::{CalcDef, CalcParam, Formula, Model, Package, PackageMember};

use crate::check_types::SymIndex;
use crate::expr_text::text_of;
use crate::infer::{unit_named, CalcSig, CalcSigs, Env, Infer};
use crate::sysml_text::lower_first;
use crate::units_in_calls::{by_name, call_with_unit, called, converted};
use crate::wasm_expr::factor;

/// Changes the laws in `model`, whose `calc`s take and give `calcs`.
pub(crate) fn put_on_parts(model: &mut Model, calcs: &CalcSigs) {
    let before = model.clone();
    let idx = SymIndex::build(&before);
    let called = by_name(calcs);
    let mut laws = BTreeMap::new();
    for (package, calc) in &idx.user_calcs {
        let path = format!("{package}::{}", calc.name);
        let feature = calc.rate_of.as_deref().and_then(owner_and_name);
        if let (Some(sig), Some((part, _))) = (calcs.get(&path), feature) {
            let law = Law::new(&idx, &called, (calc, sig), part);
            laws.extend(law.and_then(|law| law.written()).map(|calc| (path, calc)));
        }
    }
    for package in &mut model.packages {
        let path = package.name.clone();
        replace(package, &path, &mut laws);
    }
}

fn replace(package: &mut Package, path: &str, laws: &mut BTreeMap<String, CalcDef>) {
    for member in &mut package.members {
        match member {
            PackageMember::Package(inner) => {
                let path = format!("{path}::{}", inner.name);
                replace(inner, &path, laws);
            }
            PackageMember::CalcDef(calc) => {
                if let Some(law) = laws.remove(&format!("{path}::{}", calc.name)) {
                    *calc = law;
                }
            }
            _ => {}
        }
    }
}

struct Law<'i, 'a> {
    idx: &'i SymIndex<'a>,
    calcs: &'i CalcSigs,
    calc: &'a CalcDef,
    /// What the part is called in the law.
    subject: String,
    part: &'i str,
    /// The names of the law in the units that it says, and in those of the part.
    said: Env<'i>,
    own: Env<'i>,
}

impl<'i, 'a: 'i> Law<'i, 'a> {
    /// `None` if the part lacks one of the values.
    fn new(
        idx: &'i SymIndex<'a>,
        calcs: &'i CalcSigs,
        (calc, sig): (&'a CalcDef, &'i CalcSig),
        part: &'i str,
    ) -> Option<Self> {
        let (mut said, mut own) = (Env::default(), Env::default());
        for (p, (_, unit)) in calc.params.iter().zip(&sig.params) {
            said.values
                .insert(p.name.clone(), unit_named(Some(unit.as_str())));
            let of_part = idx.value_unit(part, &[&p.name])?;
            own.values.insert(p.name.clone(), unit_named(Some(of_part)));
        }
        let mut subject = lower_first(last(part));
        while calc.locals.iter().any(|l| l.name == subject) {
            subject.push('_');
        }
        (!calc.params.is_empty()).then_some(Self {
            idx,
            calcs,
            calc,
            subject,
            part,
            said,
            own,
        })
    }

    /// The law on the part; `None` if one of its formulas cannot be read.
    fn written(mut self) -> Option<CalcDef> {
        let mut out = self.calc.clone();
        for (local, new) in self.calc.locals.iter().zip(&mut out.locals) {
            let tree = local.expr.tree().ok()?;
            new.expr = self.formula(tree);
            let (said, own) = (self.unit(&self.said, tree), self.unit(&self.own, tree));
            self.said.values.insert(local.name.clone(), said);
            self.own.values.insert(local.name.clone(), own);
        }
        out.result_expr = self.formula(self.calc.result_expr.tree().ok()?);
        out.params = vec![CalcParam {
            name: self.subject,
            type_name: self.part.to_string(),
            ..CalcParam::default()
        }];
        Some(out)
    }

    fn formula(&self, tree: &'i Expr) -> Formula {
        Formula::from(text_of(&self.on_part(tree)))
    }

    fn unit(&self, env: &Env<'i>, expr: &'i Expr) -> DimVal<'i> {
        let mut infer = Infer {
            idx: self.idx,
            calcs: self.calcs,
            env,
            code: "",
            elem: "",
            diags: &mut Vec::new(),
        };
        infer.unit(expr)
    }

    fn on_part(&self, expr: &'i Expr) -> Expr {
        let same = |e: &'i Expr| Box::new(self.on_part(e));
        match expr {
            Expr::Ref(path) => {
                let is_param = self.calc.params.iter().any(|p| p.name == path[0]);
                let subject = is_param.then(|| self.subject.clone());
                Expr::Ref(subject.into_iter().chain(path.iter().cloned()).collect())
            }
            Expr::WithUnit(e, unit) => Expr::WithUnit(same(e), unit.clone()),
            Expr::Neg(e) => Expr::Neg(same(e)),
            Expr::Not(e) => Expr::Not(same(e)),
            Expr::Bin(op @ (BinOp::Mul | BinOp::Div | BinOp::And | BinOp::Or), l, r) => {
                Expr::Bin(*op, same(l), same(r))
            }
            Expr::Bin(op, l, r) => Expr::Bin(
                *op,
                Box::new(self.beside(l, r)),
                Box::new(self.beside(r, l)),
            ),
            Expr::If(c, t, e) => Expr::If(
                same(c),
                Box::new(self.beside(t, e)),
                Box::new(self.beside(e, t)),
            ),
            Expr::Call(name, args) => match called(self.calcs, expr) {
                Some((sig, args)) => call_with_unit(expr, self.taken(sig, args), sig),
                None => Expr::Call(name.clone(), self.arguments(name, args)),
            },
            other => other.clone(),
        }
    }

    /// What a `calc` with `sig` takes, in its units.
    fn taken(&self, sig: &CalcSig, args: &'i [Expr]) -> Vec<Expr> {
        let args = args.iter().zip(&sig.params).map(|(arg, (_, unit))| {
            let factor = factor(self.unit(&self.own, arg), unit_named(Some(unit)));
            converted(self.on_part(arg), factor)
        });
        args.collect()
    }

    /// `min(power, 5.0)` compares, so a number is in the unit of the others there too.
    fn arguments(&self, name: &str, args: &'i [Expr]) -> Vec<Expr> {
        let meet = matches!(last(name), "min" | "max" | "clamp" | "atan2");
        let with_unit = |e: &&'i Expr| self.unit(&self.said, e).kind == DimKind::Known;
        let other = args.iter().find(with_unit).filter(|_| meet);
        let args = args.iter().map(|arg| match other {
            Some(other) => self.beside(arg, other),
            None => self.on_part(arg),
        });
        args.collect()
    }

    /// `expr`, which meets `other`: a bare number (`power + 5.0`) is in the unit of the law, and has to
    /// be in that of the part.
    fn beside(&self, expr: &'i Expr, other: &'i Expr) -> Expr {
        let changed = self.on_part(expr);
        let is_bare = self.unit(&self.said, expr).kind == DimKind::Wildcard;
        let (said, own) = (self.unit(&self.said, other), self.unit(&self.own, other));
        if !is_bare {
            return changed;
        }
        let changed = converted(changed, factor(said, own));
        match self.label(other).filter(|_| own.unit.dim != Dim::ONE) {
            Some(unit) => Expr::WithUnit(Box::new(changed), unit.to_string()),
            None => changed,
        }
    }

    /// The unit of `expr` as it is written somewhere, if it is that of one value in it.
    fn label(&self, expr: &'i Expr) -> Option<&'i str> {
        match expr {
            Expr::WithUnit(_, unit) => Some(unit),
            Expr::Neg(e) => self.label(e),
            Expr::Bin(BinOp::Add | BinOp::Sub, l, r) => self.label(l).or_else(|| self.label(r)),
            Expr::Bin(BinOp::Mul, l, r) => match (self.label(l), self.label(r)) {
                (Some(one), None) | (None, Some(one)) => Some(one),
                _ => None,
            },
            Expr::Bin(BinOp::Div, l, r) => self.label(l).filter(|_| self.label(r).is_none()),
            other => Some(self.unit(&self.own, other).label).filter(|unit| !unit.is_empty()),
        }
    }
}
