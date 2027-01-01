//! ASPICE Bidirectional Traceability Matrix generator (`rsysdsl trace-matrix`).
//!
//! Builds a deterministic, audit-ready traceability matrix linking:
//! `Upstream Refinement -> Requirement (ID + Constraints) -> Satisfying Architecture Parts
//!  -> Allocated Functions (perform action) -> Verification Status + Evidence`
//! with JSON, Markdown, and RFC-4180 CSV renderers.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::{Formula, Model, Verdict, VerificationReport};

mod index;
use index::{upper_first, Index};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceRow {
    pub req_id: String,
    pub req_name: String,
    pub package: String,
    pub rationale: Option<String>,
    pub constraints: Vec<Formula>,
    pub refines: Vec<String>,
    pub satisfied_by: Vec<String>,
    pub allocated_functions: Vec<String>,
    pub verification_status: String,
    pub verification_scenario: Option<String>,
    pub evidence: Option<serde_json::Value>,
    /// Attributes marked `#[sysml::attr(..., evidence)]` (measured values, not limits).
    #[serde(default)]
    pub evidence_attributes: Vec<String>,
    /// Where the requirement's evidence comes from: `verification` (a verdict exists),
    /// `no evidence supplied` (evidence attributes have no value and no verdict exists),
    /// `model default (placeholder)` (an evidence attribute holds a model value),
    /// `unmarked` (constrained, but no attribute is marked `evidence`), or `n/a`.
    #[serde(default)]
    pub evidence_source: String,
    /// Constraint comparisons whose two operands hold the same model value (limit copied
    /// into the "measured" value).
    #[serde(default)]
    pub hollow_comparisons: Vec<String>,
    /// TBD markers on the requirement or on / within its satisfying parts
    /// (`<element> [<kind>, resolve by <phase>]: <reason>`).
    #[serde(default)]
    pub tbds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceMatrixSummary {
    pub total_requirements: usize,
    pub satisfied_requirements: usize,
    pub satisfaction_coverage_pct: f64,
    pub constrained_requirements: usize,
    pub verified_pass: usize,
    pub verified_fail: usize,
    pub unverified: usize,
    pub verification_coverage_pct: f64,
    pub total_parts: usize,
    pub total_actions: usize,
    pub total_perform_allocations: usize,
    pub total_calcs: usize,
    pub total_state_defs: usize,
    /// Constrained requirements with no verdict whose evidence is only a model value (no
    /// attribute marked `evidence`, or an evidence attribute with a default). Evidence left
    /// without a value (`no evidence supplied`) is not counted: it claims nothing.
    #[serde(default)]
    pub placeholder_evidence: usize,
    /// Requirements with at least one hollow comparison (see [`TraceRow::hollow_comparisons`]).
    #[serde(default)]
    pub hollow_requirements: usize,
    /// All TBD markers of the model (see `rsysdsl tbd`).
    #[serde(default)]
    pub tbd_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceMatrix {
    pub model: String,
    pub summary: TraceMatrixSummary,
    pub modeled_calcs: Vec<String>,
    pub rows: Vec<TraceRow>,
}

/// Build an ASPICE bidirectional traceability matrix from any `sysml_ir::Model`
/// and optional executable `VerificationReport`.
pub fn build_trace_matrix(
    model_name: impl Into<String>,
    model: &Model,
    verification: Option<&VerificationReport>,
) -> TraceMatrix {
    sysml_ir::scope::analyze(model, |model| trace_matrix(model_name, model, verification))
}

fn trace_matrix(
    model_name: impl Into<String>,
    model: &Model,
    verification: Option<&VerificationReport>,
) -> TraceMatrix {
    let mut index = Index::default();
    model.packages.iter().for_each(|pkg| index.add(pkg));

    // Index verification verdicts by req_id and req_name
    let mut verdicts_by_key: BTreeMap<&str, &sysml_ir::VerificationVerdict> = BTreeMap::new();
    if let Some(vrep) = verification {
        for v in &vrep.verdicts {
            verdicts_by_key.insert(v.req_id.as_str(), v);
            verdicts_by_key.insert(v.req_name.as_str(), v);
        }
    }

    let mut rows = Vec::with_capacity(index.reqs.len());
    let mut satisfied_count = 0usize;
    let mut constrained_count = 0usize;
    let mut verified_pass = 0usize;
    let mut limits_passed = 0usize;
    let mut verified_fail = 0usize;
    let mut unverified = 0usize;
    let mut placeholder_evidence = 0usize;
    let mut hollow_requirements = 0usize;
    let ledger = sysml_ir::tbd::collect_tbd_ledger(model);

    for (pkg_name, rdef) in &index.reqs {
        let req_id = rdef.short_name.clone().unwrap_or_else(|| rdef.name.clone());
        if !rdef.require_constraints.is_empty() {
            constrained_count += 1;
        }

        let satisfiers = index.satisfiers_of(rdef);
        if !satisfiers.is_empty() {
            satisfied_count += 1;
        }
        // The functions of the parts, and the names that an open point of the requirement or of
        // these parts has in it.
        let mut alloc_fns: BTreeSet<String> = BTreeSet::new();
        let mut owners = BTreeSet::from([rdef.name.clone()]);
        for satisfier in &satisfiers {
            let stops = index.stops(satisfier);
            alloc_fns.extend(index.functions(&stops));
            for stop in stops {
                owners.extend([upper_first(&stop.name), stop.name]);
                owners.extend(stop.types);
            }
        }
        let satisfied_by: BTreeSet<String> = satisfiers.into_iter().map(|s| s.path).collect();
        let tbds: Vec<String> = ledger
            .iter()
            .filter(|e| e.element.split("::").any(|seg| owners.contains(seg)))
            .map(|e| {
                format!(
                    "{} [{}, resolve by {}]: {}",
                    e.element,
                    e.kind.as_str(),
                    e.resolve_by.as_str(),
                    e.reason
                )
            })
            .collect();

        let verdict = verdicts_by_key
            .get(req_id.as_str())
            .or_else(|| verdicts_by_key.get(rdef.name.as_str()))
            .copied();

        let (verification_status, verification_scenario, evidence) = match verdict {
            Some(v) => {
                match v.status {
                    Verdict::Pass => {
                        verified_pass += 1;
                        limits_passed += usize::from(!rdef.require_constraints.is_empty());
                    }
                    Verdict::Fail | Verdict::Error => verified_fail += 1,
                    Verdict::Unknown | Verdict::NotApplicable => unverified += 1,
                }
                (
                    v.status.as_str().to_string(),
                    Some(v.scenario.clone()),
                    Some(v.evidence.clone()),
                )
            }
            None => {
                unverified += 1;
                ("unverified".to_string(), None, None)
            }
        };

        let ev = crate::evidence::analyze_requirement(rdef);
        let evidence_source = if verdict.is_some() {
            "verification"
        } else if rdef.require_constraints.is_empty() {
            "n/a"
        } else if ev.evidence_attributes.is_empty() {
            placeholder_evidence += 1;
            "unmarked"
        } else if ev.evidence_with_model_value.is_empty() {
            "no evidence supplied"
        } else {
            placeholder_evidence += 1;
            "model default (placeholder)"
        };
        if !ev.hollow_comparisons.is_empty() {
            hollow_requirements += 1;
        }

        let refines: Vec<String> = rdef
            .refinements
            .iter()
            .map(|r| r.supplier.clone())
            .collect();

        rows.push(TraceRow {
            req_id,
            req_name: rdef.name.clone(),
            package: pkg_name.clone(),
            rationale: rdef.rationale.clone(),
            constraints: rdef.require_constraints.clone(),
            refines,
            satisfied_by: satisfied_by.into_iter().collect(),
            allocated_functions: alloc_fns.into_iter().collect(),
            verification_status,
            verification_scenario,
            evidence,
            evidence_attributes: ev.evidence_attributes,
            evidence_source: evidence_source.to_string(),
            hollow_comparisons: ev.hollow_comparisons,
            tbds,
        });
    }

    rows.sort_by(|a, b| a.req_id.cmp(&b.req_id).then(a.req_name.cmp(&b.req_name)));

    let total_requirements = rows.len();
    let satisfaction_coverage_pct = if total_requirements == 0 {
        100.0
    } else {
        round1((satisfied_count as f64 / total_requirements as f64) * 100.0)
    };
    let verification_coverage_pct = if constrained_count == 0 {
        100.0
    } else {
        round1((limits_passed as f64 / constrained_count as f64) * 100.0)
    };

    TraceMatrix {
        model: model_name.into(),
        summary: TraceMatrixSummary {
            total_requirements,
            satisfied_requirements: satisfied_count,
            satisfaction_coverage_pct,
            constrained_requirements: constrained_count,
            verified_pass,
            verified_fail,
            unverified,
            verification_coverage_pct,
            total_parts: index.parts.len(),
            total_actions: index.actions,
            total_perform_allocations: index.performs,
            total_calcs: index.calcs.len(),
            total_state_defs: index.states,
            placeholder_evidence,
            hollow_requirements,
            tbd_count: ledger.len(),
        },
        modeled_calcs: index.calcs,
        rows,
    }
}

/// Render a `TraceMatrix` as a GitHub-Flavored Markdown table suitable for PRs and ASPICE artifacts.
pub fn render_trace_matrix_markdown(matrix: &TraceMatrix) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# ASPICE Bidirectional Traceability Matrix — `{}`\n",
        matrix.model
    );
    let s = &matrix.summary;
    let _ = writeln!(
        out,
        "- **Requirements:** {} total | {} satisfied ({:.1}%) | {} constrained | {} verified PASS / {} FAIL / {} unverified ({:.1}% constrained coverage)",
        s.total_requirements,
        s.satisfied_requirements,
        s.satisfaction_coverage_pct,
        s.constrained_requirements,
        s.verified_pass,
        s.verified_fail,
        s.unverified,
        s.verification_coverage_pct,
    );
    let _ = writeln!(
        out,
        "- **Architecture:** {} part defs | {} action defs | {} perform allocations | {} modeled calcs | {} state defs\n",
        s.total_parts, s.total_actions, s.total_perform_allocations, s.total_calcs, s.total_state_defs
    );
    if s.placeholder_evidence > 0 || s.hollow_requirements > 0 {
        let _ = writeln!(
            out,
            "- **Evidence:** {} constrained requirement(s) rely only on model values (not verification evidence) | {} hollow (measured value equals the limit)\n",
            s.placeholder_evidence, s.hollow_requirements
        );
    }
    if s.tbd_count > 0 {
        let _ = writeln!(
            out,
            "- **TBDs:** {} open (see the TBDs column and `rsysdsl tbd`)\n",
            s.tbd_count
        );
    }
    let _ = writeln!(
        out,
        "| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- | --- | --- |");
    for row in &matrix.rows {
        let sat = if row.satisfied_by.is_empty() {
            "—".to_string()
        } else {
            row.satisfied_by.join(", ")
        };
        let fns = if row.allocated_functions.is_empty() {
            "—".to_string()
        } else {
            row.allocated_functions.join(", ")
        };
        let cons = if row.constraints.is_empty() {
            "—".to_string()
        } else {
            row.constraints
                .iter()
                .map(|c| format!("`{}`", c.replace('|', "\\|")))
                .collect::<Vec<_>>()
                .join("; ")
        };
        let status = match row.verification_status.as_str() {
            "pass" => "PASS",
            "fail" => "FAIL",
            other => other,
        };
        let mut scenario = match &row.verification_scenario {
            Some(s) if !s.is_empty() => format!(" (scenario: {})", s.replace('|', "\\|")),
            _ => String::new(),
        };
        match row.evidence_source.as_str() {
            "model default (placeholder)" => {
                scenario.push_str(" — evidence is a model default (placeholder)")
            }
            "no evidence supplied" => scenario.push_str(" — no evidence supplied yet"),
            "unmarked" => scenario.push_str(" — no `evidence` attribute"),
            _ => {}
        }
        if !row.hollow_comparisons.is_empty() {
            scenario.push_str(&format!(
                " — HOLLOW: {}",
                row.hollow_comparisons.join("; ").replace('|', "\\|")
            ));
        }
        let tbds = if row.tbds.is_empty() {
            "—".to_string()
        } else {
            row.tbds.join("; ").replace('|', "\\|")
        };
        let _ = writeln!(
            out,
            "| `{}` | `{}` | `{}` | {} | {} | {} | **{}**{} | {} |",
            row.req_id, row.req_name, row.package, sat, fns, cons, status, scenario, tbds
        );
    }
    out
}

/// Render a `TraceMatrix` as RFC-4180 CSV for DOORS / Polarion / spreadsheet import.
pub fn render_trace_matrix_csv(matrix: &TraceMatrix) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "req_id,req_name,package,satisfied_by,allocated_functions,constraints,refines,verification_status,verification_scenario,evidence_source,tbds"
    );
    for row in &matrix.rows {
        let fields = [
            row.req_id.clone(),
            row.req_name.clone(),
            row.package.clone(),
            row.satisfied_by.join("; "),
            row.allocated_functions.join("; "),
            row.constraints.join("; "),
            row.refines.join("; "),
            row.verification_status.clone(),
            row.verification_scenario.clone().unwrap_or_default(),
            row.evidence_source.clone(),
            row.tbds.join("; "),
        ];
        let line = fields
            .iter()
            .map(|f| csv_escape(f))
            .collect::<Vec<_>>()
            .join(",");
        let _ = writeln!(out, "{line}");
    }
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
