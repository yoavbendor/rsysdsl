//! Formulas as WebAssembly. A number is always in some unit: that of its attribute, or of its
//! parameter. Where two meet, the right one is converted to the unit of the left one.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sysml_core::units::{DimKind, DimVal, Unit};
use sysml_ir::expr::{BinOp, Expr};
use sysml_ir::Formula;

use crate::check_types::SymIndex;
use crate::expr_text::text_of;
use crate::infer::{math_unit, unit_in, unit_named, CalcSigs, Env};
use crate::wasm_encode::Body;
use crate::wasm_math::{called_name, MathFn, MathLib};
use crate::wasm_objects::{Kind, Objects, Slot, Start};

/// Something of the model that the program does not compute.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SimProblem {
    pub element: String,
    pub problem: String,
}

/// Where the value of a name comes from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Place<'a> {
    Local(u32),
    Slot(usize),
    Formula(&'a Formula),
    /// A sum of values, each so many times.
    Total(Vec<(usize, f64)>),
    /// Nowhere, which has been reported.
    Nothing,
}

/// What the names in a formula mean.
#[derive(Default)]
pub(crate) struct Scope<'a> {
    pub elem: String,
    pub env: Env<'a>,
    pub object: Option<usize>,
    /// The part that a requirement is about: the names of `env.parts` are of this one.
    pub subject: Option<usize>,
    pub bound: BTreeMap<String, Place<'a>>,
}

/// Writes formulas of one model.
pub(crate) struct Gen<'m, 'a> {
    pub idx: &'m SymIndex<'a>,
    pub objects: &'m Objects<'m, 'a>,
    pub calcs: &'a CalcSigs,
    pub calc_fns: BTreeMap<&'a str, u32>,
    pub math: MathLib,
    pub problems: RefCell<BTreeSet<SimProblem>>,
    /// The values that a formula reads.
    pub read: RefCell<BTreeSet<usize>>,
}

/// What a plain number is in.
fn plain<'a>() -> DimVal<'a> {
    DimVal::from_unit("1")
}

/// What a number in `from` is multiplied with and then divided by to be one in `to`; `None` if it is
/// the same, or if one of the units is not known: a plain number (`x + 5.0`) has the one of the other.
pub(crate) fn factor(from: DimVal<'_>, to: DimVal<'_>) -> Option<(f64, f64)> {
    let are_known = from.kind == DimKind::Known && to.kind == DimKind::Known;
    let (f, t) = (from.unit.scale?, to.unit.scale?);
    if !are_known || from.unit.dim != to.unit.dim || from.unit.same_scale(to.unit) {
        return None;
    }
    // As `sysml_core::units::rescale`: whole factors are rounded once.
    let whole = |x: f64| Some(x.round()).filter(|n| (x - n).abs() <= 1e-12 * x);
    Some(match (whole(f / t), whole(t / f)) {
        (Some(times), _) => (times, 1.0),
        (_, Some(per)) => (1.0, per),
        _ => (f, t),
    })
}

/// The number on the stack, from one unit to another.
pub(crate) fn convert(from: DimVal<'_>, to: DimVal<'_>, b: &mut Body) {
    let Some((times, per)) = factor(from, to) else {
        return;
    };
    if times != 1.0 {
        b.f64_const(times);
        b.f64_mul();
    }
    if per != 1.0 {
        b.f64_const(per);
        b.f64_div();
    }
}

