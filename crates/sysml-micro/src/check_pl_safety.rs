//! Product-line layer/core/feature/adapt checks, ISO 26262 safety checks, and state-machine checks.

use std::collections::BTreeSet;

use sysml_ir::names::last;
use sysml_ir::product_line::PlRole;
use sysml_ir::{AsilDecompositionMeta, PartDef};

use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::lower::ProgramMeta;

pub(crate) fn check_pl_and_safety(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) {
    check_state_machines(idx, diags);
    check_product_line(idx, meta, diags);
    check_iso26262(idx, meta, diags);
}

fn check_state_machines(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, s) in &idx.user_states {
        let mode_names: BTreeSet<&str> = s.states.iter().map(|m| m.name.as_str()).collect();
        let elem = format!("{pkg}::{}", s.name);
        if let Some(init) = &s.initial_state {
            if !mode_names.contains(init.as_str()) {
                diags.push(MicroDiagnostic::error(
                    "bad_state_transition",
                    &elem,
                    format!(
                        "initial state `{init}` is not a declared mode of `{}`",
                        s.name
                    ),
                    format!("add `mode {init}` or fix `initial`"),
                ));
            }
        }
        for m in &s.states {
            for act in [
                m.entry_action.as_ref(),
                m.do_action.as_ref(),
                m.exit_action.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                let name = act
                    .references
                    .as_deref()
                    .or(act.type_name.as_deref())
                    .unwrap_or(&act.name);
                if !idx.actions.contains(name) && !idx.actions.contains(last(name)) {
                    diags.push(MicroDiagnostic::error(
                        "state_unmodeled_action",
                        format!("{elem}::{}", m.name),
                        format!("state references unmodeled action `{name}`"),
                        format!("declare `action {name}` in a package"),
                    ));
                }
            }
        }
        check_state_transitions(idx, s, &mode_names, &elem, diags);
    }
}

fn check_state_transitions(
    idx: &SymIndex<'_>,
    s: &sysml_ir::StateDef,
    mode_names: &BTreeSet<&str>,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    for tr in &s.transitions {
        if !mode_names.contains(tr.source.as_str()) {
            diags.push(MicroDiagnostic::error(
                "bad_state_transition",
                elem,
                format!(
                    "transition source `{}` is not a mode of `{}`",
                    tr.source, s.name
                ),
                "declare the mode or fix the `from` name",
            ));
        }
        if !mode_names.contains(tr.target.as_str()) {
            diags.push(MicroDiagnostic::error(
                "bad_state_transition",
                elem,
                format!(
                    "transition target `{}` is not a mode of `{}`",
                    tr.target, s.name
                ),
                "declare the mode or fix the `->` target",
            ));
        }
        if let Some(eff) = &tr.effect {
            if !idx.actions.contains(eff) && !idx.actions.contains(last(eff)) {
                diags.push(MicroDiagnostic::error(
                    "state_unmodeled_action",
                    elem,
                    format!("transition effect references unmodeled action `{eff}`"),
                    format!("declare `action {eff}` in a package"),
                ));
            }
        }
    }
}

fn check_product_line(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, p) in &idx.user_parts {
        let elem = format!("{pkg}::{}", p.name);
        if let Some(layer) = meta.pkg_layers.get(pkg) {
            check_layer_match(layer, p, &elem, diags);
        }
        let Some(pl) = &p.pl else { continue };
        if matches!(
            pl.role,
            PlRole::Core | PlRole::Feature | PlRole::FeatureVariant
        ) {
            check_module_children(idx, p, &elem, diags);
        }
        check_adapts(idx, p, &elem, diags);
        if pl.role == PlRole::Product {
            check_product_features(idx, meta, p, &elem, diags);
        }
    }
}

fn check_layer_match(layer: &str, p: &PartDef, elem: &str, diags: &mut Vec<MicroDiagnostic>) {
    let Some(pl) = &p.pl else { return };
    let expected = match pl.role {
        PlRole::Module | PlRole::ModuleVariant => "modules",
        PlRole::Core => "core",
        PlRole::Feature | PlRole::FeatureVariant => "features",
        PlRole::Product => "products",
    };
    if layer != expected {
        diags.push(MicroDiagnostic::error(
            "pl_wrong_layer",
            elem,
            format!(
                "`{}` (role `{}`) does not belong in a `layer: {layer}` package",
                p.name,
                pl.role.as_str()
            ),
            format!("move `{}` to a `layer: {expected}` package", p.name),
        ));
    }
}

