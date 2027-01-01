//! Units and names in requirements, in values that are formulas, and in `satisfy`.

use std::collections::BTreeMap;

use sysml_core::units::{unit_mismatch, DimKind, DimVal};
use sysml_ir::expr::Expr;
use sysml_ir::names::{closest, last};
use sysml_ir::{AttributeUsage, BudgetRole, Formula};

use crate::check_types::{unit_said, SymIndex};
use crate::diag::MicroDiagnostic;
use crate::infer::{unit_named, CalcSigs, Env, Infer};
use crate::lower::ProgramMeta;
use crate::subject::{self, reads_subject};
use crate::wasm_expr::names_in;

pub(crate) fn check_expressions<'a>(
    idx: &SymIndex<'a>,
    meta: &'a ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let calcs = &meta.calc_sigs;
    check_req_constraints(idx, calcs, diags);
    for (pkg, p) in &idx.user_parts {
        let env = Env {
            parts: vec![("self", p.name.as_str())],
            ..Env::default()
        };
        let owner = format!("{pkg}::{}", p.name);
        check_values(idx, calcs, &env, &owner, &p.attributes, diags);
    }
    check_satisfies(idx, meta, diags);
}

fn check_req_constraints<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let mut seen_ids: BTreeMap<String, String> = BTreeMap::new();
    for (pkg, r) in &idx.user_reqs {
        if let Some(id) = &r.short_name {
            if let Some(prev) = seen_ids.insert(id.clone(), format!("{pkg}::{}", r.name)) {
                diags.push(MicroDiagnostic::error(
                    "bad_duplicate_req_id",
                    format!("{pkg}::{}", r.name),
                    format!("duplicate requirement ID `{id}` (already used by `{prev}`)"),
                    "assign a unique requirement ID",
                ));
            }
        }
        let elem = &format!("{pkg}::{}", r.name);
        let named =
            |a: &'a AttributeUsage| Some((a.known_as()?.to_string(), unit_named(unit_said(a))));
        let env = &Env {
            values: r.attributes.iter().filter_map(named).collect(),
            truths: truths("", &r.attributes).collect(),
            parts: subject::names_in_requirement(r),
        };
        check_values(idx, calcs, env, elem, &r.attributes, diags);
        for c in r.require_constraints.iter().chain(&r.assume_constraints) {
            check_condition(idx, calcs, env, elem, c, diags);
        }
    }
    for (pkg, test) in &idx.user_tests {
        let elem = &format!("{pkg}::{}", test.name);
        let env = &Env {
            parts: subject::names_of(&test.subject),
            ..Env::default()
        };
        for c in test.pass_if.iter() {
            check_condition(idx, calcs, env, elem, c, diags);
        }
        for verified in &test.verifies {
            if idx.req(&verified.requirement).is_none() {
                let name = &verified.requirement;
                let known = idx.user_reqs.iter().map(|(_, r)| r.name.as_str());
                let fix = match closest(last(name), known) {
                    Some(meant) => format!("did you mean `{meant}`?"),
                    None => format!("declare `req {name}`, or correct the name"),
                };
                let problem = format!("it verifies `{name}`, but no `req` has that name");
                diags.push(MicroDiagnostic::error("unknown_name", elem, problem, fix));
            }
        }
    }
}

/// What has to be true or false, with units that fit.
fn check_condition<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    env: &Env<'a>,
    elem: &str,
    c: &Formula,
    diags: &mut Vec<MicroDiagnostic>,
) {
    if let Err(e) = c.tree() {
        diags.push(MicroDiagnostic::error(
            "bad_constraint_syntax",
            elem,
            format!("invalid constraint `{}`: {e}", c.as_str()),
            "use valid expression syntax (comparisons, +, -, *, /, and, or, if/then/else)",
        ));
        return;
    }
    let code = "mixed_units_constraint";
    Infer {
        idx,
        calcs,
        env,
        code,
        elem,
        diags,
    }
    .condition(c);
}

/// The names of the attributes that are true or false.
pub(crate) fn truths<'a>(
    prefix: &'a str,
    attrs: &'a [AttributeUsage],
) -> impl Iterator<Item = String> + 'a {
    let are = attrs
        .iter()
        .filter(|a| a.type_name.as_deref() == Some("Boolean"));
    are.filter_map(move |a| Some(format!("{prefix}{}", a.known_as()?)))
}

