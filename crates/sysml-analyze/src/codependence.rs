//! Requirement co-dependence analysis (`rsysdsl codependence [--req A --req B]`).
//!
//! Combines four orthogonal coupling signals between requirements in a `sysml_ir::Model`:
//! 1. **UNSAT core conflicts** via [`crate::refute::refute_requirements`]
//! 2. **Opposite-sign sensitivity tension** via [`crate::trade_study::run_what_if`]
//! 3. **Structural & refinement coupling** via [`crate::blast_radius::compute_blast_radius`]
//! 4. **Logic-statement symbol overlap** (`Logic: ...` predicates and constant terms)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::last_bare;

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, Package, PackageMember, RequirementDef, Verdict};

use crate::blast_radius::{compute_blast_radius, BlastRadiusReport};
use crate::budget::BudgetLimits;
use crate::logic_lines::{extract_logic_lines, extract_logic_symbols};
use crate::refute::{refute_requirements, RefuteLimits};
use crate::trade_study::run_what_if;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TensionDriver {
    pub parameter: String,
    pub req_a_delta: f64,
    pub req_b_delta: f64,
    /// `"competing"` when `req_a_delta * req_b_delta < 0` (tightening one eats the other's margin),
    /// `"synergistic"` when `req_a_delta * req_b_delta > 0`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequirementPairCoupling {
    pub req_a: String,
    pub req_b: String,
    /// `"conflict"` (in UNSAT core), `"competing"` (opposite-sign sensitivity tension),
    /// `"coupled"` (structural / logical / synergistic overlap), or `"independent"` (only when explicitly queried as a pair).
    pub relationship: String,
    pub in_unsat_core: bool,
    pub direct_refinement: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_bindings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_budget_contributors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_states_or_safety: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_logic_predicates: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_logic_terms: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitivity_drivers: Vec<TensionDriver>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodependenceReport {
    pub model: String,
    pub delta_pct: f64,
    pub total_requirements: usize,
    pub coupled_pairs: usize,
    pub competing_pairs: usize,
    pub conflicting_pairs: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_requirements: Vec<String>,
    pub pairs: Vec<RequirementPairCoupling>,
}

struct ReqEntry<'a> {
    pkg_name: String,
    qpkg: String,
    label: String,
    def: &'a RequirementDef,
    blast: BlastRadiusReport,
    satisfied_by: BTreeSet<String>,
    bindings: BTreeSet<String>,
    budget_contributors: BTreeSet<String>,
    states_and_safety: BTreeSet<String>,
    logic_predicates: BTreeSet<String>,
    logic_terms: BTreeSet<String>,
}

fn collect_reqs<'a>(
    pkg: &'a Package,
    prefix: &str,
    out: &mut Vec<(&'a str, String, &'a RequirementDef)>,
) {
    if pkg.comes_with_the_tool() {
        return;
    }
    let qpkg = if prefix.is_empty() {
        pkg.name.clone()
    } else {
        format!("{prefix}::{}", pkg.name)
    };
    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => collect_reqs(sub, &qpkg, out),
            PackageMember::RequirementDef(r) => out.push((pkg.name.as_str(), qpkg.clone(), r)),
            _ => {}
        }
    }
}

fn normalize_binding_path(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix("self.").unwrap_or(trimmed)
}

