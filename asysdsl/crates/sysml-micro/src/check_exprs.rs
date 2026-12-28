//! Dimensional & reference checking across `require`, `when`, `calc`, `action`, `after`, and `bind`.

use std::collections::BTreeMap;

use sysml_core::units::{check_unit, DimKind, DimVal, UnitCheck};
use sysml_ir::expr::{parse_expr, BinOp, Expr};
use sysml_ir::names::last;
use sysml_ir::BudgetRole;

use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::lower::ProgramMeta;

pub(crate) fn check_expressions(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    check_req_constraints(idx, diags);
    check_actions(idx, meta, diags);
    check_after_triggers(meta, diags);
    check_guards(idx, diags);
    check_satisfies(idx, meta, diags);
}

fn check_req_constraints(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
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
        let mut env = BTreeMap::new();
        for a in &r.attributes {
            if let Some(n) = a.known_as() {
                env.insert(n.to_string(), unit_to_dim(a.unit.as_deref()));
            }
        }
        for c in &r.require_constraints {
            match parse_expr(c.as_str()) {
                Ok(expr) => {
                    let _ = infer_dim(
                        &expr,
                        &env,
                        idx,
                        "mixed_units_constraint",
                        &format!("{pkg}::{}", r.name),
                        diags,
                    );
                }
                Err(e) => diags.push(MicroDiagnostic::error(
                    "bad_constraint_syntax",
                    format!("{pkg}::{}", r.name),
                    format!("invalid constraint `{}`: {e}", c.as_str()),
                    "use valid expression syntax (comparisons, +, -, *, /, and, or, if/then/else)",
                )),
            }
        }
    }
}

pub(crate) fn check_calcs_with_model(
    model: &sysml_ir::Model,
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    for pkg in &model.packages {
        if pkg.comes_with_the_tool() {
            continue;
        }
        for m in &pkg.members {
            if let sysml_ir::PackageMember::CalcDef(c) = m {
                let Some((params, ret_unit)) = meta.calc_sigs.get(&c.name) else {
                    continue;
                };
                let mut env = BTreeMap::new();
                for (pn, pu) in params {
                    if !matches!(check_unit(pu), UnitCheck::Ok(_) | UnitCheck::BareOne) {
                        diags.push(MicroDiagnostic::error(
                            "bad_unit_symbol",
                            format!("{}::{}::{pn}", pkg.name, c.name),
                            format!("unknown calc parameter unit `{pu}`"),
                            "use an SI unit symbol or `1` for dimensionless",
                        ));
                    }
                    env.insert(pn.clone(), unit_to_dim(Some(pu.as_str())));
                }
                let elem = format!("{}::{}", pkg.name, c.name);
                for loc in &c.locals {
                    let dim = match parse_expr(loc.expr.as_str()) {
                        Ok(expr) => infer_dim(&expr, &env, idx, "mixed_units_calc", &elem, diags),
                        Err(_) => DimVal::UNKNOWN,
                    };
                    env.insert(loc.name.clone(), dim);
                }
                if let Ok(expr) = parse_expr(c.result_expr.as_str()) {
                    let got = infer_dim(&expr, &env, idx, "mixed_units_calc", &elem, diags);
                    let ret_dim = unit_to_dim(Some(ret_unit.as_str()));
                    if ret_dim.kind == DimKind::Known
                        && got.kind == DimKind::Known
                        && !ret_dim.unit.dim.eq(got.unit.dim)
                    {
                        diags.push(MicroDiagnostic::error(
                            "mixed_units_calc",
                            &elem,
                            format!("calc `{}` declares return unit `{ret_unit}`, body has incompatible dimension", c.name),
                            "fix the return unit or the expression in the calc body",
                        ));
                    }
                }
            }
        }
    }
}

fn check_actions(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    for (name, (subj, assigns)) in &meta.action_assigns {
        let mut env = BTreeMap::new();
        let mut subj_units = BTreeMap::new();
        if let Some((pname, ty)) = subj {
            for (k, u) in idx.part_attr_units(ty) {
                let d = unit_to_dim(Some(&u));
                env.insert(format!("{pname}.{k}"), d);
                env.insert(k.clone(), d);
                subj_units.insert(k, u);
            }
        }
        for (lhs, rhs) in assigns {
            let field = lhs.split('.').next_back().unwrap_or(lhs);
            let Ok(expr) = parse_expr(rhs) else { continue };
            let rhs_dim = infer_dim(&expr, &env, idx, "mixed_units_action", name, diags);
            if let Some(u) = subj_units.get(field) {
                let lhs_dim = unit_to_dim(Some(u.as_str()));
                if lhs_dim.kind == DimKind::Known
                    && rhs_dim.kind == DimKind::Known
                    && !lhs_dim.unit.dim.eq(rhs_dim.unit.dim)
                {
                    diags.push(MicroDiagnostic::error(
                        "mixed_units_action",
                        format!("{name}::{lhs}"),
                        format!("cannot assign incompatible dimension to `{lhs}` [{u}]"),
                        format!("assign a value with unit `{u}`"),
                    ));
                }
            }
        }
    }
}