/// What is written as a value: a formula (`attr p = u * i [W]`), a name, or true or false.
fn check_values<'a>(
    idx: &SymIndex<'a>,
    calcs: &'a CalcSigs,
    env: &Env<'a>,
    owner: &str,
    attrs: &'a [AttributeUsage],
    diags: &mut Vec<MicroDiagnostic>,
) {
    for a in attrs {
        let (Some(name), Some(value)) = (a.known_as(), &a.value) else {
            continue;
        };
        let elem = &format!("{owner}::{name}");
        let code = "mixed_units_value";
        let mut infer = Infer {
            idx,
            calcs,
            env,
            code,
            elem,
            diags,
        };
        if is_formula(a, value) {
            let got = infer.formula(value);
            let declared = unit_named(a.unit.as_deref());
            infer.same("=", (name, declared), (value.as_str(), got));
        } else if a.type_name.as_deref() == Some("Boolean") {
            infer.condition(value);
        } else {
            infer.formula(value);
        }
        if let (false, Some(unit)) = (is_of_numbers(a, value), stray_unit(a)) {
            infer.error(
                "unit_of_no_number",
                format!(
                    "`{}` is no number, but it has the unit `[{unit}]`",
                    value.as_str()
                ),
                "remove the unit, or give a number",
            );
        }
    }
}

/// Whether `value` is computed: not a number, a text, or a value of an enumeration.
pub(crate) fn is_formula(a: &AttributeUsage, value: &Formula) -> bool {
    is_of_numbers(a, value) && number(value).is_none()
}

fn is_of_numbers(a: &AttributeUsage, value: &Formula) -> bool {
    matches!(a.type_name.as_deref(), None | Some("Real" | "Integer"))
        && !matches!(value.tree(), Ok(Expr::Str(_) | Expr::Bool(_)))
}

/// A unit that says something: `[1]` is none.
fn stray_unit(a: &AttributeUsage) -> Option<&str> {
    a.unit.as_deref().filter(|unit| *unit != "1")
}

/// The number that `value` is, if it is one: `5.0`, `-5.0`.
pub(crate) fn number(value: &Formula) -> Option<f64> {
    number_in(value.tree().ok()?)
}

pub(crate) fn number_in(value: &Expr) -> Option<f64> {
    match value {
        Expr::Num { value, .. } => Some(*value),
        Expr::Neg(e) => match &**e {
            Expr::Num { value, .. } => Some(-value),
            _ => None,
        },
        _ => None,
    }
}

fn check_satisfies(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    let expected_ids: BTreeMap<(&str, &str, usize), &str> = meta
        .satisfy_ids
        .iter()
        .map(|(p, part, i, id)| ((p.as_str(), part.as_str(), *i), id.as_str()))
        .collect();
    for (pkg, p) in &idx.user_parts {
        for (i, sat) in p.satisfies.iter().enumerate() {
            let id = expected_ids.get(&(pkg.as_str(), p.name.as_str(), i));
            check_one_satisfy(idx, pkg, p, sat, id.copied(), diags);
        }
    }
}

fn check_one_satisfy(
    idx: &SymIndex<'_>,
    pkg: &str,
    p: &sysml_ir::PartDef,
    sat: &sysml_ir::SatisfyStmt,
    expected_id: Option<&str>,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let elem = format!("{pkg}::{}::satisfy({})", p.name, sat.requirement);
    let Some(req) = idx.req(&sat.requirement) else {
        let msg = format!(
            "part `{}` satisfies unknown requirement `{}`",
            p.name, sat.requirement
        );
        let fix = format!(
            "define `req {}` or fix the `satisfy` target",
            sat.requirement
        );
        diags.push(MicroDiagnostic::error("E002", elem, msg, fix));
        return;
    };
    if let Some(exp) = expected_id {
        if req.short_name.as_deref() != Some(exp) {
            let got = req.short_name.as_deref().unwrap_or("");
            let msg = format!("`id: \"{exp}\"` does not match `{}` ID `{got}`", req.name);
            let fix = "copy the requirement's exact ID string into `id: \"...\"`";
            diags.push(MicroDiagnostic::error(
                "bad_requirement_id",
                &elem,
                msg,
                fix,
            ));
        }
    }
    if let Some(subj) = &req.subject {
        let cp = sat
            .by
            .as_deref()
            .and_then(|b| idx.child_part_type(&p.name, b))
            .unwrap_or(&p.name);
        if !idx.specializes_or_eq(cp, &subj.type_name) {
            let msg = format!(
                "`{cp}` does not specialize requirement subject `{}`",
                subj.type_name
            );
            let fix = format!(
                "satisfy `{}` on a part specializing `{}` or delegate with `by`",
                req.name, subj.type_name
            );
            diags.push(MicroDiagnostic::error(
                "bad_satisfy_subject",
                &elem,
                msg,
                fix,
            ));
        }
    }
    check_bindings(idx, &elem, p, req, &sat.bindings, diags);
    diags.extend(not_linked(idx, &elem, sat, req));
}

