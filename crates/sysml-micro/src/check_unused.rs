//! What is declared and then makes no difference: often the rest of a formula or a line that is missing.

use std::collections::BTreeSet;

use sysml_ir::names::last;
use sysml_ir::{CalcDef, Formula, RequirementDef, StateDef};

use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::lower::RANKS;
use crate::wasm_expr::names_in;

pub(crate) fn check_unused(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, c) in &idx.user_calcs {
        check_calc(&format!("{pkg}::{}", c.name), c, diags);
    }
    for (pkg, r) in &idx.user_reqs {
        check_requirement(&format!("{pkg}::{}", r.name), r, diags);
    }
    let shown: BTreeSet<&str> = idx
        .user_parts
        .iter()
        .flat_map(|(_, p)| &p.exhibit_states)
        .filter_map(|s| s.type_name.as_deref().map(last))
        .collect();
    for (pkg, s) in &idx.user_states {
        check_state(&format!("{pkg}::{}", s.name), s, &shown, diags);
    }
}

/// The first name of each path in `formulas`: `h` of `h.power`.
fn used<'f>(formulas: impl IntoIterator<Item = &'f Formula>) -> BTreeSet<&'f str> {
    let mut paths = Vec::new();
    let trees = formulas.into_iter().filter_map(|f| f.tree().ok());
    trees.for_each(|tree| names_in(tree, &mut paths));
    paths.iter().map(|path| path[0].as_str()).collect()
}

fn check_calc(element: &str, c: &CalcDef, diags: &mut Vec<MicroDiagnostic>) {
    let locals = c.locals.iter();
    let used = used(locals.clone().map(|l| &l.expr).chain([&c.result_expr]));
    let params = c.params.iter().map(|p| &p.name);
    for name in params.chain(locals.map(|l| &l.name)) {
        if !used.contains(name.as_str()) {
            diags.push(MicroDiagnostic::warning(
                "never_used",
                element,
                format!("the result does not depend on `{name}`"),
                format!("use `{name}` in the formula, or remove it"),
            ));
        }
    }
}

fn check_requirement(element: &str, r: &RequirementDef, diags: &mut Vec<MicroDiagnostic>) {
    let conditions = r.require_constraints.iter().chain(&r.assume_constraints);
    let values = r.attributes.iter().filter_map(|a| a.value.as_ref());
    let used = used(conditions.clone().chain(values));
    let names = r.attributes.iter().filter_map(|a| a.name.as_ref());
    let is_unused = |n: &&String| !used.contains(n.as_str()) && !RANKS.contains(&n.as_str());
    let unused: Vec<_> = names.filter(is_unused).collect();
    if conditions.count() == 0 && !unused.is_empty() {
        diags.push(MicroDiagnostic::warning(
            "nothing_required",
            element,
            format!(
                "it has values, but no `require`, so every design satisfies `{}`",
                r.name
            ),
            "say what has to hold: `require actual <= limit`",
        ));
        return;
    }
    for name in unused {
        diags.push(MicroDiagnostic::warning(
            "never_used",
            element,
            format!("no `require` uses `{name}`"),
            format!("compare `{name}` with something in a `require`, or remove it"),
        ));
    }
}

fn check_state(
    element: &str,
    s: &StateDef,
    shown: &BTreeSet<&str>,
    diags: &mut Vec<MicroDiagnostic>,
) {
    if s.initial_state.is_none() && !s.states.is_empty() {
        diags.push(MicroDiagnostic::warning(
            "no_initial",
            element,
            format!("`{}` does not say in which mode it starts", s.name),
            format!("add `initial {}`", s.states[0].name),
        ));
    }
    if let (Some(subject), false) = (&s.subject_type, shown.contains(s.name.as_str())) {
        diags.push(MicroDiagnostic::warning(
            "not_exhibited",
            element,
            format!(
                "it is a state of `{subject}`, but no part exhibits `{}`",
                s.name
            ),
            format!("add `exhibit {}` to `part {subject}`", s.name),
        ));
    }
}