fn req_matches_ref(entry: &ReqEntry<'_>, raw: &str, case_insensitive: bool) -> bool {
    let trimmed = raw.trim();
    let eq = |a: &str, b: &str| {
        if case_insensitive {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    if trimmed.contains("::") {
        let full_q = format!("{}::{}", entry.qpkg, entry.def.name);
        let local_q = format!("{}::{}", entry.pkg_name, entry.def.name);
        if eq(trimmed, &full_q) || eq(trimmed, &local_q) {
            return true;
        }
        if let Some(short) = &entry.def.short_name {
            return eq(trimmed, &format!("{}::{short}", entry.qpkg))
                || eq(trimmed, &format!("{}::{short}", entry.pkg_name))
                || eq(trimmed, &format!("{}::'{short}'", entry.qpkg))
                || eq(trimmed, &format!("{}::'{short}'", entry.pkg_name));
        }
        false
    } else {
        let simp = last_bare(trimmed);
        eq(simp, &entry.def.name) || entry.def.short_name.as_deref().is_some_and(|s| eq(simp, s))
    }
}

fn resolve_req_query(reqs: &[ReqEntry<'_>], query: &str) -> Result<usize, String> {
    let q = query.trim();
    let q_unquoted = q.trim_matches('\'');
    let mut matches = Vec::new();
    for (idx, r) in reqs.iter().enumerate() {
        let short_match = r
            .def
            .short_name
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(q) || s.eq_ignore_ascii_case(q_unquoted));
        let name_match = r.def.name.eq_ignore_ascii_case(q);
        let qname_match = format!("{}::{}", r.qpkg, r.def.name).eq_ignore_ascii_case(q)
            || format!("{}::{}", r.pkg_name, r.def.name).eq_ignore_ascii_case(q);
        if short_match || name_match || qname_match {
            matches.push(idx);
        }
    }
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(q.to_string()),
        _ => Err(format!("{q} (ambiguous)")),
    }
}

fn match_constraint_id_to_reqs(cid: &str, reqs: &[ReqEntry<'_>]) -> Vec<usize> {
    if cid.starts_with("CLI-") {
        return Vec::new();
    }
    let without_atom = cid.split('#').next().unwrap_or(cid).trim();
    let (req_part, part_hint) = match without_atom.split_once('@') {
        Some((r, p)) => (r.trim(), Some(p.trim())),
        None => (without_atom, None),
    };
    let mut hits: Vec<usize> = (0..reqs.len())
        .filter(|&i| req_matches_ref(&reqs[i], req_part, true))
        .collect();
    if hits.is_empty() && req_part.contains("::") {
        let simp = last_bare(req_part);
        hits = (0..reqs.len())
            .filter(|&i| req_matches_ref(&reqs[i], simp, true))
            .collect();
    }
    if hits.len() > 1 {
        if let Some(part) = part_hint {
            let narrowed: Vec<usize> = hits
                .iter()
                .copied()
                .filter(|&i| reqs[i].satisfied_by.iter().any(|s| s == part))
                .collect();
            if !narrowed.is_empty() {
                return narrowed;
            }
        }
    }
    hits
}

fn has_direct_refinement(a: &ReqEntry<'_>, b: &ReqEntry<'_>) -> bool {
    let refines_one_way = |src: &ReqEntry<'_>, dst: &ReqEntry<'_>| -> bool {
        let via_refine = src.def.refinements.iter().any(|rf| {
            let client = last_bare(&rf.client);
            let client_ok = rf.client.trim().is_empty()
                || client == src.def.name
                || src.def.short_name.as_deref() == Some(client);
            client_ok && req_matches_ref(dst, &rf.supplier, false)
        });
        let via_spec = src
            .def
            .specializes
            .iter()
            .any(|sp| req_matches_ref(dst, sp, false));
        let via_blast_up = src
            .blast
            .refines_upstream
            .iter()
            .any(|up| req_matches_ref(dst, up, false));
        via_refine || via_spec || via_blast_up
    };
    refines_one_way(a, b) || refines_one_way(b, a)
}

fn set_intersection(a: &BTreeSet<String>, b: &BTreeSet<String>) -> Vec<String> {
    a.intersection(b).cloned().collect()
}

fn round6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

fn relationship_rank(rel: &str) -> u8 {
    match rel {
        "conflict" => 0,
        "competing" => 1,
        "coupled" => 2,
        _ => 3,
    }
}

/// Analyze requirement co-dependence across structural bindings, budgets, states/safety,
/// logic statements, `what-if` sensitivity drivers, and `refute` UNSAT cores.
pub fn compute_codependence(
    model_name: impl Into<String>,
    model: &Model,
    req_queries: &[String],
    delta_pct: f64,
) -> CodependenceReport {
    sysml_ir::scope::analyze(model, |model| {
        codependence(model_name, model, req_queries, delta_pct)
    })
}

fn codependence(
    model_name: impl Into<String>,
    model: &Model,
    req_queries: &[String],
    delta_pct: f64,
) -> CodependenceReport {
    let mut raw = Vec::new();
    for pkg in &model.packages {
        collect_reqs(pkg, "", &mut raw);
    }
    let raw = raw.into_iter();
    let reqs: Vec<ReqEntry<'_>> = raw
        .map(|(pkg_name, qpkg, def)| ReqEntry::new(model, pkg_name, qpkg, def))
        .collect();
    let drivers = drivers(model, &reqs, delta_pct);
    let in_conflict = in_conflict(model, &reqs);
    let (chosen, missing_requirements) = chosen_pairs(&reqs, req_queries);
    let shows_independent = req_queries.len() > 1;
    let mut pairs: Vec<_> = chosen
        .into_iter()
        .map(|(i, j)| coupling(&reqs, (i, j), &in_conflict, tensions(&drivers, i, j)))
        .filter(|p| shows_independent || p.relationship != "independent")
        .collect();
    let key = |p: &RequirementPairCoupling| {
        let rank = relationship_rank(&p.relationship);
        (rank, p.req_a.clone(), p.req_b.clone())
    };
    pairs.sort_by_key(key);
    let count = |relationship: &str| {
        let of_kind = pairs.iter().filter(|p| p.relationship == relationship);
        of_kind.count()
    };
    CodependenceReport {
        model: model_name.into(),
        delta_pct,
        total_requirements: reqs.len(),
        coupled_pairs: pairs.len() - count("independent"),
        competing_pairs: count("competing"),
        conflicting_pairs: count("conflict"),
        missing_requirements,
        pairs,
    }
}

impl<'a> ReqEntry<'a> {
    fn new(model: &Model, pkg_name: &str, qpkg: String, def: &'a RequirementDef) -> Self {
        let blast = compute_blast_radius("", model, &format!("{qpkg}::{}", def.name));
        let values = blast.bound_attributes.iter();
        let values =
            values.map(|b| format!("{}.{}", b.part, normalize_binding_path(&b.design_path)));
        let budgets = blast.budget_bindings.iter();
        let budgets = budgets.map(|b| format!("{}.budget({})", b.part, b.role));
        let behavior = blast.affected_states.iter().chain(&blast.affected_safety);
        let logic_lines = extract_logic_lines(def.doc.as_deref());
        let (logic_predicates, logic_terms) = extract_logic_symbols(&logic_lines);
        Self {
            pkg_name: pkg_name.to_string(),
            label: match &def.short_name {
                Some(id) => format!("{id} ({})", def.name),
                None => def.name.clone(),
            },
            satisfied_by: blast.satisfied_by.iter().cloned().collect(),
            bindings: values.chain(budgets).collect(),
            budget_contributors: blast.budget_contributors.iter().cloned().collect(),
            states_and_safety: behavior.cloned().collect(),
            qpkg,
            def,
            blast,
            logic_predicates,
            logic_terms,
        }
    }
}

/// By parameter: the requirements whose margin it moves, and by how much.
type Drivers = BTreeMap<String, Vec<(usize, f64)>>;

fn drivers(model: &Model, reqs: &[ReqEntry<'_>], delta_pct: f64) -> Drivers {
    let what_if = run_what_if(model, delta_pct, &BudgetLimits::default());
    let mut out = Drivers::new();
    for d in &what_if.top_drivers {
        let delta = round6(d.high_total - d.low_total);
        let constraint = d.affected_metric.strip_prefix("margin ");
        let Some(constraint) = constraint.filter(|_| delta != 0.0) else {
            continue;
        };
        for req in match_constraint_id_to_reqs(constraint, reqs) {
            let parameter = format!("{}.{}", d.element, d.attribute);
            out.entry(parameter).or_default().push((req, delta));
        }
    }
    out
}

/// The requirements that cannot all hold together.
fn in_conflict(model: &Model, reqs: &[ReqEntry<'_>]) -> BTreeSet<usize> {
    let refute = refute_requirements(model, &RefuteLimits::default());
    let core = refute.minimal_unsat_core.iter();
    core.filter(|_| refute.status == Verdict::Fail)
        .flat_map(|c| match_constraint_id_to_reqs(&c.id, reqs))
        .collect()
}

/// The pairs to look at, and the queries that name no requirement: all pairs without a query,
/// those with one requirement for one query, those among the named ones for more.
fn chosen_pairs(reqs: &[ReqEntry<'_>], queries: &[String]) -> (Vec<(usize, usize)>, Vec<String>) {
    let (mut named, mut missing) = (Vec::new(), Vec::new());
    for query in queries {
        match resolve_req_query(reqs, query) {
            Ok(i) if named.contains(&i) => {}
            Ok(i) => named.push(i),
            Err(message) => missing.push(message),
        }
    }
    if let ([_], [target]) = (queries, &named[..]) {
        let others = (0..reqs.len()).filter(|other| other != target);
        return (others.map(|other| (*target, other)).collect(), missing);
    }
    if queries.is_empty() {
        named = (0..reqs.len()).collect();
    }
    let with_later = |(at, i): (usize, &usize)| {
        let i = *i;
        named[at + 1..].iter().map(move |j| (i, *j))
    };
    (
        named.iter().enumerate().flat_map(with_later).collect(),
        missing,
    )
}

/// The parameters that move both requirements, and whether they do so in the same direction.
fn tensions(drivers: &Drivers, i: usize, j: usize) -> Vec<TensionDriver> {
    let largest = |entries: &[(usize, f64)], req: usize| {
        let of_req = entries.iter().filter(|(r, _)| *r == req);
        of_req
            .map(|(_, delta)| *delta)
            .max_by(|x, y| x.abs().total_cmp(&y.abs()))
    };
    let mut out = Vec::new();
    for (parameter, entries) in drivers {
        let (Some(a), Some(b)) = (largest(entries, i), largest(entries, j)) else {
            continue;
        };
        let kind = match a * b {
            both if both < 0.0 => "competing",
            both if both > 0.0 => "synergistic",
            _ => continue,
        };
        out.push(TensionDriver {
            parameter: parameter.clone(),
            req_a_delta: a,
            req_b_delta: b,
            kind: kind.to_string(),
        });
    }
    out
}

fn coupling(
    reqs: &[ReqEntry<'_>],
    (i, j): (usize, usize),
    in_conflict: &BTreeSet<usize>,
    sensitivity_drivers: Vec<TensionDriver>,
) -> RequirementPairCoupling {
    let (a, b) = (&reqs[i], &reqs[j]);
    let mut out = RequirementPairCoupling {
        req_a: a.label.clone(),
        req_b: b.label.clone(),
        relationship: String::new(),
        in_unsat_core: in_conflict.contains(&i) && in_conflict.contains(&j),
        direct_refinement: has_direct_refinement(a, b),
        shared_parts: set_intersection(&a.satisfied_by, &b.satisfied_by),
        shared_bindings: set_intersection(&a.bindings, &b.bindings),
        shared_budget_contributors: set_intersection(
            &a.budget_contributors,
            &b.budget_contributors,
        ),
        shared_states_or_safety: set_intersection(&a.states_and_safety, &b.states_and_safety),
        shared_logic_predicates: set_intersection(&a.logic_predicates, &b.logic_predicates),
        shared_logic_terms: set_intersection(&a.logic_terms, &b.logic_terms),
        sensitivity_drivers,
    };
    let shared = [
        &out.shared_parts,
        &out.shared_bindings,
        &out.shared_budget_contributors,
        &out.shared_states_or_safety,
        &out.shared_logic_predicates,
        &out.shared_logic_terms,
    ];
    let is_coupled = out.direct_refinement
        || !out.sensitivity_drivers.is_empty()
        || shared.iter().any(|list| !list.is_empty());
    let mut drivers = out.sensitivity_drivers.iter();
    out.relationship = match out.in_unsat_core {
        true => "conflict",
        false if drivers.any(|d| d.kind == "competing") => "competing",
        false if is_coupled => "coupled",
        false => "independent",
    }
    .to_string();
    out
}

/// Render a [`CodependenceReport`] as concise Markdown.
pub fn render_codependence_markdown(report: &CodependenceReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Requirement Co-Dependence — `{}`\n", report.model);
    let _ = writeln!(
        out,
        "- **Requirements:** {} | **Coupled pairs:** {} | **Competing:** {} | **Conflicting:** {} (±{:.1}% sensitivity)",
        report.total_requirements,
        report.coupled_pairs,
        report.competing_pairs,
        report.conflicting_pairs,
        report.delta_pct
    );
    if !report.missing_requirements.is_empty() {
        let _ = writeln!(
            out,
            "- **Missing requirements:** {}",
            report.missing_requirements.join(", ")
        );
    }
    out.push('\n');

    if report.pairs.is_empty() {
        let _ = writeln!(out, "No coupled requirement pairs found.");
        return out;
    }

    let _ = writeln!(out, "| Req A | Req B | Relationship | Signals |");
    let _ = writeln!(out, "|---|---|---|---|");
    for p in &report.pairs {
        let mut signals = Vec::new();
        if p.in_unsat_core {
            signals.push("unsat_core".to_string());
        }
        if p.direct_refinement {
            signals.push("refinement".to_string());
        }
        if !p.shared_parts.is_empty() {
            signals.push(format!("parts: {}", p.shared_parts.join(", ")));
        }
        if !p.shared_bindings.is_empty() {
            signals.push(format!("bindings: {}", p.shared_bindings.join(", ")));
        }
        if !p.shared_budget_contributors.is_empty() {
            signals.push(format!(
                "budget: {}",
                p.shared_budget_contributors.join(", ")
            ));
        }
        if !p.shared_states_or_safety.is_empty() {
            signals.push(format!(
                "states/safety: {}",
                p.shared_states_or_safety.join(", ")
            ));
        }
        if !p.shared_logic_predicates.is_empty() {
            signals.push(format!(
                "logic_pred: {}",
                p.shared_logic_predicates.join(", ")
            ));
        }
        if !p.shared_logic_terms.is_empty() {
            signals.push(format!("logic_terms: {}", p.shared_logic_terms.join(", ")));
        }
        if !p.sensitivity_drivers.is_empty() {
            let drv: Vec<String> = p
                .sensitivity_drivers
                .iter()
                .map(|d| {
                    format!(
                        "{} ({}, Δa={:+.3}, Δb={:+.3})",
                        d.parameter, d.kind, d.req_a_delta, d.req_b_delta
                    )
                })
                .collect();
            signals.push(format!("sensitivity: {}", drv.join("; ")));
        }
        let sig_str = if signals.is_empty() {
            "—".to_string()
        } else {
            signals.join(" ; ")
        };
        let _ = writeln!(
            out,
            "| `{}` | `{}` | **{}** | {} |",
            p.req_a, p.req_b, p.relationship, sig_str
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{
        AttributeUsage, BudgetRole, Package, PackageMember, PartDef, PartUsage, RequirementBinding,
        RequirementDef, SatisfyStmt, VariantPart,
    };

    fn attr(name: &str, val: &str, unit: &str) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.into()),
            value: (!val.is_empty()).then(|| val.into()),
            unit: (!unit.is_empty()).then(|| unit.into()),
            ..Default::default()
        }
    }

    fn evidence(name: &str, unit: &str) -> AttributeUsage {
        AttributeUsage {
            is_evidence: true,
            ..attr(name, "", unit)
        }
    }

    fn mass_role(name: &str, val: &str) -> AttributeUsage {
        AttributeUsage {
            budget_role: Some(BudgetRole::Mass),
            ..attr(name, val, "kg")
        }
    }

    #[test]
    fn structural_and_logic_coupling_detected_and_independent_pair_reported() {
        let pkg = Package {
            name: "CouplingDemo".into(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R1".into()),
                    name: "PowerBudgetReq".into(),
                    doc: Some("Power path.\nLogic: power_flow(ac_adapter, motor_bus)".into()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R2".into()),
                    name: "ThermalFlowReq".into(),
                    doc: Some("Thermal path.\nLogic: power_flow(ac_adapter, heater_bus)".into()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R3".into()),
                    name: "UnrelatedLabelReq".into(),
                    doc: Some("Independent.\nLogic: label_color(chassis, gray)".into()),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Motor".into(),
                    attributes: vec![mass_role("mass", "1.5")],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "PowerAssembly".into(),
                    parts: vec![PartUsage {
                        name: Some("motor".into()),
                        type_names: vec!["Motor".into()],
                        ..Default::default()
                    }],
                    satisfies: vec![
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "PowerBudgetReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "total_mass".into(),
                                value: None,
                                total: Some(BudgetRole::Mass),
                            }],
                            ..Default::default()
                        },
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "ThermalFlowReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "total_mass".into(),
                                value: None,
                                total: Some(BudgetRole::Mass),
                            }],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "ChassisLabel".into(),
                    satisfies: vec![SatisfyStmt {
                        requirement: "UnrelatedLabelReq".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        let model = Model::new(vec![pkg]);

        // Full matrix returns only (R1, R2) as "coupled"
        let matrix = compute_codependence("coupling_demo", &model, &[], 10.0);
        assert_eq!(matrix.total_requirements, 3);
        assert_eq!(matrix.coupled_pairs, 1);
        assert_eq!(matrix.pairs.len(), 1);
        let p = &matrix.pairs[0];
        assert_eq!(p.relationship, "coupled");
        assert_eq!(p.shared_parts, vec!["PowerAssembly"]);
        assert_eq!(p.shared_budget_contributors, vec!["Motor.mass [mass]"]);
        assert_eq!(p.shared_logic_predicates, vec!["power_flow"]);
        assert_eq!(p.shared_logic_terms, vec!["ac_adapter"]);

        // Pairwise query ["R1", "R3"] explicitly reports "independent"
        let pair = compute_codependence("coupling_demo", &model, &["R1".into(), "R3".into()], 10.0);
        assert_eq!(pair.coupled_pairs, 0);
        assert_eq!(pair.pairs.len(), 1);
        assert_eq!(pair.pairs[0].relationship, "independent");
        assert!(pair.pairs[0].shared_parts.is_empty());
        assert!(pair.pairs[0].shared_logic_predicates.is_empty());
    }

    #[test]
    fn competing_sensitivity_tension_detected() {
        let pkg = Package {
            name: "TensionDemo".into(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R_LIGHT".into()),
                    name: "MaxMassReq".into(),
                    attributes: vec![attr("max_mass", "5.0", "kg"), evidence("actual_mass", "kg")],
                    require_constraints: vec!["actual_mass <= max_mass".into()],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R_HEAVY".into()),
                    name: "MinMassReq".into(),
                    attributes: vec![attr("min_mass", "2.0", "kg"), evidence("actual_mass", "kg")],
                    require_constraints: vec!["actual_mass >= min_mass".into()],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Frame".into(),
                    attributes: vec![mass_role("mass", "3.0")],
                    satisfies: vec![
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "MaxMassReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "actual_mass".into(),
                                value: Some("mass".into()),
                                total: None,
                            }],
                            ..Default::default()
                        },
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "MinMassReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "actual_mass".into(),
                                value: Some("mass".into()),
                                total: None,
                            }],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        let model = Model::new(vec![pkg]);

        let report = compute_codependence("tension_demo", &model, &[], 10.0);
        assert_eq!(report.competing_pairs, 1);
        assert_eq!(report.conflicting_pairs, 0);
        assert_eq!(report.pairs.len(), 1);
        let p = &report.pairs[0];
        assert_eq!(p.relationship, "competing");
        assert!(!p.in_unsat_core);
        let drv = p
            .sensitivity_drivers
            .iter()
            .find(|d| d.parameter == "Frame.mass")
            .expect("expected Frame.mass sensitivity driver");
        assert_eq!(drv.kind, "competing");
        assert!(drv.req_a_delta * drv.req_b_delta < 0.0);
    }

    #[test]
    fn unsat_core_conflict_detected() {
        let pkg = Package {
            name: "UnsatDemo".into(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R_LOW".into()),
                    name: "CapMassReq".into(),
                    attributes: vec![attr("max_mass", "1.0", "kg"), evidence("actual_mass", "kg")],
                    require_constraints: vec!["actual_mass <= max_mass".into()],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R_HIGH".into()),
                    name: "FloorMassReq".into(),
                    attributes: vec![attr("min_mass", "5.0", "kg"), evidence("actual_mass", "kg")],
                    require_constraints: vec!["actual_mass >= min_mass".into()],
                    ..Default::default()
                }),
                // Light (0.5 kg) passes R_LOW and fails R_HIGH; Heavy (6.0 kg) fails R_LOW and passes R_HIGH.
                // Both requirements are therefore needed in the deletion-minimal UNSAT core.
                PackageMember::PartDef(PartDef {
                    name: "LightBody".into(),
                    attributes: vec![mass_role("mass", "0.5")],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "HeavyBody".into(),
                    attributes: vec![mass_role("mass", "6.0")],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BodyVar".into(),
                    is_variation: true,
                    variants: vec![
                        VariantPart {
                            name: "Light".into(),
                            type_name: "LightBody".into(),
                            doc: None,
                        },
                        VariantPart {
                            name: "Heavy".into(),
                            type_name: "HeavyBody".into(),
                            doc: None,
                        },
                    ],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "System".into(),
                    parts: vec![PartUsage {
                        name: Some("body".into()),
                        type_names: vec!["BodyVar".into()],
                        ..Default::default()
                    }],
                    satisfies: vec![
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "CapMassReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "actual_mass".into(),
                                value: Some("body.mass".into()),
                                total: None,
                            }],
                            ..Default::default()
                        },
                        SatisfyStmt {
                            is_typed: true,
                            requirement: "FloorMassReq".into(),
                            bindings: vec![RequirementBinding {
                                attribute: "actual_mass".into(),
                                value: Some("body.mass".into()),
                                total: None,
                            }],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        let model = Model::new(vec![pkg]);

        let report = compute_codependence("unsat_demo", &model, &[], 10.0);
        assert_eq!(report.conflicting_pairs, 1);
        assert_eq!(report.pairs.len(), 1);
        let p = &report.pairs[0];
        assert!(p.in_unsat_core);
        assert_eq!(p.relationship, "conflict");
    }
}
