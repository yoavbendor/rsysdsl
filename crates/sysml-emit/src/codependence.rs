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
use sysml_ir::{Model, Package, PackageMember, RequirementDef};

use crate::blast_radius::{compute_blast_radius, BlastRadiusReport};
use crate::budget::BudgetLimits;
use crate::refute::{refute_requirements, RefuteLimits, RefuteStatus};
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

/// Extract `Logic: ...` statements from a requirement's doc comment.
pub(crate) fn extract_logic_lines(doc: Option<&str>) -> Vec<String> {
    let Some(doc) = doc else {
        return Vec::new();
    };
    doc.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .split_once("Logic:")
                .map(|(_, rest)| rest.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .collect()
}

/// Extract `(predicates, constants)` from `Logic: ...` lines following `docs/LOGIC_REQUIREMENTS.md`
/// syntax (`pred(arg1, arg2)` with `&&`, `=>`, `!=`, ignoring `false`, uppercase variables, and `_`).
pub(crate) fn extract_logic_symbols(lines: &[String]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut predicates = BTreeSet::new();
    let mut constants = BTreeSet::new();

    #[derive(PartialEq, Eq)]
    enum Tok {
        Ident(String),
        LParen,
        RParen,
        Other,
    }

    for line in lines {
        let mut toks = Vec::new();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i] as char;
            if c.is_whitespace() {
                i += 1;
            } else if c.is_ascii_alphanumeric() || c == '_' {
                let start = i;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_')
                {
                    i += 1;
                }
                toks.push(Tok::Ident(line[start..i].to_string()));
            } else if c == '(' {
                toks.push(Tok::LParen);
                i += 1;
            } else if c == ')' {
                toks.push(Tok::RParen);
                i += 1;
            } else {
                toks.push(Tok::Other);
                i += 1;
            }
        }

        let mut paren_depth = 0usize;
        for idx in 0..toks.len() {
            match &toks[idx] {
                Tok::LParen => paren_depth += 1,
                Tok::RParen => paren_depth = paren_depth.saturating_sub(1),
                Tok::Ident(ident) => {
                    let is_lowercase_ident =
                        ident != "false" && ident.starts_with(|c: char| c.is_ascii_lowercase());
                    if !is_lowercase_ident {
                        continue;
                    }
                    let next_is_lparen = matches!(toks.get(idx + 1), Some(Tok::LParen));
                    if next_is_lparen {
                        predicates.insert(ident.clone());
                    } else if paren_depth > 0 {
                        constants.insert(ident.clone());
                    }
                }
                Tok::Other => {}
            }
        }
    }

    (predicates, constants)
}

