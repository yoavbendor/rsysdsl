//! One constraint of the space at one instance of the part that satisfies its requirement.

use std::collections::BTreeSet;

use sysml_ir::expr::{BinOp, Expr};
use sysml_ir::{
    BudgetRole, Model, PartDef, RequirementBinding, RequirementDef, SatisfyStmt, Verdict,
};

use super::{role_unit, Outcome, SpaceConstraint, UnboundAttr};
use crate::budget::subtree_totals;
use crate::expr_eval::{Evaluator, PartScope, RequirementScope, Value};
use crate::roles::RoleIndex;

impl Outcome {
    /// A verdict that is not that of a comparison, and why.
    pub(super) fn because(verdict: Verdict, reasons: Vec<String>) -> Self {
        Self {
            verdict,
            margin: None,
            reasons,
        }
    }
}

/// The constraint `c` at one instance of the part that satisfies `req` with its statement number
/// `satisfy`.
pub(super) fn eval_at(
    (m, idx, ev): (&Model, &RoleIndex<'_>, &Evaluator<'_>),
    c: &SpaceConstraint,
    req: &RequirementDef,
    (satisfied_by, satisfy): (&str, usize),
    inst: &PartDef,
    unbound: &mut Vec<UnboundAttr>,
) -> Outcome {
    let error = |reason: String| Outcome::because(Verdict::Error, vec![reason]);
    let Some(atom) = &c.atom else {
        return error(format!("`{}` does not parse", c.constraint));
    };
    // The satisfy statement (with its bindings) from the satisfier's definition.
    let satisfier = idx.get(satisfied_by);
    let Some(sat) = satisfier.and_then(|d| d.satisfies.get(satisfy)) else {
        let name = &req.name;
        return error(format!("satisfy of `{name}` not found on `{satisfied_by}`"));
    };
    let mut scope = scope_at(m, req, sat, idx, inst);
    for b in &sat.bindings {
        match bound_value(b, inst, idx, ev) {
            Ok(Some(v)) => scope.set_value(&b.attribute, v),
            Ok(None) => {}
            Err(e) => return error(e),
        }
    }
    if let Some(outcome) = unless_assumed(req, &scope, ev, inst) {
        return outcome;
    }
    let bound: BTreeSet<&str> = sat.bindings.iter().map(|b| b.attribute.as_str()).collect();
    let v = match ev.eval(atom, &scope) {
        Ok(v) => v,
        Err(e) => return error(format!("at `{}`: {e}", inst.name)),
    };
    if let Some(is_met) = v.truth() {
        let verdict = if is_met { Verdict::Pass } else { Verdict::Fail };
        return Outcome {
            verdict,
            margin: margin_of(atom, &bound, &scope, ev),
            reasons: Vec::new(),
        };
    }
    let reasons = v.reasons();
    // Unknown operands that are unbound requirement attributes.
    let mut refs = Vec::new();
    collect_refs(atom, &mut refs);
    for attribute in refs.into_iter().filter(|r| !bound.contains(r.as_str())) {
        let of_it = format!("`{attribute}`");
        if let Some(reason) = reasons.iter().find(|x| x.starts_with(&of_it)) {
            unbound.push(UnboundAttr {
                requirement: req.short_name.clone().unwrap_or_else(|| req.name.clone()),
                attribute,
                satisfied_by: satisfied_by.to_string(),
                reason: reason.clone(),
            });
        }
    }
    Outcome::because(Verdict::Unknown, reasons)
}

/// What the design gives for `b`: a value of the part, or the total of all in it.
fn bound_value(
    b: &RequirementBinding,
    inst: &PartDef,
    idx: &RoleIndex<'_>,
    ev: &Evaluator<'_>,
) -> Result<Option<Value>, String> {
    let name = &inst.name;
    let Some(role) = b.total else {
        let Some(expr) = &b.value else {
            return Ok(None);
        };
        let value = ev.value_of(expr, &PartScope::new(idx, inst));
        let what = format!("binding `{} = {expr}` at `{name}`", b.attribute);
        return value.map(Some).map_err(|e| format!("{what}: {e}"));
    };
    let t = subtree_totals(idx, name);
    let d = match role {
        BudgetRole::Mass => 0,
        BudgetRole::Power => 1,
        BudgetRole::WasteHeat => 2,
        _ => 3,
    };
    let unit = Some(role_unit(role)).filter(|u| !u.is_empty());
    if t.open[d].is_empty() {
        return Ok(Some(Value::number(t.totals[d], unit)));
    }
    let (role, why) = (role.as_str(), t.open[d].join("; "));
    let why = format!("budget({role}) of `{name}` is not summable: {why}");
    Ok(Some(Value::unknown_number(unit, why)))
}

/// The outcome if not all assumptions of `req` hold: one that is false makes the requirement not
/// applicable here.
fn unless_assumed(
    req: &RequirementDef,
    scope: &RequirementScope<'_>,
    ev: &Evaluator<'_>,
    inst: &PartDef,
) -> Option<Outcome> {
    req.assume_constraints.iter().find_map(|a| {
        let v = match ev.value_of(a, scope) {
            Ok(v) => v,
            Err(e) => {
                let reason = format!("assume `{a}`: {e}");
                return Some(Outcome::because(Verdict::Error, vec![reason]));
            }
        };
        match v.truth() {
            Some(true) => None,
            Some(false) => {
                let name = &inst.name;
                let reason = format!("not applicable at `{name}`: assume `{a}` is false");
                Some(Outcome::because(Verdict::Pass, vec![reason]))
            }
            None => Some(Outcome::because(Verdict::Unknown, v.reasons())),
        }
    })
}

