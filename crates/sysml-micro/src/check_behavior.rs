//! Checks of what a model does: `calc`s and the laws among them, actions, and the conditions and
//! times of states.

use std::collections::{BTreeMap, BTreeSet};

use sysml_core::units::{DimKind, DimVal};
use sysml_ir::expr::Expr;
use sysml_ir::names::last;
use sysml_ir::{
    ActionDef, ActionNode, CalcDef, Direction, Formula, ItemDef, StateDef, TriggerKind,
};

use crate::check_exprs::truths;
use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::infer::{unit_named, CalcSig, CalcSigs, Env, Infer};

pub(crate) fn check_behavior<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    diags: &mut Vec<MicroDiagnostic>,
) {
    check_calls_end(idx, diags);
    let mut laws = BTreeMap::new();
    for (pkg, c) in &idx.user_calcs {
        let Some(sig) = calcs.get(&c.name) else {
            continue;
        };
        let elem = format!("{pkg}::{}", c.name);
        check_calc(idx, calcs, &elem, c, sig, diags);
        if let Some(field) = &c.rate_of {
            check_law(idx, &elem, field, sig, diags);
            if let Some(other) = laws.insert(field, &c.name) {
                diags.push(MicroDiagnostic::error(
                    "duplicate_rate",
                    elem,
                    format!("`{field}` already has a law: `{other}`"),
                    "add the two rates in one `calc`",
                ));
            }
        }
    }
    for (pkg, a) in &idx.user_actions {
        check_action(idx, calcs, &format!("{pkg}::{}", a.name), a, diags);
    }
    for (pkg, s) in &idx.user_states {
        check_conditions(idx, calcs, &format!("{pkg}::{}", s.name), s, diags);
    }
}

fn check_calc_params<'a>(
    elem: &str,
    c: &'a CalcDef,
    sig: &'a CalcSig,
    env: &mut Env<'a>,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let units = sig.params.iter().map(|(name, unit)| (name.as_str(), unit));
    for (name, unit) in units.chain([("->", &sig.returns)]) {
        let dim = unit_named(Some(unit));
        if dim.kind == DimKind::Unknown {
            diags.push(MicroDiagnostic::error(
                "bad_unit_symbol",
                format!("{elem}::{name}"),
                format!("unknown calc parameter unit `{unit}`"),
                "use an SI unit symbol or `1` for dimensionless",
            ));
        }
        env.values.insert(name.into(), dim);
    }
    if crate::wasm_math::is_function(&c.name) {
        diags.push(MicroDiagnostic::error(
            "reserved_name",
            elem,
            format!("`{}` is a function of the language", c.name),
            "call it without declaring it, or give the `calc` another name",
        ));
    }
}

fn check_calc<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    elem: &str,
    c: &'a CalcDef,
    sig: &'a CalcSig,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut env = Env::default();
    check_calc_params(elem, c, sig, &mut env, diags);
    let mut read = |env: &Env<'a>, formula| {
        let code = "mixed_units_calc";
        let mut infer = Infer {
            idx,
            calcs,
            env,
            code,
            elem,
            diags,
        };
        infer.formula(formula)
    };
    for local in &c.locals {
        let unit = read(&env, &local.expr);
        env.values.insert(local.name.clone(), unit);
    }
    let got = read(&env, &c.result_expr);
    let returns = unit_named(Some(&sig.returns));
    if !returns.compatible(got) {
        diags.push(MicroDiagnostic::error(
            "mixed_units_calc",
            elem,
            format!(
                "calc `{}` declares return unit `{}`, but `{}` is another quantity",
                last(elem),
                sig.returns,
                c.result_expr.as_str()
            ),
            "fix the return unit or the expression in the calc body",
        ));
    }
}