impl<'a> Gen<'_, 'a> {
    /// The names of `object` itself.
    pub fn scope_of(&self, object: usize) -> Scope<'a> {
        let it = &self.objects.all[object];
        let mut env = Env::default();
        match it.kind {
            Kind::Part => env.parts.push(("self", it.def)),
            _ => env.values = self.units_of(object, ""),
        }
        Scope {
            elem: it.def.to_string(),
            env,
            object: Some(object),
            subject: None,
            bound: BTreeMap::new(),
        }
    }

    /// The units of the values of `object`, by their names with `prefix` before.
    pub fn units_of(&self, object: usize, prefix: &str) -> BTreeMap<String, DimVal<'a>> {
        let values = self.objects.all[object].values.iter();
        let unit = |slot: &usize| unit_named(Some(self.objects.slots[*slot].unit));
        values
            .map(|(name, slot)| (format!("{prefix}{name}"), unit(slot)))
            .collect()
    }

    pub fn problem(&self, scope: &Scope<'a>, problem: String) {
        self.problems.borrow_mut().insert(SimProblem {
            element: scope.elem.clone(),
            problem,
        });
    }

    /// Not a number, so that nothing computed from it looks like a result.
    pub fn nothing(&self, scope: &Scope<'a>, problem: String, b: &mut Body) {
        self.problem(scope, problem);
        b.f64_const(f64::NAN);
    }

    pub fn load(&self, slot: usize, b: &mut Body) {
        self.read.borrow_mut().insert(slot);
        b.i32_const(0);
        b.f64_load(Slot::offset(slot));
    }

    pub fn unit(&self, scope: &Scope<'a>, expr: &'a Expr) -> DimVal<'a> {
        unit_in(self.idx, self.calcs, &scope.env, expr)
    }

    /// The value of `formula` in `unit`.
    pub fn formula(&self, scope: &Scope<'a>, formula: &'a Formula, unit: DimVal<'a>, b: &mut Body) {
        match formula.tree() {
            Ok(tree) => self.number_in(scope, tree, unit, b),
            Err(e) => self.nothing(scope, format!("`{}`: {e}", formula.as_str()), b),
        }
    }

    /// Whether `formula` holds, or with `false` whether its opposite does: 1 or 0. Of one that cannot
    /// be computed neither does.
    pub fn condition(&self, scope: &Scope<'a>, formula: &'a Formula, holds: bool, b: &mut Body) {
        match formula.tree() {
            Ok(tree) => self.truth(scope, tree, holds, b),
            Err(e) => {
                self.problem(scope, format!("`{}`: {e}", formula.as_str()));
                b.i32_const(0);
            }
        }
    }

    fn number_in(&self, scope: &Scope<'a>, expr: &'a Expr, unit: DimVal<'a>, b: &mut Body) {
        self.number(scope, expr, b);
        convert(self.unit(scope, expr), unit, b);
    }

    /// The value of `expr` in the unit that [`Gen::unit`] tells.
    fn number(&self, scope: &Scope<'a>, expr: &'a Expr, b: &mut Body) {
        match expr {
            Expr::Num { value, .. } => b.f64_const(*value),
            Expr::WithUnit(inner, _) => self.number(scope, inner, b),
            Expr::Neg(inner) => {
                self.number(scope, inner, b);
                b.f64_neg();
            }
            Expr::Ref(path) => self.name(scope, path, b),
            Expr::Call(name, args) => self.call(scope, name, args, b),
            Expr::If(cond, then, other) => {
                self.truth(scope, cond, true, b);
                let (left, right) = (self.unit(scope, then), self.unit(scope, other));
                b.if_f64();
                self.number(scope, then, b);
                b.else_op();
                self.number(scope, other, b);
                convert(right, left, b);
                b.end();
            }
            Expr::Bin(op @ (BinOp::Add | BinOp::Sub), l, r) => {
                self.both(scope, l, r, b);
                match op {
                    BinOp::Add => b.f64_add(),
                    _ => b.f64_sub(),
                }
            }
            Expr::Bin(op @ (BinOp::Mul | BinOp::Div), l, r) => {
                self.number(scope, l, b);
                self.number(scope, r, b);
                match op {
                    BinOp::Mul => b.f64_mul(),
                    _ => b.f64_div(),
                }
            }
            Expr::Bool(_) | Expr::Not(_) | Expr::Bin(..) => {
                self.truth(scope, expr, true, b);
                b.f64_convert_i32_s();
            }
            _ => self.nothing(scope, format!("`{}` is no number", text_of(expr)), b),
        }
    }

    /// `l` and `r` in the unit of `l`.
    fn both(&self, scope: &Scope<'a>, l: &'a Expr, r: &'a Expr, b: &mut Body) {
        let (left, right) = (self.unit(scope, l), self.unit(scope, r));
        self.number(scope, l, b);
        self.number(scope, r, b);
        convert(right, left, b);
    }

    /// Whether `expr` is `wanted`: 1 or 0. What is not a number is neither true nor false, so that
    /// `not (a > b)` is asked as `a <= b`.
    fn truth(&self, scope: &Scope<'a>, expr: &'a Expr, wanted: bool, b: &mut Body) {
        match expr {
            Expr::Bool(v) => b.i32_const(i32::from(*v == wanted)),
            Expr::Not(inner) => self.truth(scope, inner, !wanted, b),
            Expr::Bin(op @ (BinOp::And | BinOp::Or), l, r) => {
                self.truth(scope, l, wanted, b);
                self.truth(scope, r, wanted, b);
                match (*op == BinOp::And) == wanted {
                    true => b.i32_and(),
                    false => b.i32_or(),
                }
            }
            Expr::Bin(
                op @ (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne),
                l,
                r,
            ) => self.compare(scope, (*op, l, r), wanted, b),
            other => {
                // Not `!= 0`, which also holds for what is not a number.
                self.number(scope, other, b);
                b.f64_abs();
                b.f64_const(0.0);
                match wanted {
                    true => b.f64_gt(),
                    false => b.f64_le(),
                }
            }
        }
    }

    fn compare(
        &self,
        scope: &Scope<'a>,
        (op, l, r): (BinOp, &'a Expr, &'a Expr),
        wanted: bool,
        b: &mut Body,
    ) {
        let (left, right) = (self.unit(scope, l), self.unit(scope, r));
        self.finite(scope, l, b);
        self.finite(scope, r, b);
        convert(right, left, b);
        match (op, wanted) {
            (BinOp::Lt, true) | (BinOp::Ge, false) => b.f64_lt(),
            (BinOp::Le, true) | (BinOp::Gt, false) => b.f64_le(),
            (BinOp::Gt, true) | (BinOp::Le, false) => b.f64_gt(),
            (BinOp::Ge, true) | (BinOp::Lt, false) => b.f64_ge(),
            (BinOp::Eq, true) | (BinOp::Ne, false) => b.f64_eq(),
            // Not `!=`, which holds for what is not a number.
            _ => {
                b.f64_sub();
                b.f64_abs();
                b.f64_const(0.0);
                b.f64_gt();
            }
        }
    }

    /// The value of `expr`; not a number if it is infinite, as after a division by zero.
    fn finite(&self, scope: &Scope<'a>, expr: &'a Expr, b: &mut Body) {
        self.number(scope, expr, b);
        if !matches!(expr, Expr::Num { .. } | Expr::WithUnit(..)) {
            let function = self.math.index(MathFn::Finite);
            b.call(function.expect("`require_math` asks for it with each comparison"));
        }
    }

    /// Where the value of the name `path` is.
    pub fn place(&self, scope: &Scope<'a>, path: &[String]) -> Option<Place<'a>> {
        if let Some(place) = scope.bound.get(&path.join(".")) {
            return Some(place.clone());
        }
        let object = scope.object?;
        let is_prefix = |name: &str| scope.env.parts.iter().any(|(n, _)| *n == name);
        let inner = match path {
            [first, rest @ ..] if !rest.is_empty() && is_prefix(first) => rest,
            all => all,
        };
        let slot = match scope.subject {
            Some(subject) if inner.len() < path.len() => self.objects.slot(subject, inner),
            Some(subject) => {
                let own = self.objects.slot(object, path);
                own.or_else(|| self.objects.slot(subject, path))
            }
            None => {
                let slot = self.objects.slot(object, inner);
                slot.or_else(|| self.objects.slot(object, path))
            }
        };
        slot.map(Place::Slot)
    }

    fn name(&self, scope: &Scope<'a>, path: &[String], b: &mut Body) {
        let unit = scope.env.unit_of(self.idx, path);
        let (Some(place), Some(unit)) = (self.place(scope, path), unit) else {
            return self.nothing(scope, format!("`{}` has no value", path.join(".")), b);
        };
        let slot_unit = |slot: usize| unit_named(Some(self.objects.slots[slot].unit));
        match place {
            Place::Nothing => b.f64_const(f64::NAN),
            Place::Local(index) => b.local_get(index),
            Place::Slot(slot) => {
                if matches!(self.objects.slots[slot].start, Start::Text) {
                    return self.nothing(scope, format!("`{}` is no number", path.join(".")), b);
                }
                self.load(slot, b);
                convert(slot_unit(slot), unit, b);
            }
            Place::Formula(formula) => self.formula(scope, formula, unit, b),
            Place::Total(parts) => {
                b.f64_const(0.0);
                for (slot, count) in parts {
                    self.load(slot, b);
                    convert(slot_unit(slot), unit, b);
                    if count != 1.0 {
                        b.f64_const(count);
                        b.f64_mul();
                    }
                    b.f64_add();
                }
            }
        }
    }

    fn call(&self, scope: &Scope<'a>, name: &str, args: &'a [Expr], b: &mut Body) {
        let short = called_name(name);
        if let Some(function) = self.calc_fns.get(short) {
            let params = self.calcs.get(short).map(|sig| &sig.params);
            for (i, arg) in args.iter().enumerate() {
                let unit = params.and_then(|p| p.get(i)).map(|(_, unit)| unit.as_str());
                self.number_in(scope, arg, unit_named(unit), b);
            }
            b.call(*function);
            return;
        }
        let units: Vec<_> = args.iter().map(|a| self.unit(scope, a)).collect();
        let helper = MathFn::for_call(short, args);
        let taken = helper.map_or(args.len(), |(_, count)| count);
        for (arg, unit) in args
            .iter()
            .zip(argument_units(short, args, &units))
            .take(taken)
        {
            self.number_in(scope, arg, unit, b);
        }
        match (short, args.len()) {
            ("abs", 1) => b.f64_abs(),
            ("floor", 1) => b.f64_floor(),
            ("ceil", 1) => b.f64_ceil(),
            ("trunc", 1) => b.f64_trunc(),
            ("nearest", 1) => b.f64_nearest(),
            ("sqrt", 1) => b.f64_sqrt(),
            ("min", 2) => b.f64_min(),
            ("max", 2) => b.f64_max(),
            ("copysign", 2) => b.f64_copysign(),
            _ => match helper.and_then(|(f, _)| self.math.index(f)) {
                Some(function) => b.call(function),
                None => {
                    (0..taken).for_each(|_| b.drop_op());
                    self.nothing(scope, format!("`{name}` is not in the model"), b);
                }
            },
        }
    }
}