fn check_module_children(
    idx: &SymIndex<'_>,
    p: &PartDef,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    for child in &p.parts {
        if !child.redefines.is_empty() {
            continue;
        }
        let Some(ty) = child.type_names.first() else {
            continue;
        };
        let is_mod = idx
            .part(ty)
            .and_then(|d| d.pl.as_ref())
            .is_some_and(|pl| matches!(pl.role, PlRole::Module | PlRole::ModuleVariant));
        if !is_mod {
            diags.push(MicroDiagnostic::error(
                "pl_core_part_not_module",
                elem,
                format!(
                    "part `{ty}` inside `{}` must be declared as a `module`",
                    p.name
                ),
                format!("change `part {ty}` to `module {ty}` in the modules package"),
            ));
        }
    }
}

fn check_adapts(idx: &SymIndex<'_>, p: &PartDef, elem: &str, diags: &mut Vec<MicroDiagnostic>) {
    // `adapt: { drive = BigMotor }` is a part without a name of its own.
    let adapted = p.parts.iter().filter(|c| c.name.is_none());
    let pairs = adapted.filter_map(|c| Some((c.redefines.first()?, c.type_names.first()?)));
    for (usage, variant) in pairs {
        let Some(base_ty) = p
            .specializes
            .iter()
            .find_map(|b| idx.child_part_type(last(b), usage))
        else {
            diags.push(MicroDiagnostic::error(
                "pl_adapt_not_variant",
                elem,
                format!(
                    "`adapt` usage `{usage}` is not declared on `{}`'s core or features",
                    p.name
                ),
                "use the exact child part name from the core or feature",
            ));
            continue;
        };
        let is_var = idx.part(variant).is_some_and(|vp| {
            vp.pl
                .as_ref()
                .is_some_and(|pl| pl.role == PlRole::ModuleVariant)
                && idx.specializes_or_eq(variant, base_ty)
        });
        if !is_var {
            diags.push(MicroDiagnostic::error(
                "pl_adapt_not_variant",
                elem,
                format!("`{variant}` is not a `module (variant_of: {base_ty})`"),
                format!("declare `module {variant} (variant_of: {base_ty})`"),
            ));
        }
    }
}

fn check_product_features(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    p: &PartDef,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let my_core = meta.pl_cores.get(&p.name).map(String::as_str);
    let selected: Vec<&str> = p
        .specializes
        .iter()
        .map(|s| last(s))
        .filter(|n| {
            idx.part(n)
                .and_then(|d| d.pl.as_ref())
                .is_some_and(|pl| pl.role.is_feature())
        })
        .collect();
    let mut seen_bases: BTreeSet<&str> = BTreeSet::new();
    let mut expanded: BTreeSet<&str> = BTreeSet::new();
    for &feat in &selected {
        let base = idx
            .part(feat)
            .and_then(|d| d.pl.as_ref())
            .and_then(|pl| pl.variant_of.as_deref())
            .map(last)
            .unwrap_or(feat);
        if !seen_bases.insert(base) {
            diags.push(MicroDiagnostic::error(
                "pl_requires_variant_base_selected",
                elem,
                format!(
                    "product `{}` selects both feature `{base}` and a variant (e.g. `{feat}`)",
                    p.name
                ),
                "keep only one of the base feature or its variant in `features: [...]`",
            ));
        }
        expanded.insert(feat);
        expanded.insert(base);
    }
    for &feat in &selected {
        check_feature_constraints(idx, meta, p, my_core, feat, &expanded, elem, diags);
    }
}

#[allow(clippy::too_many_arguments)]
fn check_feature_constraints(
    idx: &SymIndex<'_>,
    meta: &ProgramMeta,
    p: &PartDef,
    my_core: Option<&str>,
    feat: &str,
    expanded: &BTreeSet<&str>,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) {
    let feat_core = meta.pl_cores.get(feat).map(String::as_str).or_else(|| {
        idx.part(feat)
            .and_then(|d| d.pl.as_ref())
            .and_then(|pl| pl.variant_of.as_deref())
            .and_then(|b| meta.pl_cores.get(last(b)).map(String::as_str))
    });
    if let (Some(mc), Some(fc)) = (my_core, feat_core) {
        if last(mc) != last(fc) {
            diags.push(MicroDiagnostic::error(
                "pl_feature_of_other_core",
                elem,
                format!(
                    "product `{}` (core `{mc}`) cannot select feature `{feat}` (core `{fc}`)",
                    p.name
                ),
                "select only features targeting this product's core",
            ));
        }
    }
    let Some(fpl) = idx.part(feat).and_then(|fd| fd.pl.as_ref()) else {
        return;
    };
    for req in &fpl.requires {
        if !expanded.contains(last(req)) {
            diags.push(MicroDiagnostic::error(
                "pl_requires_missing",
                elem,
                format!(
                    "feature `{feat}` requires `{req}`, which `{}` does not select",
                    p.name
                ),
                format!("add `{req}` to `features: [...]` on `{}`", p.name),
            ));
        }
    }
    for ex in &fpl.excludes {
        if expanded.contains(last(ex)) {
            diags.push(MicroDiagnostic::error(
                "pl_excludes_selected",
                elem,
                format!(
                    "product `{}` selects both `{feat}` and excluded feature `{ex}`",
                    p.name
                ),
                format!("remove either `{feat}` or `{ex}` from `features: [...]`"),
            ));
        }
    }
}