/// A condition on values that only the requirement has holds for every design, unless one of them is
/// what was measured (`@evidence`).
fn not_linked(
    idx: &SymIndex<'_>,
    elem: &str,
    sat: &sysml_ir::SatisfyStmt,
    req: &sysml_ir::RequirementDef,
) -> Option<MicroDiagnostic> {
    if reads_subject(idx, req) {
        return None;
    }
    let trees = req.require_constraints.iter().filter_map(|c| c.tree().ok());
    let mut names = Vec::new();
    trees.for_each(|tree| names_in(tree, &mut names));
    let own = names.iter().find(|path| path.len() == 1);
    let is_told = !sat.bindings.is_empty() || names.iter().any(|path| path.len() > 1);
    let is_measured = |a: &sysml_ir::AttributeUsage| {
        a.is_evidence && names.iter().any(|path| a.known_as() == Some(&path[0]))
    };
    let is_told = is_told || req.attributes.iter().any(is_measured);
    if is_told || idx.verified.contains(req.name.as_str()) {
        return None;
    }
    let (name, attribute) = (&req.name, own.map(|path| path[0].as_str())?);
    Some(MicroDiagnostic::warning(
        "not_linked",
        elem,
        format!("no value of the design reaches `{name}`, so nothing is checked: a run says that it does not hold"),
        format!("say which value it limits: `satisfy {name} ... (bind {attribute} = <value of the part>)`, or `budget(mass)` for a sum"),
    ))
}

fn check_role_binding(
    elem: &str,
    attr: &str,
    req_dim: DimVal<'_>,
    role: BudgetRole,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let role_unit = match role {
        BudgetRole::Mass => "kg",
        BudgetRole::Power | BudgetRole::WasteHeat => "W",
        BudgetRole::Latency => "s",
        _ => "",
    };
    if !role_unit.is_empty()
        && req_dim.kind == DimKind::Known
        && !req_dim.unit.dim.eq(DimVal::from_unit(role_unit).unit.dim)
    {
        diags.push(MicroDiagnostic::error(
            "bad_bind_dimension",
            elem,
            format!(
                "`budget({})` dimension does not match `{attr}`",
                role.as_str()
            ),
            format!("use a compatible unit on `{attr}`"),
        ));
    }
}

fn check_bindings(
    idx: &SymIndex<'_>,
    elem: &str,
    owner: &sysml_ir::PartDef,
    req: &sysml_ir::RequirementDef,
    bindings: &[sysml_ir::RequirementBinding],
    diags: &mut Vec<MicroDiagnostic>,
) {
    for b in bindings {
        let Some(req_attr) = req
            .attributes
            .iter()
            .find(|a| a.known_as() == Some(b.attribute.as_str()))
        else {
            diags.push(MicroDiagnostic::error(
                "bad_bind_req_field",
                elem,
                format!(
                    "requirement `{}` has no attribute `{}`",
                    req.name, b.attribute
                ),
                "bind an attribute declared on the requirement",
            ));
            continue;
        };
        let req_dim = unit_named(unit_said(req_attr));
        if let Some(role) = b.total {
            check_role_binding(elem, &b.attribute, req_dim, role, diags);
            continue;
        }
        let Some(val) = &b.value else { continue };
        let path = val.as_str();
        let segments: Vec<&str> = path.split('.').map(str::trim).collect();
        let Some(du) = idx.value_unit(&owner.name, &segments) else {
            diags.push(MicroDiagnostic::error(
                "bad_bind_design_path",
                elem,
                format!("bind path `{path}` does not exist on `{}`", owner.name),
                "fix the dotted attribute path relative to the satisfying part",
            ));
            continue;
        };
        let is_wrong = unit_mismatch("bind", &b.attribute, req_dim, path, unit_named(Some(du)));
        if is_wrong.is_some() {
            diags.push(MicroDiagnostic::error(
                "bad_bind_dimension",
                elem,
                format!(
                    "bind `{}` [{}] has incompatible unit with `{path}` [{du}]",
                    b.attribute,
                    req_attr.unit.as_deref().unwrap_or("1")
                ),
                "use compatible SI dimensions on both sides of `bind`",
            ));
        }
    }
}