fn check_after_triggers(meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    let time_dim = DimVal::from_unit("s");
    for (state, expr, unit) in &meta.after_units {
        match unit.as_deref() {
            None => diags.push(MicroDiagnostic::error(
                "after_wrong_unit",
                state,
                format!("`after {expr}` has no time unit"),
                "write `after <value> [s]`",
            )),
            Some(u) => match check_unit(u) {
                UnitCheck::Ok(_) if DimVal::from_unit(u).unit.dim.eq(time_dim.unit.dim) => {}
                _ => diags.push(MicroDiagnostic::error(
                    "after_wrong_unit",
                    state,
                    format!("`after {expr} [{u}]` requires a time unit compatible with `s`"),
                    "change the unit to `[s]` (convert ms/min accordingly)",
                )),
            },
        }
    }
}

fn check_guards(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, s) in &idx.user_states {
        let mut env = BTreeMap::new();
        if let Some(subj) = &s.subject_type {
            for (k, u) in idx.part_attr_units(subj) {
                let d = unit_to_dim(Some(&u));
                env.insert(format!("target.{k}"), d);
                env.insert(format!("subject.{k}"), d);
                env.insert(k, d);
            }
        }
        for tr in &s.transitions {
            let Some(g) = &tr.guard else { continue };
            if let Ok(expr) = parse_expr(g.as_str()) {
                let _ = infer_dim(
                    &expr,
                    &env,
                    idx,
                    "mixed_units_guard",
                    &format!("{pkg}::{}", s.name),
                    diags,
                );
            }
        }
    }
}

fn check_satisfies(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    let expected_ids: BTreeMap<(&str, &str, &str), &str> = meta
        .satisfy_ids
        .iter()
        .map(|(p, part, req, id)| ((p.as_str(), part.as_str(), req.as_str()), id.as_str()))
        .collect();
    for (pkg, p) in &idx.user_parts {
        let part_units = idx.part_attr_units(&p.name);
        for sat in &p.satisfies {
            check_one_satisfy(idx, pkg, p, sat, &part_units, &expected_ids, diags);
        }
    }
}

fn check_one_satisfy(
    idx: &SymIndex<'_>,
    pkg: &str,
    p: &sysml_ir::PartDef,
    sat: &sysml_ir::SatisfyStmt,
    part_units: &BTreeMap<String, String>,
    expected_ids: &BTreeMap<(&str, &str, &str), &str>,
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
    if let Some(&exp) = expected_ids.get(&(pkg, p.name.as_str(), sat.requirement.as_str())) {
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
    check_bindings(idx, &elem, p, req, part_units, &sat.bindings, diags);
}

fn check_role_binding(
    elem: &str,
    attr: &str,
    req_dim: DimVal<'static>,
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
    part_units: &BTreeMap<String, String>,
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
        let req_dim = unit_to_dim(req_attr.unit.as_deref());
        if let Some(role) = b.total {
            check_role_binding(elem, &b.attribute, req_dim, role, diags);
            continue;
        }
        let Some(val) = &b.value else { continue };
        let path = val.as_str();
        let Some(du) = resolve_design_attr_unit(idx, owner, part_units, path) else {
            diags.push(MicroDiagnostic::error(
                "bad_bind_design_path",
                elem,
                format!("bind path `{path}` does not exist on `{}`", owner.name),
                "fix the dotted attribute path relative to the satisfying part",
            ));
            continue;
        };
        let d_dim = unit_to_dim(Some(&du));
        if req_dim.kind == DimKind::Known
            && d_dim.kind == DimKind::Known
            && !req_dim.unit.dim.eq(d_dim.unit.dim)
        {
            diags.push(MicroDiagnostic::error(
                "bad_bind_dimension",
                elem,
                format!(
                    "bind `{}` [{:?}] has incompatible unit with `{path}` [{du}]",
                    b.attribute, req_attr.unit
                ),
                "use compatible SI dimensions on both sides of `bind`",
            ));
        }
    }
}

fn resolve_design_attr_unit(
    idx: &SymIndex<'_>,
    owner: &sysml_ir::PartDef,
    part_units: &BTreeMap<String, String>,
    path: &str,
) -> Option<String> {
    let segs: Vec<&str> = path.split('.').collect();
    if segs.len() == 1 {
        return part_units.get(segs[0]).cloned();
    }
    let mut cur = owner.name.as_str();
    for &seg in &segs[..segs.len() - 1] {
        cur = idx.child_part_type(cur, seg)?;
    }
    idx.part_attr_units(cur).get(segs[segs.len() - 1]).cloned()
}