/// `calc cool(temp: K) -> K/s (rate_of: Plate::temp)`: a value of `Plate`, computed from others.
fn check_law(
    idx: &SymIndex<'_>,
    elem: &str,
    field: &str,
    sig: &CalcSig,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut error = |code: &str, problem: String, fix: String| {
        diags.push(MicroDiagnostic::error(code, elem, problem, fix));
    };
    let name = last(field);
    let owner = field
        .strip_suffix(name)
        .and_then(|s| s.strip_suffix("::"))
        .unwrap_or("");
    let Some(unit) = idx.value_unit(owner, &[name]) else {
        let problem = format!("`rate_of: {field}` names no attribute of a part");
        let fix = "write `rate_of: Part::attribute` with an attribute that the part declares";
        return error("unknown_rate_field", problem, fix.into());
    };
    let per_second = unit_named(Some(unit)).div(DimVal::from_unit("s"));
    if !unit_named(Some(&sig.returns)).compatible(per_second) {
        let unit = if unit.is_empty() { "1" } else { unit };
        error(
            "bad_rate_unit",
            format!(
                "the rate of `{field}` [{unit}] is per second, not in [{}]",
                sig.returns
            ),
            format!("return the change in one second: `-> {unit}/s`"),
        );
    }
    for (param, declared) in &sig.params {
        let Some(unit) = idx.value_unit(owner, &[param]) else {
            error(
                "unknown_rate_input",
                format!("`{param}` is not an attribute of `{owner}`, so the law has no value for it"),
                format!("name the parameter like an attribute of `{owner}`, or declare `attr {param}` on it"),
            );
            continue;
        };
        if !unit_named(Some(declared)).compatible(unit_named(Some(unit))) {
            error(
                "bad_rate_input_unit",
                format!("`{param}` is in [{unit}] on `{owner}`, and the law takes [{declared}]"),
                format!("declare the parameter as `{param}: {unit}`"),
            );
        }
    }
}

/// A `calc` that calls itself, by way of others or not, never gives a value.
fn check_calls_end(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    let mut calls: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (_, c) in &idx.user_calcs {
        let of_calc = calls.entry(&c.name).or_default();
        let formulas = c.locals.iter().map(|l| &l.expr).chain([&c.result_expr]);
        formulas
            .filter_map(|f| f.tree().ok())
            .for_each(|e| called(e, of_calc));
    }
    for (pkg, c) in &idx.user_calcs {
        let mut next: Vec<&str> = calls[c.name.as_str()].iter().copied().collect();
        let mut seen = BTreeSet::new();
        while let Some(name) = next.pop() {
            if name == c.name {
                diags.push(MicroDiagnostic::error(
                    "calc_cycle",
                    format!("{pkg}::{name}"),
                    format!("calc `{name}` calls itself and never gives a value"),
                    "write the formula without the call",
                ));
                break;
            }
            if seen.insert(name) {
                next.extend(calls.get(name).into_iter().flatten());
            }
        }
    }
}

fn called<'e>(expr: &'e Expr, out: &mut BTreeSet<&'e str>) {
    match expr {
        Expr::Call(name, args) => {
            out.insert(last(name));
            args.iter().for_each(|a| called(a, out));
        }
        Expr::WithUnit(e, _) | Expr::Neg(e) | Expr::Not(e) => called(e, out),
        Expr::Bin(_, l, r) | Expr::Range(l, r) => {
            called(l, out);
            called(r, out);
        }
        Expr::If(c, t, e) => [c, t, e].into_iter().for_each(|e| called(e, out)),
        _ => {}
    }
}