fn collect_refs(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Ref(p) if p.len() == 1 => out.push(p[0].clone()),
        Expr::Bin(_, l, r) => {
            collect_refs(l, out);
            collect_refs(r, out);
        }
        Expr::Neg(x) | Expr::Not(x) | Expr::WithUnit(x, _) => collect_refs(x, out),
        Expr::If(a, b, c) => {
            collect_refs(a, out);
            collect_refs(b, out);
            collect_refs(c, out);
        }
        Expr::Call(_, args) => args.iter().for_each(|a| collect_refs(a, out)),
        _ => {}
    }
}

/// Worst instance decides: any fail -> fail (smallest margin), else any error -> error, else
/// any unknown -> unknown, else pass (smallest margin).
pub(super) fn combine_instances(per: Vec<Outcome>) -> Outcome {
    let pick = |v: Verdict| per.iter().filter(move |o| o.verdict == v);
    let min_margin = |it: &mut dyn Iterator<Item = &Outcome>| {
        it.filter_map(|o| o.margin)
            .fold(None, |a: Option<f64>, m| Some(a.map_or(m, |a| a.min(m))))
    };
    for v in [Verdict::Fail, Verdict::Error, Verdict::Unknown] {
        if pick(v).next().is_some() {
            let mut reasons: Vec<String> = Vec::new();
            for o in pick(v) {
                for r in &o.reasons {
                    if !reasons.contains(r) {
                        reasons.push(r.clone());
                    }
                }
            }
            return Outcome {
                verdict: v,
                margin: if v == Verdict::Fail {
                    min_margin(&mut pick(v))
                } else {
                    None
                },
                reasons,
            };
        }
    }
    let margin = min_margin(&mut per.iter());
    Outcome {
        verdict: Verdict::Pass,
        margin,
        reasons: Vec::new(),
    }
}

/// Signed slack of a comparison atom (`l <= r` -> `r - l`) in the unit of the limit, when both
/// sides are known numbers.
fn margin_of(
    atom: &Expr,
    bound: &BTreeSet<&str>,
    scope: &RequirementScope<'_>,
    ev: &Evaluator<'_>,
) -> Option<f64> {
    let Expr::Bin(op, l, r) = atom else {
        return None;
    };
    let (more, less) = match op {
        BinOp::Le | BinOp::Lt => (r, l),
        BinOp::Ge | BinOp::Gt => (l, r),
        _ => return None,
    };
    let slack = Expr::Bin(BinOp::Sub, more.clone(), less.clone());
    let Value::Num(slack) = ev.eval(&slack, scope).ok()? else {
        return None;
    };
    slack.value_in(&comparison_meta(atom, scope, bound).0)
}

/// What the names of `req` mean for the part that `sat` in `inst` is about.
fn scope_at<'s>(
    m: &'s Model,
    req: &'s RequirementDef,
    sat: &'s SatisfyStmt,
    idx: &'s RoleIndex<'s>,
    inst: &'s PartDef,
) -> RequirementScope<'s> {
    let scope = RequirementScope::new(m, req).about(satisfier(sat, idx, inst));
    scope.with_actors(idx, req)
}

/// The part that `sat` is about: `inst`, or what `by battery.cell` names in it.
fn satisfier<'i, 'a>(
    sat: &SatisfyStmt,
    idx: &'i RoleIndex<'a>,
    inst: &'a PartDef,
) -> Option<PartScope<'i, 'a>> {
    let path = sat.by.as_deref().filter(|by| *by != "self");
    let mut path = path.iter().flat_map(|by| by.split('.'));
    path.try_fold(PartScope::new(idx, inst), |p, name| p.part(name))
}

/// Unit and limit attribute of a comparison atom: the unit of the limit, if it has one. The limit is a side that is a plain reference
/// to an unbound, non-evidence requirement attribute with a literal value.
pub(super) fn comparison_meta(
    atom: &Expr,
    scope: &RequirementScope<'_>,
    bound: &BTreeSet<&str>,
) -> (String, Option<String>, f64) {
    let Expr::Bin(op, l, r) = atom else {
        return (String::new(), None, 1.0);
    };
    if !matches!(op, BinOp::Le | BinOp::Lt | BinOp::Ge | BinOp::Gt) {
        return (String::new(), None, 1.0);
    }
    let name = |e: &Expr| match e {
        Expr::Ref(p) if p.len() == 1 => Some(p[0].clone()),
        _ => None,
    };
    let is_limit = |e: &Expr| {
        let n = name(e)?;
        (!bound.contains(n.as_str()) && !scope.is_evidence(&n) && scope.literal_of(&n).is_some())
            .then_some(n)
    };
    let written = |e: &Expr| match e {
        Expr::WithUnit(_, unit) => Some(unit.clone()),
        _ => None,
    };
    let unit = [is_limit(r), is_limit(l), name(l), name(r)]
        .into_iter()
        .flatten()
        .find_map(|n| scope.unit_of(&n))
        .or_else(|| written(r).or_else(|| written(l)))
        .unwrap_or_default();
    let upper = matches!(op, BinOp::Le | BinOp::Lt);
    // `x <= L` / `L >= x`: raising L relaxes; `L <= x` / `x >= L`: lowering L relaxes.
    match (is_limit(r), is_limit(l)) {
        (Some(n), _) => (unit, Some(n), if upper { 1.0 } else { -1.0 }),
        (None, Some(n)) => (unit, Some(n), if upper { -1.0 } else { 1.0 }),
        _ => (unit, None, 1.0),
    }
}