/// The unit in which a function of the language takes each argument, so that its result is in the
/// one that [`math_unit`] tells.
pub(crate) fn argument_units<'a>(
    name: &str,
    args: &[Expr],
    units: &[DimVal<'a>],
) -> Vec<DimVal<'a>> {
    match name {
        "abs" | "floor" | "ceil" | "trunc" | "nearest" | "round" | "copysign" => units.to_vec(),
        "min" | "max" | "clamp" | "atan2" => {
            let all = units.iter().copied().reduce(DimVal::add);
            vec![all.unwrap_or(DimVal::UNKNOWN); units.len()]
        }
        "sqrt" | "pow" if math_unit(name, args, units).kind != DimKind::Unknown => units.to_vec(),
        "sqrt" | "pow" => {
            // A dimension that cannot be told: at least the number is in base units.
            let base = |u: &DimVal<'a>| match u.kind {
                DimKind::Known => DimVal::known(Unit {
                    scale: Some(1.0),
                    ..u.unit
                }),
                _ => *u,
            };
            units.iter().map(base).collect()
        }
        _ => vec![plain(); units.len()],
    }
}

/// Notes the functions that `expr` needs from the library.
pub(crate) fn require_math(expr: &Expr, math: &mut MathLib) {
    match expr {
        Expr::WithUnit(e, _) | Expr::Neg(e) | Expr::Not(e) => require_math(e, math),
        Expr::Bin(op, l, r) => {
            if matches!(
                op,
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
            ) {
                math.require(MathFn::Finite);
            }
            require_math(l, math);
            require_math(r, math);
        }
        Expr::If(c, t, e) => [c, t, e].into_iter().for_each(|e| require_math(e, math)),
        Expr::Call(name, args) => {
            if let Some((function, _)) = MathFn::for_call(called_name(name), args) {
                math.require(function);
            }
            args.iter().for_each(|a| require_math(a, math));
        }
        _ => {}
    }
}

