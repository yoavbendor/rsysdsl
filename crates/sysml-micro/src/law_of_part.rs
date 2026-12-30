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
use crate::infer::{unit_in, unit_named, CalcSig, CalcSigs, Env};
use crate::sysml_text::lower_first;
use crate::units_in_calls::{by_name, call_with_unit, called, converted, map};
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
    /// The names of the law in the units that it says.
    said: Env<'i>,
    /// The units that the `let`s have in the law on the part.
    own: BTreeMap<String, DimVal<'static>>,
}

impl<'i, 'a: 'i> Law<'i, 'a> {
    /// `None` if the part lacks one of the values.
    fn new(
        idx: &'i SymIndex<'a>,
        calcs: &'i CalcSigs,
        (calc, sig): (&'a CalcDef, &'i CalcSig),
        part: &'i str,
    ) -> Option<Self> {
        let mut said = Env::default();
        for (p, (_, unit)) in calc.params.iter().zip(&sig.params) {
            idx.value_unit(part, &[&p.name])?;
            let unit = unit_named(Some(unit.as_str()));
            said.values.insert(p.name.clone(), unit);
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
            own: BTreeMap::new(),
        })
    }

    /// The law on the part; `None` if one of its formulas cannot be read.
    fn written(mut self) -> Option<CalcDef> {
        let mut out = self.calc.clone();
        for (local, new) in self.calc.locals.iter().zip(&mut out.locals) {
            let tree = local.expr.tree().ok()?;
            let changed = self.on_part(tree);
            new.expr = Formula::from(text_of(&changed));
            let (said, own) = (self.unit(tree), self.unit_on_part(&changed));
            self.said.values.insert(local.name.clone(), said);
            self.own.insert(local.name.clone(), own);
        }
        let result = self.on_part(self.calc.result_expr.tree().ok()?);
        out.result_expr = Formula::from(text_of(&result));
        out.params = vec![CalcParam {
            name: self.subject,
            type_name: self.part.to_string(),
            ..CalcParam::default()
        }];
        Some(out)
    }

    /// The unit of `expr` as the law was written.
    fn unit(&self, expr: &'i Expr) -> DimVal<'i> {
        unit_in(self.idx, self.calcs, &self.said, expr)
    }

    /// The unit of `changed`, which is on the part.
    fn unit_on_part(&self, changed: &Expr) -> DimVal<'static> {
        let env = Env {
            values: self.own.clone(),
            parts: vec![(&self.subject, self.part)],
            ..Env::default()
        };
        let DimVal { kind, unit, .. } = unit_in(self.idx, self.calcs, &env, changed);
        DimVal {
            kind,
            unit,
            label: "",
        }
    }

    fn on_part(&self, expr: &'i Expr) -> Expr {
        match expr {
            Expr::Ref(path) => {
                let is_param = self.calc.params.iter().any(|p| p.name == path[0]);
                let subject = is_param.then(|| self.subject.clone());
                Expr::Ref(subject.into_iter().chain(path.iter().cloned()).collect())
            }
            Expr::Bin(op, l, r)
                if !matches!(op, BinOp::Mul | BinOp::Div | BinOp::And | BinOp::Or) =>
            {
                let (l, r) = self.meet(l, r);
                Expr::Bin(*op, l, r)
            }
            Expr::If(c, t, e) => {
                let (t, e) = self.meet(t, e);
                Expr::If(Box::new(self.on_part(c)), t, e)
            }
            Expr::Call(name, args) => match called(self.calcs, expr) {
                Some((sig, args)) => call_with_unit(expr, self.taken(sig, args), sig),
                None => Expr::Call(name.clone(), self.arguments(name, args)),
            },
            other => map(other, |e| self.on_part(e)),
        }
    }

    /// What a `calc` with `sig` takes, in its units.
    fn taken(&self, sig: &CalcSig, args: &'i [Expr]) -> Vec<Expr> {
        let args = args.iter().zip(&sig.params).map(|(arg, (_, unit))| {
            let changed = self.on_part(arg);
            let factor = factor(self.unit_on_part(&changed), unit_named(Some(unit)));
            converted(changed, factor)
        });
        args.collect()
    }

    /// `min(power, 5.0)` compares, so a number is in the unit of the others there too.
    fn arguments(&self, name: &str, args: &'i [Expr]) -> Vec<Expr> {
        let changed: Vec<_> = args.iter().map(|arg| self.on_part(arg)).collect();
        let meet = matches!(last(name), "min" | "max" | "clamp" | "atan2");
        let has_unit = |e: &'i Expr| self.unit(e).kind == DimKind::Known;
        let Some(other) = args.iter().position(has_unit).filter(|_| meet) else {
            return changed;
        };
        let beside = (&args[other], &changed[other].clone());
        let all = args.iter().zip(changed);
        all.map(|(arg, changed)| self.beside(arg, changed, beside))
            .collect()
    }

    /// Two values that are added, compared or chosen from.
    fn meet(&self, l: &'i Expr, r: &'i Expr) -> (Box<Expr>, Box<Expr>) {
        let (left, right) = (self.on_part(l), self.on_part(r));
        let new_left = self.beside(l, left.clone(), (r, &right));
        let new_right = self.beside(r, right, (l, &left));
        (Box::new(new_left), Box::new(new_right))
    }

    /// `changed`, which was `expr` and meets `other`: a bare number (`power + 5.0`) is in the unit
    /// that the law says, which has to be written.
    fn beside(&self, expr: &'i Expr, changed: Expr, (other, on_part): (&'i Expr, &Expr)) -> Expr {
        if self.unit(expr).kind != DimKind::Wildcard {
            return changed;
        }
        let said = self.unit(other);
        let fits = |unit: &&str| unit_named(Some(unit)).unit.dim == said.unit.dim;
        match self
            .label(other)
            .filter(fits)
            .filter(|_| said.unit.dim != Dim::ONE)
        {
            Some(unit) => {
                let changed = converted(changed, factor(said, unit_named(Some(unit))));
                Expr::WithUnit(Box::new(changed), unit.to_string())
            }
            None => converted(changed, factor(said, self.unit_on_part(on_part))),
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
            other => Some(self.unit(other).label).filter(|unit| !unit.is_empty()),
        }
    }
}