fn is_library_pkg(pkg: &Package) -> bool {
    pkg.is_library
        || pkg.name.starts_with("SysmlStd")
        || pkg.name == "ISO26262Metadata"
        || pkg.name == sysml_ir::TBD_METADATA_PACKAGE
        || pkg.name == sysml_ir::CUSTOM_UNIT_METADATA_PACKAGE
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
    if is_library_pkg(pkg) {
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
    let model_name = model_name.into();
    let mut raw_reqs = Vec::new();
    for pkg in &model.packages {
        collect_reqs(pkg, "", &mut raw_reqs);
    }

    let reqs: Vec<ReqEntry<'_>> = raw_reqs
        .into_iter()
        .map(|(pkg_name, qpkg, rdef)| {
            let label = match &rdef.short_name {
                Some(id) => format!("{id} ({})", rdef.name),
                None => rdef.name.clone(),
            };
            let qname = format!("{qpkg}::{}", rdef.name);
            let blast = compute_blast_radius("", model, &qname);
            let satisfied_by: BTreeSet<String> = blast.satisfied_by.iter().cloned().collect();
            let mut bindings = BTreeSet::new();
            for b in &blast.bound_attributes {
                bindings.insert(format!(
                    "{}.{}",
                    b.part,
                    normalize_binding_path(&b.design_path)
                ));
            }
            for bb in &blast.budget_bindings {
                bindings.insert(format!("{}.budget({})", bb.part, bb.role));
            }
            let budget_contributors: BTreeSet<String> =
                blast.budget_contributors.iter().cloned().collect();
            let states_and_safety: BTreeSet<String> = blast
                .affected_states
                .iter()
                .chain(blast.affected_safety.iter())
                .cloned()
                .collect();
            let logic_lines = extract_logic_lines(rdef.doc.as_deref());
            let (logic_predicates, logic_terms) = extract_logic_symbols(&logic_lines);
            ReqEntry {
                pkg_name: pkg_name.to_string(),
                qpkg,
                label,
                def: rdef,
                blast,
                satisfied_by,
                bindings,
                budget_contributors,
                states_and_safety,
                logic_predicates,
                logic_terms,
            }
        })
        .collect();

    // 2. Sensitivity tension via `what-if`
    let what_if = run_what_if(model, delta_pct, &BudgetLimits::default());
    let mut param_drivers: BTreeMap<String, Vec<(usize, f64)>> = BTreeMap::new();
    for d in &what_if.top_drivers {
        let Some(cid) = d.affected_metric.strip_prefix("margin ") else {
            continue;
        };
        let delta = round6(d.high_total - d.low_total);
        if delta == 0.0 {
            continue;
        }
        let param = format!("{}.{}", d.element, d.attribute);
        for req_idx in match_constraint_id_to_reqs(cid, &reqs) {
            param_drivers
                .entry(param.clone())
                .or_default()
                .push((req_idx, delta));
        }
    }

    // 3. UNSAT-core conflict via `refute`
    let refute = refute_requirements(model, &RefuteLimits::default());
    let mut unsat_set = BTreeSet::new();
    if refute.status == RefuteStatus::Refuted {
        for c in &refute.minimal_unsat_core {
            for req_idx in match_constraint_id_to_reqs(&c.id, &reqs) {
                unsat_set.insert(req_idx);
            }
        }
    }

    // 4. Select pairs to evaluate
    let mut missing_requirements = Vec::new();
    let mut candidate_pairs: Vec<(usize, usize)> = Vec::new();
    let keep_independent;

    if req_queries.is_empty() {
        keep_independent = false;
        for i in 0..reqs.len() {
            for j in (i + 1)..reqs.len() {
                candidate_pairs.push((i, j));
            }
        }
    } else if req_queries.len() == 1 {
        keep_independent = false;
        match resolve_req_query(&reqs, &req_queries[0]) {
            Ok(target) => {
                for other in 0..reqs.len() {
                    if other != target {
                        candidate_pairs.push((target, other));
                    }
                }
            }
            Err(m) => missing_requirements.push(m),
        }
    } else {
        keep_independent = true;
        let mut resolved = Vec::new();
        for q in req_queries {
            match resolve_req_query(&reqs, q) {
                Ok(idx) => {
                    if !resolved.contains(&idx) {
                        resolved.push(idx);
                    }
                }
                Err(m) => missing_requirements.push(m),
            }
        }
        for a in 0..resolved.len() {
            for b in (a + 1)..resolved.len() {
                candidate_pairs.push((resolved[a], resolved[b]));
            }
        }
    }

    // Helper: pick dominant delta for a req on a parameter
    let dominant_delta = |entries: &[(usize, f64)], req_idx: usize| -> Option<f64> {
        entries
            .iter()
            .filter(|(idx, _)| *idx == req_idx)
            .map(|(_, d)| *d)
            .max_by(|x, y| x.abs().total_cmp(&y.abs()))
    };

    // 5. Evaluate pairs
    let mut pairs = Vec::new();
    for (i, j) in candidate_pairs {
        let a = &reqs[i];
        let b = &reqs[j];

        let in_unsat_core = unsat_set.contains(&i) && unsat_set.contains(&j);
        let direct_refinement = has_direct_refinement(a, b);
        let shared_parts = set_intersection(&a.satisfied_by, &b.satisfied_by);
        let shared_bindings = set_intersection(&a.bindings, &b.bindings);
        let shared_budget_contributors =
            set_intersection(&a.budget_contributors, &b.budget_contributors);
        let shared_states_or_safety = set_intersection(&a.states_and_safety, &b.states_and_safety);
        let shared_logic_predicates = set_intersection(&a.logic_predicates, &b.logic_predicates);
        let shared_logic_terms = set_intersection(&a.logic_terms, &b.logic_terms);

        let mut sensitivity_drivers = Vec::new();
        for (param, entries) in &param_drivers {
            let (Some(da), Some(db)) = (dominant_delta(entries, i), dominant_delta(entries, j))
            else {
                continue;
            };
            let prod = da * db;
            let kind = if prod < 0.0 {
                "competing"
            } else if prod > 0.0 {
                "synergistic"
            } else {
                continue;
            };
            sensitivity_drivers.push(TensionDriver {
                parameter: param.clone(),
                req_a_delta: da,
                req_b_delta: db,
                kind: kind.to_string(),
            });
        }
        sensitivity_drivers.sort_by(|x, y| x.parameter.cmp(&y.parameter));

        let has_any_signal = in_unsat_core
            || direct_refinement
            || !shared_parts.is_empty()
            || !shared_bindings.is_empty()
            || !shared_budget_contributors.is_empty()
            || !shared_states_or_safety.is_empty()
            || !shared_logic_predicates.is_empty()
            || !shared_logic_terms.is_empty()
            || !sensitivity_drivers.is_empty();

        if !keep_independent && !has_any_signal {
            continue;
        }

        let relationship = if in_unsat_core {
            "conflict"
        } else if sensitivity_drivers.iter().any(|d| d.kind == "competing") {
            "competing"
        } else if has_any_signal {
            "coupled"
        } else {
            "independent"
        };

        pairs.push(RequirementPairCoupling {
            req_a: a.label.clone(),
            req_b: b.label.clone(),
            relationship: relationship.to_string(),
            in_unsat_core,
            direct_refinement,
            shared_parts,
            shared_bindings,
            shared_budget_contributors,
            shared_states_or_safety,
            shared_logic_predicates,
            shared_logic_terms,
            sensitivity_drivers,
        });
    }

    // 6. Deterministic sort
    pairs.sort_by(|a, b| {
        relationship_rank(&a.relationship)
            .cmp(&relationship_rank(&b.relationship))
            .then_with(|| a.req_a.cmp(&b.req_a))
            .then_with(|| a.req_b.cmp(&b.req_b))
    });

    let coupled_pairs = pairs
        .iter()
        .filter(|p| p.relationship != "independent")
        .count();
    let competing_pairs = pairs
        .iter()
        .filter(|p| p.relationship == "competing")
        .count();
    let conflicting_pairs = pairs
        .iter()
        .filter(|p| p.relationship == "conflict")
        .count();

    CodependenceReport {
        model: model_name,
        delta_pct,
        total_requirements: reqs.len(),
        coupled_pairs,
        competing_pairs,
        conflicting_pairs,
        missing_requirements,
        pairs,
    }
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
    fn logic_helpers_extract_predicates_and_constants() {
        let lines = extract_logic_lines(Some(
            "Thermal policy.\nLogic: power_flow(ac_adapter, bus) && before(X, Y)\nLogic: optics(window, opaque) => false\n",
        ));
        assert_eq!(
            lines,
            vec![
                "power_flow(ac_adapter, bus) && before(X, Y)".to_string(),
                "optics(window, opaque) => false".to_string(),
            ]
        );
        let (preds, terms) = extract_logic_symbols(&lines);
        assert_eq!(
            preds,
            BTreeSet::from(["before".into(), "optics".into(), "power_flow".into()])
        );
        assert_eq!(
            terms,
            BTreeSet::from([
                "ac_adapter".into(),
                "bus".into(),
                "opaque".into(),
                "window".into()
            ])
        );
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