/// The names that `expr` reads.
pub(crate) fn names_in<'e>(expr: &'e Expr, out: &mut Vec<&'e [String]>) {
    match expr {
        Expr::Ref(path) => out.push(path),
        Expr::WithUnit(e, _) | Expr::Neg(e) | Expr::Not(e) => names_in(e, out),
        Expr::Bin(_, l, r) | Expr::Range(l, r) => {
            names_in(l, out);
            names_in(r, out);
        }
        Expr::If(c, t, e) => [c, t, e].into_iter().for_each(|e| names_in(e, out)),
        Expr::Call(_, args) => args.iter().for_each(|a| names_in(a, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factor_is_whole_where_it_can_be() {
        let of = |from: &'static str, to: &'static str| {
            factor(DimVal::from_unit(from), DimVal::from_unit(to))
        };
        assert_eq!(of("kg", "g"), Some((1000.0, 1.0)));
        assert_eq!(of("g", "kg"), Some((1.0, 1000.0)));
        assert_eq!(of("km", "mm"), Some((1e6, 1.0)));
        assert_eq!(of("mm", "km"), Some((1.0, 1e6)));
        let (f, t) = of("km/h", "m/s").unwrap();
        assert!((f / t - 1.0 / 3.6).abs() < 1e-15);
        assert_eq!(of("kg", "kg"), None, "the same");
        assert_eq!(of("km", "g"), None, "another dimension");
        assert_eq!(factor(DimVal::from_unit("kg"), DimVal::UNKNOWN), None);
        assert_eq!(factor(DimVal::UNKNOWN, DimVal::from_unit("kg")), None);
    }
}