fn unit_to_dim(unit: Option<&str>) -> DimVal<'static> {
    let Some(u) = unit.map(str::trim).filter(|s| !s.is_empty()) else {
        return DimVal::WILDCARD;
    };
    if u == "1" {
        return DimVal::from_unit("1");
    }
    let v = DimVal::from_unit(u);
    if v.kind == DimKind::Known {
        DimVal::known(v.unit)
    } else {
        DimVal::UNKNOWN
    }
}

fn infer_dim(
    expr: &Expr,
    env: &BTreeMap<String, DimVal<'static>>,
    idx: &SymIndex<'_>,
    code: &str,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) -> DimVal<'static> {
    match expr {
        Expr::Num { .. } | Expr::Bool(_) | Expr::Str(_) => DimVal::WILDCARD,
        Expr::WithUnit(_, u) => unit_to_dim(Some(u.as_str())),
        Expr::Ref(segs) => infer_ref_dim(segs, env, elem, diags),
        Expr::Neg(e) | Expr::Not(e) => infer_dim(e, env, idx, code, elem, diags),
        Expr::If(_, t, e) => {
            let td = infer_dim(t, env, idx, code, elem, diags);
            let ed = infer_dim(e, env, idx, code, elem, diags);
            check_same_dim(td, ed, "if/else", code, elem, diags);
            td
        }
        Expr::Call(func, args) => {
            let arg_dims: Vec<DimVal> = args
                .iter()
                .map(|a| infer_dim(a, env, idx, code, elem, diags))
                .collect();
            let short = last(func);
            if !idx.calcs.contains(func)
                && !idx.calcs.contains(short)
                && !crate::wasm_math::is_builtin_math(short, args.len())
            {
                diags.push(MicroDiagnostic::error(
                    "opaque_call_in_calc",
                    elem,
                    format!("call to unmodeled function `{func}`"),
                    "declare a `calc` with that name inside the model",
                ));
            }
            match short {
                "abs" | "floor" | "ceil" | "trunc" | "nearest" | "round" | "copysign" => {
                    arg_dims.first().copied().unwrap_or(DimVal::UNKNOWN)
                }
                "min" | "max" | "clamp" => {
                    if arg_dims.len() >= 2 {
                        check_same_dim(arg_dims[0], arg_dims[1], short, code, elem, diags);
                    }
                    if arg_dims.len() >= 3 {
                        check_same_dim(arg_dims[0], arg_dims[2], short, code, elem, diags);
                    }
                    arg_dims.first().copied().unwrap_or(DimVal::UNKNOWN)
                }
                _ => DimVal::UNKNOWN,
            }
        }
        Expr::Bin(op, l, r) => infer_bin_dim(*op, l, r, env, idx, code, elem, diags),
        Expr::Range(a, b) => {
            let _ = infer_dim(a, env, idx, code, elem, diags);
            infer_dim(b, env, idx, code, elem, diags)
        }
        Expr::New(_, _) => DimVal::UNKNOWN,
    }
}

fn infer_ref_dim(
    segs: &[String],
    env: &BTreeMap<String, DimVal<'static>>,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) -> DimVal<'static> {
    let full = segs.join(".");
    let last_s = segs.last().map(String::as_str).unwrap_or("");
    if let Some(&d) = env.get(&full).or_else(|| env.get(last_s)) {
        d
    } else {
        diags.push(MicroDiagnostic::error(
            "bad_constraint_field",
            elem,
            format!("unknown field `{full}` referenced in expression"),
            "declare the attribute on the requirement/subject or fix the spelling",
        ));
        DimVal::UNKNOWN
    }
}

#[allow(clippy::too_many_arguments)]
fn infer_bin_dim(
    op: BinOp,
    l: &Expr,
    r: &Expr,
    env: &BTreeMap<String, DimVal<'static>>,
    idx: &SymIndex<'_>,
    code: &str,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) -> DimVal<'static> {
    let ld = infer_dim(l, env, idx, code, elem, diags);
    let rd = infer_dim(r, env, idx, code, elem, diags);
    match op {
        BinOp::Add
        | BinOp::Sub
        | BinOp::Lt
        | BinOp::Le
        | BinOp::Gt
        | BinOp::Ge
        | BinOp::Eq
        | BinOp::Ne => {
            check_same_dim(ld, rd, op.symbol(), code, elem, diags);
            if matches!(op, BinOp::Add | BinOp::Sub) {
                ld.add(rd)
            } else {
                DimVal::WILDCARD
            }
        }
        BinOp::Mul => ld.mul(rd),
        BinOp::Div => ld.div(rd),
        BinOp::And | BinOp::Or => DimVal::WILDCARD,
    }
}

fn check_same_dim(
    l: DimVal<'static>,
    r: DimVal<'static>,
    op: &str,
    code: &str,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    if l.kind == DimKind::Known && r.kind == DimKind::Known && !l.unit.dim.eq(r.unit.dim) {
        diags.push(MicroDiagnostic::error(
            code,
            elem,
            format!("mixed physical dimensions across `{op}`"),
            "use values of the same SI dimension on both sides",
        ));
    }
}