fn check_action<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    elem: &str,
    action: &'a ActionDef,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut env = Env::default();
    let param = action.params.first();
    let subject = param.and_then(|p| Some((p.name.as_deref()?, p.type_name.as_deref()?)));
    env.parts.extend(subject);
    let read_only = param.is_some_and(|p| p.direction == Some(Direction::In));
    for step in &action.body {
        let ActionNode::Assign { target, value } = &step.node else {
            continue;
        };
        let env = &env;
        let code = "mixed_units_action";
        let mut infer = Infer {
            idx,
            calcs,
            env,
            code,
            elem,
            diags,
        };
        let got = infer.formula(value);
        let path: Vec<&str> = target.split('.').collect();
        let field = subject.and_then(|(name, part)| {
            let inner = path.strip_prefix(&[name]).unwrap_or(&path);
            idx.value_unit(part, inner)
        });
        let Some(unit) = field else {
            let on = subject.map_or("no part", |(_, part)| part);
            infer.error(
                "unknown_action_field",
                format!("`{}` is not an attribute of `{on}`", target.as_str()),
                "assign an attribute of the parameter: `action Heat(h: &mut Heater) { h.power = 5.0 [W] }`",
            );
            continue;
        };
        if read_only {
            let (name, part) = subject.unwrap_or_default();
            infer.error(
                "write_to_read_only",
                format!(
                    "`{}` is changed, but `{name}: &{part}` can only be read",
                    target.as_str()
                ),
                format!("write `{name}: &mut {part}`"),
            );
        }
        let left = unit_named(Some(unit));
        infer.same("=", (target.as_str(), left), (value.as_str(), got));
    }
}

fn event_env<'a>(idx: &SymIndex<'a>, parts: &[(&'a str, &'a str)], trigger: &str) -> Env<'a> {
    let mut with_event = Env {
        parts: parts.to_vec(),
        ..Env::default()
    };
    for item in event_items(idx, trigger) {
        for a in &item.attributes {
            let Some(name) = a.known_as() else { continue };
            let unit = unit_named(a.unit.as_deref());
            with_event
                .values
                .entry(format!("event.{name}"))
                .or_insert(unit);
        }
        with_event.truths.extend(truths("event.", &item.attributes));
    }
    with_event
}

fn check_conditions<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    elem: &str,
    state: &'a StateDef,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut env = Env::default();
    if let Some(part) = &state.subject_type {
        env.parts
            .extend(["target", "subject"].map(|name| (name, part.as_str())));
    }
    for tr in &state.transitions {
        // What the event brings can be read when it comes, not by a `when` that waits.
        let with_event = tr
            .trigger
            .as_deref()
            .map(|ev| event_env(idx, &env.parts, ev))
            .unwrap_or_else(|| Env {
                parts: env.parts.clone(),
                ..Env::default()
            });
        let code = "mixed_units_guard";
        if let Some(guard) = &tr.guard {
            let env = &with_event;
            Infer {
                idx,
                calcs,
                env,
                code,
                elem,
                diags,
            }
            .condition(guard);
        }
        let Some(timing) = &tr.timing else { continue };
        let env = &env;
        let mut infer = Infer {
            idx,
            calcs,
            env,
            code,
            elem,
            diags,
        };
        match timing.kind {
            TriggerKind::After => {
                let unit = infer.formula(&timing.expr);
                check_time(elem, &timing.expr, unit, diags);
            }
            _ => infer.condition(&timing.expr),
        }
    }
}

/// The item `event` and those that it is a kind of.
fn event_items<'a>(idx: &SymIndex<'a>, event: &str) -> Vec<&'a ItemDef> {
    let mut out = Vec::new();
    let mut next = Some(last(event).to_string());
    let mut seen = BTreeSet::new();
    while let Some(name) = next.take().filter(|n| seen.insert(n.clone())) {
        let Some(item) = idx.items.get(&name) else {
            break;
        };
        out.push(*item);
        next = item.specializes.first().map(|b| last(b).to_string());
    }
    out
}

fn check_time(elem: &str, time: &Formula, unit: DimVal<'_>, diags: &mut Vec<MicroDiagnostic>) {
    let text = time.as_str();
    let (problem, fix) = match unit.kind {
        DimKind::Wildcard => (
            format!("`after {text}` has no time unit"),
            "write `after <value> [s]`",
        ),
        DimKind::Known if unit.compatible(DimVal::from_unit("s")) => return,
        _ => (
            format!("`after {text}` requires a time unit compatible with `s`"),
            "change the unit to `[s]` (convert ms/min accordingly)",
        ),
    };
    diags.push(MicroDiagnostic::error(
        "after_wrong_unit",
        elem,
        problem,
        fix,
    ));
}