fn check_iso26262(idx: &SymIndex<'_>, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    for (pkg, p) in &idx.user_parts {
        let indeps = meta
            .part_indep
            .get(&p.name)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for dec in &p.asil_decompositions {
            check_one_decomp(idx, pkg, &p.name, dec, indeps, diags);
        }
    }
}

pub(crate) fn asil_rank(label: &str) -> Option<u8> {
    match label.to_ascii_uppercase().replace(' ', "_").as_str() {
        "QM" => Some(0),
        "ASILA" | "ASIL_A" | "A" => Some(1),
        "ASILB" | "ASIL_B" | "B" => Some(2),
        "ASILC" | "ASIL_C" | "C" => Some(3),
        "ASILD" | "ASIL_D" | "D" => Some(4),
        _ => None,
    }
}

fn resolve_goal_asil<'a>(
    idx: &'a SymIndex<'a>,
    goal: &str,
    elem: &str,
    diags: &mut Vec<MicroDiagnostic>,
) -> Option<(&'a str, u8)> {
    let Some(goal_req) = idx.req(goal) else {
        diags.push(MicroDiagnostic::error(
            "bad_asil_decomposition",
            elem,
            format!("unknown safety goal requirement `{goal}`"),
            "reference a declared `req` with `@safety_goal(...)`",
        ));
        return None;
    };
    let Some(goal_meta) = &goal_req.safety_goal else {
        diags.push(MicroDiagnostic::error(
            "bad_asil_decomposition",
            elem,
            format!("requirement `{goal}` has no `@safety_goal(...)`"),
            "add `@safety_goal(asil: ..., safe_state: \"...\")` to the requirement",
        ));
        return None;
    };
    let rank = asil_rank(&goal_meta.asil)?;
    Some((goal_meta.asil.as_str(), rank))
}

fn check_one_decomp(
    idx: &SymIndex<'_>,
    pkg: &str,
    owner: &str,
    dec: &AsilDecompositionMeta,
    indeps: &[(String, String)],
    diags: &mut Vec<MicroDiagnostic>,
) {
    let elem = format!("{pkg}::{owner}::asil_decompose({})", dec.goal);
    let Some((goal_label, gr)) = resolve_goal_asil(idx, &dec.goal, &elem, diags) else {
        return;
    };
    let (Some(lr), Some(rr)) = (asil_rank(&dec.left_asil), asil_rank(&dec.right_asil)) else {
        diags.push(MicroDiagnostic::error(
            "bad_asil_decomposition",
            elem,
            "unrecognized ASIL level (use Qm, AsilA, AsilB, AsilC, AsilD)",
            "use one of: Qm, AsilA, AsilB, AsilC, AsilD",
        ));
        return;
    };
    if lr + rr < gr {
        diags.push(MicroDiagnostic::error(
            "bad_asil_decomposition",
            &elem,
            format!(
                "invalid ISO 26262-9 decomposition: {goal_label} cannot decompose into ({}, {})",
                dec.left_asil, dec.right_asil
            ),
            "use levels summing at least to parent ASIL (e.g. AsilD -> AsilB + AsilB or AsilC + AsilA)",
        ));
    }
    let has_indep = indeps.iter().any(|(a, b)| {
        (a == &dec.left_part && b == &dec.right_part)
            || (a == &dec.right_part && b == &dec.left_part)
    });
    if !has_indep {
        diags.push(MicroDiagnostic::error(
            "missing_asil_independence",
            &elem,
            format!(
                "parts `{}` and `{}` lack `@independent(...)` witness on `{owner}`",
                dec.left_part, dec.right_part
            ),
            format!(
                "add `@independent({}, {})` on `{owner}`",
                dec.left_part, dec.right_part
            ),
        ));
    }
}
