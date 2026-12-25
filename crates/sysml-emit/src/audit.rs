//! Traceability completeness and semantic validation audit (`rsysdsl audit`).
//!
//! Enforces that a Rust-authored SysML v2 model has:
//! 1. Zero Open-MBEE `sysml-toolkit` syntax, body-context, or semantic errors
//!    (and optionally zero warnings against the OMG Standard Library in `--strict` mode).
//! 2. Zero orphan `requirement def`s (every declared requirement must be satisfied
//!    by at least one part or specification `satisfy` link).
//! 3. Full verification coverage (when a `VerificationReport` is supplied, every
//!    constrained `requirement def` must have a recorded PASS verdict linked by ID).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use sysml_ir::{
    Import, ImportWildcard, Model, Package, PackageMember, PartUsage, RequirementDef,
    RequirementUsage, TbdPhase, VerificationReport, VerificationStatus,
};

use crate::tbd::{collect_tbd_ledger, overdue_at, TbdEntry};

use crate::emit::emit_model;
use crate::validate::{discover_omg_stdlib, validate_sysml_units_with_lib};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditFinding {
    pub rule: String,
    pub severity: String,
    pub element: String,
    pub message: String,
}

/// Maturity-gated implementation readiness summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessSummary {
    /// Highest maturity phase this model currently clears (`concept`, `preliminary`, `detailed`, `release`).
    pub achieved_phase: TbdPhase,
    /// Constrained or unconstrained requirements whose transitive `blast_radius.design_coupled` is `false`
    /// (0 `bind(...)` design bindings and 0 `verify` links — "paper satisfy").
    #[serde(default)]
    pub uncoupled_requirements: Vec<String>,
    /// Non-abstract leaf requirements (no downstream refinements) with no `require_constraint`,
    /// no `Logic:` line in doc, and no `#[sysml::tbd]` marker.
    #[serde(default)]
    pub prose_only_leaf_requirements: Vec<String>,
    /// Constrained requirements whose attributes are all static literal defaults (0 `evidence`, 0 `bind`).
    #[serde(default)]
    pub tautological_requirements: Vec<String>,
    /// `@SafetyGoal` requirements whose `safe_state` matches no modeled state in their scoped `StateDef`.
    #[serde(default)]
    pub missing_safe_states: Vec<String>,
    /// Constrained requirements lacking a passing verification verdict (blocks `release`).
    #[serde(default)]
    pub unverified_at_release: Vec<String>,
    /// `true` when the model defines non-library parts but zero requirements.
    #[serde(default)]
    pub zero_requirements: bool,
    /// Concise human/LLM-readable blockers preventing advancement to the next maturity phase.
    #[serde(default)]
    pub blockers_for_next_phase: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub ok: bool,
    pub stdlib_loaded: bool,
    pub validation_ok: bool,
    pub validation_errors: usize,
    pub validation_warnings: usize,
    pub total_requirements: usize,
    pub satisfied_requirements: usize,
    pub orphan_requirements: Vec<String>,
    pub unverified_constrained_requirements: Vec<String>,
    /// Requirements whose constraint compares two attributes holding the same model value
    /// (a "measured" value copied from the limit). Reported as `hollow-requirement` warnings;
    /// they do not fail the audit (inventing a different number would be worse): mark the
    /// measured attribute `evidence` and supply it from a verification case.
    #[serde(default)]
    pub hollow_requirements: Vec<String>,
    pub total_calcs: usize,
    pub findings: Vec<AuditFinding>,
    /// Number of TBD markers (escape hatches) in the model.
    #[serde(default)]
    pub tbd_count: usize,
    /// Every TBD marker: element, kind (unit|value|element|channel|custom_unit), reason,
    /// owner, resolve_by.
    #[serde(default)]
    pub tbd_ledger: Vec<TbdEntry>,
    /// Design maturity the model is audited at (`--maturity`, default `concept`).
    #[serde(default = "default_maturity")]
    pub maturity: TbdPhase,
    /// TBDs due at or before `maturity` (`resolve_by <= maturity`); fail the audit in `--strict`.
    #[serde(default)]
    pub overdue_tbds: Vec<TbdEntry>,
    /// C2.1: every requirement with `require constraint`s, evaluated by the IR expression
    /// evaluator (`expr_eval`) on the requirement's own attribute values: `pass` / `fail` when
    /// every operand has a value, `unknown` (with reasons) when an operand is a TBD, unmeasured
    /// evidence or has no value, `error` for a dimension mismatch, unresolved reference or
    /// parse failure. Owner decision (C3.0b): an `error` verdict is a `requirement-evaluation-error`
    /// finding that fails the audit under `--strict` (a warning otherwise); `fail` and `unknown`
    /// are report-only.
    #[serde(default)]
    pub requirement_evaluations: Vec<RequirementEvaluation>,
    /// What the audit could not verify: open TBDs and the requirement evaluation counts. A
    /// passing audit can still have these, so they are summarized to keep a clean exit from being
    /// read as verified.
    #[serde(default)]
    pub verification: VerificationSummary,
    /// Maturity-gated implementation readiness summary.
    #[serde(default)]
    pub readiness: ReadinessSummary,
}

/// The unverified part of an audit (see [`AuditReport::verification`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationSummary {
    /// Open TBD markers: every entry of `tbd_ledger`.
    pub open_tbds: usize,
    pub requirements: RequirementVerdictCounts,
}

/// How many requirement evaluations (see [`AuditReport::requirement_evaluations`]) reached each
/// verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementVerdictCounts {
    pub pass: usize,
    pub fail: usize,
    pub unknown: usize,
    pub error: usize,
}

/// IR evaluation of one requirement's constraints (see [`AuditReport::requirement_evaluations`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementEvaluation {
    /// `"<id> (<name>)"`, as in the other requirement lists.
    pub requirement: String,
    pub verdict: crate::expr_eval::Verdict,
    pub constraints: Vec<crate::expr_eval::ConstraintOutcome>,
}

/// Evaluate every requirement definition's `require constraint`s on its own values.
pub fn evaluate_requirements(model: &Model) -> Vec<RequirementEvaluation> {
    sysml_ir::scope::analyze(model, evaluate_all)
}

fn evaluate_all(model: &Model) -> Vec<RequirementEvaluation> {
    use crate::expr_eval::{combine, evaluate_constraint, Evaluator, RequirementScope};
    let index = index_requirements(model);
    let ev = Evaluator::new(model);
    index
        .defs
        .iter()
        .filter(|e| !e.def.require_constraints.is_empty())
        .map(|e| {
            let r = e.def;
            let scope = RequirementScope::new(model, r);
            let constraints: Vec<_> = r
                .require_constraints
                .iter()
                .map(|c| evaluate_constraint(&ev, c, &scope))
                .collect();
            let id = r.short_name.as_deref().unwrap_or(r.name.as_str());
            RequirementEvaluation {
                requirement: format!("{id} ({})", e.display),
                verdict: combine(&constraints),
                constraints,
            }
        })
        .collect()
}

fn default_maturity() -> TbdPhase {
    TbdPhase::Concept
}

const READINESS_GATE_RULES: &[&str] = &[
    "tbd-overdue",
    "uncoupled-requirement",
    "prose-only-requirement",
    "no-requirements",
    "tautological-requirement",
    "hollow-requirement-strict",
    "missing-safe-state",
    "unverified-release-requirement",
];

/// Apply the S7 maturity rule and implementation-readiness gates:
/// - Every TBD whose `resolve_by` is at or before `maturity` is `tbd-overdue`.
/// - `Preliminary` (and higher) gates uncoupled requirements, prose-only leaf requirements, and zero-requirement models with parts.
/// - `Detailed` (and higher) additionally gates tautological requirements, hollow requirements, and missing safe states.
/// - `Release` additionally gates unverified constrained requirements.
///
/// Under `strict`, any maturity-gated finding is emitted as an `"error"` and sets `report.ok = false`.
pub fn apply_maturity(report: &mut AuditReport, maturity: TbdPhase, strict: bool) {
    report
        .findings
        .retain(|f| !READINESS_GATE_RULES.contains(&f.rule.as_str()));
    report.maturity = maturity;
    report.overdue_tbds = overdue_at(&report.tbd_ledger, maturity);
    let severity = if strict { "error" } else { "warning" };
    let mut gate_failed = !report.overdue_tbds.is_empty();

    for e in &report.overdue_tbds {
        report.findings.push(AuditFinding {
            rule: "tbd-overdue".to_string(),
            severity: severity.to_string(),
            element: e.element.clone(),
            message: format!(
                "{} TBD due by `{}` is still open at maturity `{}`: {}",
                e.kind.as_str(),
                e.resolve_by.as_str(),
                maturity.as_str(),
                e.reason
            ),
        });
    }

    if maturity >= TbdPhase::Preliminary {
        for el in &report.readiness.uncoupled_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "uncoupled-requirement".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "requirement has `satisfy` only (paper link, blast radius = 0); add `bind(...)` design bindings on `#[sysml::satisfy]` or link a `#[sysml::verification]` case with `#[sysml::verify]`".to_string(),
            });
        }
        for el in &report.readiness.prose_only_leaf_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "prose-only-requirement".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "leaf requirement has no `require_constraint`, no `Logic:` line, and no `#[sysml::tbd]`; add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic(\"...\")]`, refine with child requirements, or mark `#[sysml::tbd]`".to_string(),
            });
        }
        if report.readiness.zero_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "no-requirements".to_string(),
                severity: severity.to_string(),
                element: "<model>".to_string(),
                message: "model defines non-library parts but zero requirements; add `#[sysml::requirement]` definitions and `#[sysml::satisfy]` links".to_string(),
            });
        }
    }

    if maturity >= TbdPhase::Detailed {
        for el in &report.readiness.tautological_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "tautological-requirement".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "constrained requirement attributes are all static literal defaults (0 `evidence`, 0 `bind`); mark measured attributes `#[sysml::attr(..., evidence)]` without a default or bind via `#[sysml::satisfy(..., bind(...))]`".to_string(),
            });
        }
        for el in &report.hollow_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "hollow-requirement-strict".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "hollow requirement comparison (measured value copied from limit) fails detailed maturity gate; mark measured attribute `#[sysml::attr(..., evidence)]` without a default".to_string(),
            });
        }
        for el in &report.readiness.missing_safe_states {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "missing-safe-state".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "@SafetyGoal `safe_state` matches no modeled state in its scoped `StateDef`; add the matching state variant or align `safe_state`".to_string(),
            });
        }
    }

    if maturity >= TbdPhase::Release {
        for el in &report.readiness.unverified_at_release {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "unverified-release-requirement".to_string(),
                severity: severity.to_string(),
                element: el.clone(),
                message: "constrained requirement lacks a passing verification verdict for release maturity; supply a `VerificationReport` with PASS verdicts covering all constrained requirements".to_string(),
            });
        }
    }

    if strict && gate_failed {
        report.ok = false;
    }
}

/// Audit a `sysml_ir::Model` without loading the OMG Standard Library (fast path).
pub fn audit_model(
    model_name: &str,
    model: &Model,
    verification: Option<&VerificationReport>,
) -> AuditReport {
    audit_model_with_lib(model_name, model, verification, None, false)
}

/// Audit a `sysml_ir::Model` with an optional explicit OMG Standard Library path.
/// Unlike [`audit_model_with_stdlib`], `lib_dir = None` skips stdlib loading.
pub fn audit_model_with_lib(
    model_name: &str,
    model: &Model,
    verification: Option<&VerificationReport>,
    lib_dir: Option<&Path>,
    strict: bool,
) -> AuditReport {
    let emitted = emit_model(model);
    let val = validate_sysml_units_with_lib(&[(format!("{model_name}.sysml"), emitted)], lib_dir);
    build_audit_report(model, verification, val, strict)
}

/// Audit raw `.sysml` source units alongside their lifted IR `Model` against an optional
/// OMG Standard Library path (preserving exact source file names and line numbers in findings).
pub fn audit_units_with_lib(
    units: &[(String, String)],
    model: &Model,
    verification: Option<&VerificationReport>,
    lib_dir: Option<&Path>,
    strict: bool,
) -> AuditReport {
    let val = validate_sysml_units_with_lib(units, lib_dir);
    build_audit_report(model, verification, val, strict)
}

/// Audit a `sysml_ir::Model` against the official OMG Standard Library (`sysml.library`),
/// using `lib_dir` if provided or auto-discovering `sysml.library` otherwise.
/// When `strict` is `true`, any validation warning also fails the audit.
pub fn audit_model_with_stdlib(
    model_name: &str,
    model: &Model,
    verification: Option<&VerificationReport>,
    lib_dir: Option<&Path>,
    strict: bool,
) -> AuditReport {
    let discovered;
    let resolved = match lib_dir {
        Some(p) => Some(p),
        None => {
            discovered = discover_omg_stdlib();
            discovered.as_deref()
        }
    };
    audit_model_with_lib(model_name, model, verification, resolved, strict)
}

fn build_audit_report(
    model: &Model,
    verification: Option<&VerificationReport>,
    val: crate::validate::ValidationReport,
    strict: bool,
) -> AuditReport {
    sysml_ir::scope::analyze(model, |model| {
        audit_report(model, verification, val, strict)
    })
}

fn audit_report(
    model: &Model,
    verification: Option<&VerificationReport>,
    val: crate::validate::ValidationReport,
    strict: bool,
) -> AuditReport {
    let index = index_requirements(model);
    let total_calcs = index.total_calcs;

    let mut findings = Vec::new();
    if !val.valid {
        for err in val
            .syntax_errors
            .iter()
            .chain(val.context_errors.iter())
            .chain(val.model_errors.iter())
        {
            findings.push(AuditFinding {
                rule: format!("openmbee:{}", err.stage),
                severity: "error".to_string(),
                element: format!("{}:{}:{}", err.unit, err.line, err.column),
                message: err.message.clone(),
            });
        }
    }
    for warn in &val.warnings {
        findings.push(AuditFinding {
            rule: if strict {
                format!("openmbee:strict-warning:{}", warn.stage)
            } else {
                format!("openmbee:warning:{}", warn.stage)
            },
            severity: if strict {
                "error".to_string()
            } else {
                "warning".to_string()
            },
            element: format!("{}:{}:{}", warn.unit, warn.line, warn.column),
            message: warn.message.clone(),
        });
    }

    let mut orphan_requirements = Vec::new();
    for e in &index.defs {
        let req_id = e.def.short_name.as_deref().unwrap_or(e.def.name.as_str());
        if !index.satisfied.contains(&e.qname) {
            let label = format!("{req_id} ({})", e.display);
            orphan_requirements.push(label.clone());
            findings.push(AuditFinding {
                rule: "orphan-requirement".to_string(),
                severity: "error".to_string(),
                element: label,
                message: format!(
                    "requirement `{}` has no `satisfy` link in any part or specification",
                    e.display
                ),
            });
        }
    }

    let mut unverified_constrained_requirements = Vec::new();
    if let Some(vrep) = verification {
        let mut passed_ids: BTreeSet<&str> = BTreeSet::new();
        for v in &vrep.verdicts {
            if v.status == VerificationStatus::Pass {
                passed_ids.insert(v.req_id.as_str());
                passed_ids.insert(v.req_name.as_str());
            }
        }
        for e in &index.defs {
            let rdef = e.def;
            if !rdef.require_constraints.is_empty() {
                let req_id = rdef.short_name.as_deref().unwrap_or(rdef.name.as_str());
                if !passed_ids.contains(req_id) && !passed_ids.contains(rdef.name.as_str()) {
                    let label = format!("{req_id} ({})", e.display);
                    unverified_constrained_requirements.push(label.clone());
                    findings.push(AuditFinding {
                        rule: "unverified-constrained-requirement".to_string(),
                        severity: "error".to_string(),
                        element: label,
                        message: format!(
                            "constrained requirement `{req_id}` has no PASS verdict in verification report"
                        ),
                    });
                }
            }
        }
    }

    let mut hollow_requirements = Vec::new();
    for e in &index.defs {
        let rdef = e.def;
        let ev = crate::evidence::analyze_requirement(rdef);
        if ev.hollow_comparisons.is_empty() {
            continue;
        }
        let req_id = rdef.short_name.as_deref().unwrap_or(rdef.name.as_str());
        let label = format!("{req_id} ({})", e.display);
        hollow_requirements.push(label.clone());
        findings.push(AuditFinding {
            rule: "hollow-requirement".to_string(),
            severity: "warning".to_string(),
            element: label,
            message: format!(
                "constraint operands hold the same model value ({}): the measured value looks copied from the limit. Mark it `#[sysml::attr(..., evidence)]` without a default and let a verification case supply it",
                ev.hollow_comparisons.join("; ")
            ),
        });
    }

    // Owner decision (C3.0b): an `error` verdict (unresolved name, dimension mismatch, bad calc
    // call, parse failure) is a modelling bug: an error finding that fails `--strict`, a warning
    // otherwise. `fail` / `unknown` stay report-only: evaluating a requirement on its own
    // defaults is a self-consistency check, not verification evidence.
    let requirement_evaluations = evaluate_requirements(model);
    let mut evaluation_errors = 0usize;
    for e in &requirement_evaluations {
        for c in e
            .constraints
            .iter()
            .filter(|c| c.verdict == crate::expr_eval::Verdict::Error)
        {
            evaluation_errors += 1;
            findings.push(AuditFinding {
                rule: "requirement-evaluation-error".to_string(),
                severity: if strict { "error" } else { "warning" }.to_string(),
                element: e.requirement.clone(),
                message: format!(
                    "constraint `{}` cannot be evaluated: {}",
                    c.constraint,
                    c.reasons.join("; ")
                ),
            });
        }
    }

    let mut seen_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut duplicate_req_ids = false;
    for e in &index.defs {
        let Some(raw_id) = e.def.short_name.as_deref() else {
            continue;
        };
        let req_id = raw_id.trim();
        if req_id.is_empty() {
            continue;
        }
        if let Some(first) = seen_ids.get(req_id) {
            duplicate_req_ids = true;
            findings.push(AuditFinding {
                rule: "duplicate-requirement-id".to_string(),
                severity: "error".to_string(),
                element: format!("{req_id} ({})", e.display),
                message: format!(
                    "duplicate requirement id `{req_id}` across model (also declared on `{first}`)"
                ),
            });
        } else {
            seen_ids.insert(req_id.to_string(), e.display.clone());
        }
    }

    let total_requirements = index.defs.len();
    let satisfied_requirements = total_requirements.saturating_sub(orphan_requirements.len());
    let strict_ok = !strict || (val.warning_count == 0 && evaluation_errors == 0);
    let ok = val.valid
        && strict_ok
        && orphan_requirements.is_empty()
        && unverified_constrained_requirements.is_empty()
        && !duplicate_req_ids;

    let tbd_ledger = collect_tbd_ledger(model);
    let mut requirements = RequirementVerdictCounts::default();
    for e in &requirement_evaluations {
        match e.verdict {
            crate::expr_eval::Verdict::Pass => requirements.pass += 1,
            crate::expr_eval::Verdict::Fail => requirements.fail += 1,
            crate::expr_eval::Verdict::Unknown => requirements.unknown += 1,
            crate::expr_eval::Verdict::Error => requirements.error += 1,
        }
    }
    let verification_summary = VerificationSummary {
        open_tbds: tbd_ledger.len(),
        requirements,
    };

    let mut uncoupled_requirements = Vec::new();
    let mut prose_only_leaf_requirements = Vec::new();
    for e in &index.defs {
        let rdef = e.def;
        if rdef.is_abstract || !rdef.tbd.is_empty() {
            continue;
        }
        let req_id = rdef.short_name.as_deref().unwrap_or(rdef.name.as_str());
        let label = format!("{req_id} ({})", e.display);
        let is_satisfied = index.satisfied.contains(&e.qname);
        let br = crate::blast_radius::compute_blast_radius("", model, &e.qname);
        if is_satisfied && br.found && !br.design_coupled {
            uncoupled_requirements.push(label.clone());
        }
        let has_logic = rdef.doc.as_deref().unwrap_or("").contains("Logic:");
        if rdef.require_constraints.is_empty()
            && !has_logic
            && br.found
            && br.refined_by_downstream.is_empty()
        {
            prose_only_leaf_requirements.push(label);
        }
    }

    let lint_rep = crate::lint::lint_model("", model);
    let format_lint_el = |f: &crate::lint::LintFinding| -> String {
        if f.package.is_empty() {
            f.element.clone()
        } else {
            format!("{}::{}", f.package, f.element)
        }
    };
    let tautological_requirements: Vec<String> = lint_rep
        .findings
        .iter()
        .filter(|f| f.code == "tautological_requirement")
        .map(format_lint_el)
        .collect();
    let missing_safe_states: Vec<String> = lint_rep
        .findings
        .iter()
        .filter(|f| f.code == "missing_safe_state")
        .map(format_lint_el)
        .collect();

    let zero_requirements = index.defs.is_empty() && index.has_non_lib_part;
    let unverified_at_release = if verification.is_some() {
        unverified_constrained_requirements.clone()
    } else {
        index
            .defs
            .iter()
            .filter(|e| !e.def.require_constraints.is_empty())
            .map(|e| {
                let req_id = e.def.short_name.as_deref().unwrap_or(e.def.name.as_str());
                format!("{req_id} ({})", e.display)
            })
            .collect()
    };

    let prelim_overdue = overdue_at(&tbd_ledger, TbdPhase::Preliminary);
    let detailed_overdue = overdue_at(&tbd_ledger, TbdPhase::Detailed);

    let clears_preliminary = orphan_requirements.is_empty()
        && !duplicate_req_ids
        && prelim_overdue.is_empty()
        && uncoupled_requirements.is_empty()
        && prose_only_leaf_requirements.is_empty()
        && !zero_requirements;
    let clears_detailed = clears_preliminary
        && detailed_overdue.is_empty()
        && tautological_requirements.is_empty()
        && hollow_requirements.is_empty()
        && missing_safe_states.is_empty();
    let clears_release =
        clears_detailed && tbd_ledger.is_empty() && unverified_at_release.is_empty();

    let (achieved_phase, blockers_for_next_phase) = if !clears_preliminary {
        let mut blockers = Vec::new();
        if zero_requirements {
            blockers.push("model defines parts but zero requirements".to_string());
        }
        if !orphan_requirements.is_empty() {
            blockers.push(format!(
                "{} orphan requirement(s): {}",
                orphan_requirements.len(),
                orphan_requirements.join(", ")
            ));
        }
        if duplicate_req_ids {
            blockers.push("duplicate requirement ID(s) across model".to_string());
        }
        if !prelim_overdue.is_empty() {
            blockers.push(format!(
                "{} TBD(s) due by `preliminary`",
                prelim_overdue.len()
            ));
        }
        if !uncoupled_requirements.is_empty() {
            blockers.push(format!(
                "{} uncoupled requirement(s) (no bind/verify): {}",
                uncoupled_requirements.len(),
                uncoupled_requirements.join(", ")
            ));
        }
        if !prose_only_leaf_requirements.is_empty() {
            blockers.push(format!(
                "{} prose-only leaf requirement(s): {}",
                prose_only_leaf_requirements.len(),
                prose_only_leaf_requirements.join(", ")
            ));
        }
        (TbdPhase::Concept, blockers)
    } else if !clears_detailed {
        let mut blockers = Vec::new();
        if !detailed_overdue.is_empty() {
            blockers.push(format!(
                "{} TBD(s) due by `detailed`",
                detailed_overdue.len()
            ));
        }
        if !tautological_requirements.is_empty() {
            blockers.push(format!(
                "{} tautological requirement(s): {}",
                tautological_requirements.len(),
                tautological_requirements.join(", ")
            ));
        }
        if !hollow_requirements.is_empty() {
            blockers.push(format!(
                "{} hollow requirement(s): {}",
                hollow_requirements.len(),
                hollow_requirements.join(", ")
            ));
        }
        if !missing_safe_states.is_empty() {
            blockers.push(format!(
                "{} missing safe state(s): {}",
                missing_safe_states.len(),
                missing_safe_states.join(", ")
            ));
        }
        (TbdPhase::Preliminary, blockers)
    } else if !clears_release {
        let mut blockers = Vec::new();
        if !tbd_ledger.is_empty() {
            blockers.push(format!("{} open TBD(s) remain", tbd_ledger.len()));
        }
        if !unverified_at_release.is_empty() {
            blockers.push(format!(
                "{} unverified constrained requirement(s): {}",
                unverified_at_release.len(),
                unverified_at_release.join(", ")
            ));
        }
        (TbdPhase::Detailed, blockers)
    } else {
        (TbdPhase::Release, Vec::new())
    };

    let readiness = ReadinessSummary {
        achieved_phase,
        uncoupled_requirements,
        prose_only_leaf_requirements,
        tautological_requirements,
        missing_safe_states,
        unverified_at_release,
        zero_requirements,
        blockers_for_next_phase,
    };

    let mut report = AuditReport {
        ok,
        stdlib_loaded: val.stdlib_loaded,
        validation_ok: val.valid,
        validation_errors: val.error_count,
        validation_warnings: val.warning_count,
        total_requirements,
        satisfied_requirements,
        orphan_requirements,
        unverified_constrained_requirements,
        hollow_requirements,
        total_calcs,
        findings,
        tbd_count: tbd_ledger.len(),
        tbd_ledger,
        maturity: TbdPhase::Concept,
        overdue_tbds: Vec::new(),
        requirement_evaluations,
        verification: verification_summary,
        readiness,
    };
    apply_maturity(&mut report, TbdPhase::Concept, strict);
    report
}

/// A requirement definition, with its package-qualified name (`PkgA::MaxTempReq`).
struct ReqDefEntry<'a> {
    qname: String,
    pkg: String,
    def: &'a RequirementDef,
    /// The simple name, or the qualified name when the simple name is declared more than once.
    display: String,
}

/// A requirement usage (`requirement x : Req;`), resolved to a definition after collection.
struct ReqUsageEntry {
    qname: String,
    name: String,
    type_ref: String,
    scope: Scope,
}

/// The lexical scope a name is written in: enclosing packages (innermost first) and every
/// import of those packages.
#[derive(Clone, Default)]
struct Scope {
    pkg: String,
    names: Vec<String>,
    imports: Vec<Import>,
}

#[derive(Default)]
struct ReqIndex<'a> {
    defs: Vec<ReqDefEntry<'a>>,
    usages: Vec<ReqUsageEntry>,
    /// Raw `satisfy` references, each with the scope it is written in.
    satisfies: Vec<(String, Scope)>,
    total_calcs: usize,
    has_non_lib_part: bool,
    /// Qualified names of the definitions that some `satisfy` link resolves to.
    satisfied: BTreeSet<String>,
}

fn qualify(pkg: &str, name: &str) -> String {
    if pkg.is_empty() {
        name.to_string()
    } else {
        format!("{pkg}::{name}")
    }
}

/// Strips quotes and whitespace from each segment of a possibly qualified name.
fn normalize_ref(raw: &str) -> String {
    raw.trim()
        .split("::")
        .map(|s| s.trim().trim_matches('\''))
        .collect::<Vec<_>>()
        .join("::")
}

/// Collect every requirement definition and usage, and every `satisfy` reference, with its scope.
fn index_requirements(model: &Model) -> ReqIndex<'_> {
    let mut idx = ReqIndex::default();
    let root = Scope::default();
    for pkg in &model.packages {
        index_pkg(pkg, &root, false, &mut idx);
    }
    let satisfied = satisfied_defs(&idx);
    idx.satisfied = satisfied;

    let displays: Vec<String> = {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &idx.defs {
            *counts.entry(e.def.name.as_str()).or_default() += 1;
        }
        idx.defs
            .iter()
            .map(|e| {
                if counts[e.def.name.as_str()] == 1 {
                    e.def.name.clone()
                } else {
                    e.qname.clone()
                }
            })
            .collect()
    };
    for (e, display) in idx.defs.iter_mut().zip(displays) {
        e.display = display;
    }
    idx.defs.sort_by(|a, b| {
        (a.def.name.as_str(), a.qname.as_str()).cmp(&(b.def.name.as_str(), b.qname.as_str()))
    });
    idx
}

fn index_pkg<'a>(pkg: &'a Package, parent: &Scope, in_library: bool, idx: &mut ReqIndex<'a>) {
    let qpkg = qualify(&parent.pkg, &pkg.name);
    let mut names = vec![qpkg.clone()];
    names.extend(parent.names.iter().cloned());
    let mut imports = parent.imports.clone();
    imports.extend(pkg.imports.iter().cloned());
    let scope = Scope {
        pkg: qpkg,
        names,
        imports,
    };
    // Requirement *definitions* in a `library package` are reusable templates, not model
    // requirements: they are never orphans themselves (their usages are checked instead).
    let in_library = in_library || pkg.is_library;
    for member in &pkg.members {
        match member {
            PackageMember::Package(sub) => index_pkg(sub, &scope, in_library, idx),
            PackageMember::RequirementDef(r) => {
                if !in_library {
                    idx.defs.push(ReqDefEntry {
                        qname: qualify(&scope.pkg, &r.name),
                        pkg: scope.pkg.clone(),
                        def: r,
                        display: String::new(),
                    });
                }
            }
            PackageMember::CalcDef(_) => idx.total_calcs += 1,
            PackageMember::PartDef(p) => {
                if !in_library && !crate::emit_cli::is_sysml_std_package(pkg) {
                    idx.has_non_lib_part = true;
                }
                for s in &p.satisfies {
                    idx.satisfies
                        .push((normalize_ref(&s.requirement), scope.clone()));
                }
                for ru in &p.requirements {
                    index_req_usage(ru, &scope, idx);
                }
                for pu in &p.parts {
                    index_part_usage(pu, &scope, idx);
                }
            }
            PackageMember::PartUsage(pu) => index_part_usage(pu, &scope, idx),
            PackageMember::RequirementUsage(ru) => index_req_usage(ru, &scope, idx),
            PackageMember::Satisfy(s) => {
                idx.satisfies
                    .push((normalize_ref(&s.requirement), scope.clone()));
            }
            _ => {}
        }
    }
}

fn index_part_usage<'a>(pu: &'a PartUsage, scope: &Scope, idx: &mut ReqIndex<'a>) {
    for s in &pu.satisfies {
        idx.satisfies
            .push((normalize_ref(&s.requirement), scope.clone()));
    }
    for ru in &pu.requirements {
        index_req_usage(ru, scope, idx);
    }
    for sub in &pu.nested_parts {
        index_part_usage(sub, scope, idx);
    }
}

fn index_req_usage(ru: &RequirementUsage, scope: &Scope, idx: &mut ReqIndex<'_>) {
    if let Some(ty) = &ru.type_name {
        idx.usages.push(ReqUsageEntry {
            qname: qualify(&scope.pkg, &ru.name),
            name: ru.name.clone(),
            type_ref: normalize_ref(ty),
            scope: scope.clone(),
        });
    }
    for nested in &ru.nested_requirements {
        index_req_usage(nested, scope, idx);
    }
    for s in &ru.satisfies {
        idx.satisfies
            .push((normalize_ref(&s.requirement), scope.clone()));
    }
}

/// A named requirement-like entity, as seen by [`lookup`].
struct EntryKey<'a> {
    pkg: &'a str,
    qname: &'a str,
    simple: &'a str,
    short: Option<&'a str>,
}

fn def_key<'a>(e: &'a ReqDefEntry<'_>) -> EntryKey<'a> {
    EntryKey {
        pkg: &e.pkg,
        qname: &e.qname,
        simple: &e.def.name,
        short: e.def.short_name.as_deref(),
    }
}

fn usage_key(u: &ReqUsageEntry) -> EntryKey<'_> {
    EntryKey {
        pkg: &u.scope.pkg,
        qname: &u.qname,
        simple: &u.name,
        short: None,
    }
}

/// Resolve `raw`, written in `scope`, to indices into `items`.
///
/// A qualified reference matches by qualified name. An unqualified one is tried, in order, in
/// the enclosing packages (innermost first), then through the imports in scope, and finally
/// as a simple name that is unique model-wide. An ambiguous simple name resolves to nothing.
fn lookup<T>(
    items: &[T],
    key: impl Fn(&T) -> EntryKey<'_>,
    raw: &str,
    scope: &Scope,
) -> Vec<usize> {
    let keys: Vec<EntryKey<'_>> = items.iter().map(&key).collect();
    let select = |pred: &dyn Fn(&EntryKey<'_>) -> bool| -> Vec<usize> {
        keys.iter()
            .enumerate()
            .filter(|(_, k)| pred(k))
            .map(|(i, _)| i)
            .collect()
    };
    let named = |k: &EntryKey<'_>| k.simple == raw || k.short == Some(raw);
    if raw.contains("::") {
        let suffix = format!("::{raw}");
        return select(&|k| k.qname == raw || k.qname.ends_with(&suffix));
    }
    for p in &scope.names {
        let hits = select(&|k| k.pkg == p && named(k));
        if !hits.is_empty() {
            return hits;
        }
    }
    for imp in &scope.imports {
        let target = imp.target.trim_end_matches("::**").trim_end_matches("::*");
        let hits = match imp.wildcard {
            ImportWildcard::None => select(&|k| k.qname == target && named(k)),
            ImportWildcard::Star => select(&|k| k.pkg == target && named(k)),
            ImportWildcard::RecursiveStar => {
                let nested = format!("{target}::");
                select(&|k| (k.pkg == target || k.pkg.starts_with(&nested)) && named(k))
            }
        };
        if !hits.is_empty() {
            return hits;
        }
    }
    let hits = select(&|k| named(k));
    if hits.len() == 1 {
        hits
    } else {
        Vec::new()
    }
}

/// Qualified names of every definition that a `satisfy` link reaches. A reference to a
/// requirement usage reaches the definition its type names.
fn satisfied_defs(idx: &ReqIndex<'_>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (raw, scope) in &idx.satisfies {
        for i in lookup(&idx.defs, def_key, raw, scope) {
            out.insert(idx.defs[i].qname.clone());
        }
        for i in lookup(&idx.usages, usage_key, raw, scope) {
            let u = &idx.usages[i];
            for j in lookup(&idx.defs, def_key, &u.type_ref, &u.scope) {
                out.insert(idx.defs[j].qname.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expr_eval::Verdict;
    use sysml_ir::{AttributeUsage, PackageMember, PartDef, SatisfyStmt, TbdKind, TbdMark};

    /// A4: the audit reports what it could not verify, so a clean exit is not read as verified:
    /// one open TBD and one requirement whose constraint is unknown (unmeasured evidence).
    #[test]
    fn audit_summarizes_open_tbds_and_requirement_verdicts() {
        let mut limit_part = PartDef {
            name: "Limiter".into(),
            ..Default::default()
        };
        limit_part.tbd = vec![TbdMark::new(TbdKind::Element, "limit not yet chosen")];
        let model = Model::new(vec![Package {
            name: "Reqs".into(),
            members: vec![
                PackageMember::PartDef(limit_part),
                PackageMember::RequirementDef(RequirementDef {
                    name: "Unmeasured".into(),
                    short_name: Some("U-1".into()),
                    attributes: vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("draw", None, "W", true),
                    ],
                    require_constraints: vec!["draw <= limit".into()],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);
        let report = audit_model("summary", &model, None);
        assert_eq!(report.verification.open_tbds, 1);
        assert_eq!(report.verification.open_tbds, report.tbd_count);
        assert_eq!(
            report.verification.requirements,
            RequirementVerdictCounts {
                pass: 0,
                fail: 0,
                unknown: 1,
                error: 0,
            }
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["verification"]["open_tbds"], 1);
        assert_eq!(json["verification"]["requirements"]["unknown"], 1);
    }

    fn req_def(name: &str) -> PackageMember {
        PackageMember::RequirementDef(RequirementDef {
            name: name.into(),
            ..Default::default()
        })
    }

    fn part_satisfying(name: &str, requirement: &str) -> PackageMember {
        PackageMember::PartDef(PartDef {
            name: name.into(),
            satisfies: vec![SatisfyStmt {
                requirement: requirement.into(),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    /// A1: two `MaxTempReq` definitions in different packages are two requirements. A `satisfy`
    /// resolves to the package it sits in, so only PkgA's definition is satisfied.
    #[test]
    fn same_simple_name_in_two_packages_is_two_requirements() {
        let model = Model::new(vec![
            Package {
                name: "PkgA".into(),
                members: vec![req_def("MaxTempReq"), part_satisfying("SysA", "MaxTempReq")],
                ..Default::default()
            },
            Package {
                name: "PkgB".into(),
                members: vec![req_def("MaxTempReq")],
                ..Default::default()
            },
        ]);
        let report = audit_model("clash", &model, None);
        assert_eq!(report.total_requirements, 2);
        assert_eq!(report.satisfied_requirements, 1);
        assert_eq!(
            report.orphan_requirements,
            vec!["MaxTempReq (PkgB::MaxTempReq)".to_string()]
        );
    }

    /// A1: an unqualified `satisfy` reaches a definition through an import when the enclosing
    /// package does not declare the name.
    #[test]
    fn satisfy_resolves_through_import() {
        let mut consumer = Package {
            name: "PkgC".into(),
            members: vec![part_satisfying("SysC", "MaxTempReq")],
            ..Default::default()
        };
        consumer.imports.push(Import::private_star("PkgB"));
        let model = Model::new(vec![
            Package {
                name: "PkgA".into(),
                members: vec![req_def("MaxTempReq")],
                ..Default::default()
            },
            Package {
                name: "PkgB".into(),
                members: vec![req_def("MaxTempReq")],
                ..Default::default()
            },
            consumer,
        ]);
        let report = audit_model("imports", &model, None);
        assert_eq!(
            report.orphan_requirements,
            vec!["MaxTempReq (PkgA::MaxTempReq)".to_string()]
        );
    }

    fn attr(name: &str, value: Option<&str>, unit: &str, evidence: bool) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.into()),
            value: value.map(String::from),
            unit: Some(unit.into()),
            is_evidence: evidence,
            ..Default::default()
        }
    }

    fn req(name: &str, attributes: Vec<AttributeUsage>, constraint: &str) -> PackageMember {
        PackageMember::RequirementDef(RequirementDef {
            name: name.into(),
            short_name: Some(format!("{name}-ID")),
            attributes,
            require_constraints: vec![constraint.into()],
            ..Default::default()
        })
    }

    /// C2.1: requirement constraints are evaluated and reported per requirement, without
    /// changing the audit's pass/fail gating.
    #[test]
    fn audit_reports_requirement_evaluations_without_gating() {
        let model = Model::new(vec![Package {
            name: "Reqs".into(),
            members: vec![
                req(
                    "Fits",
                    vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("draw", Some("80.0"), "W", false),
                    ],
                    "draw <= limit",
                ),
                req(
                    "Exceeds",
                    vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("draw", Some("120.0"), "W", false),
                    ],
                    "draw <= limit",
                ),
                req(
                    "Unmeasured",
                    vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("draw", None, "W", true),
                    ],
                    "draw <= limit",
                ),
                req(
                    "Mismatched",
                    vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("time", Some("2.0"), "s", false),
                    ],
                    "time <= limit",
                ),
            ],
            ..Default::default()
        }]);
        let evals = evaluate_requirements(&model);
        let verdict = |n: &str| {
            evals
                .iter()
                .find(|e| e.requirement == format!("{n}-ID ({n})"))
                .map(|e| e.verdict)
        };
        assert_eq!(verdict("Fits"), Some(Verdict::Pass));
        assert_eq!(verdict("Exceeds"), Some(Verdict::Fail));
        assert_eq!(verdict("Unmeasured"), Some(Verdict::Unknown));
        assert_eq!(verdict("Mismatched"), Some(Verdict::Error));
        let unmeasured = evals
            .iter()
            .find(|e| e.requirement.contains("Unmeasured"))
            .unwrap();
        assert!(unmeasured.constraints[0].reasons[0].contains("evidence"));

        let report = audit_model("reqs", &model, None);
        assert_eq!(report.requirement_evaluations, evals);
        // Gating unchanged: the failing requirement is reported, not (yet) an audit error.
        // (The only findings on it are the orphan check's: none of these has a `satisfy`.)
        assert!(!report
            .findings
            .iter()
            .any(|f| f.element.contains("Exceeds") && f.rule != "orphan-requirement"));
    }

    #[test]
    fn duplicate_requirement_id_across_packages_fails_audit() {
        let req_with_id = |name: &str, id: &str| {
            PackageMember::RequirementDef(RequirementDef {
                name: name.into(),
                short_name: Some(id.into()),
                ..Default::default()
            })
        };
        let model = Model::new(vec![
            Package {
                name: "PkgA".into(),
                members: vec![
                    req_with_id("ReqOne", "REQ-DUP"),
                    part_satisfying("PartA", "PkgA::ReqOne"),
                ],
                ..Default::default()
            },
            Package {
                name: "PkgB".into(),
                members: vec![
                    req_with_id("ReqTwo", "REQ-DUP"),
                    part_satisfying("PartB", "PkgB::ReqTwo"),
                ],
                ..Default::default()
            },
        ]);

        let report = audit_model("dup_req_id", &model, None);
        assert!(report.orphan_requirements.is_empty(), "{report:#?}");
        assert!(!report.ok, "duplicate requirement id should fail audit");
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "duplicate-requirement-id" && f.severity == "error"),
            "{:#?}",
            report.findings
        );
    }

    #[test]
    fn maturity_readiness_gates_progress_from_concept_to_release() {
        use sysml_ir::{
            RequirementBinding, SafetyGoalMeta, StateDef, StateUsage, VerificationVerdict,
        };

        // 1. Model with paper_satisfy + prose-only leaf requirement:
        //    passes Concept (`achieved_phase == Concept`, `ok == true`),
        //    fails Preliminary (`strict: true`) with `uncoupled-requirement` and `prose-only-requirement`.
        let concept_model = Model::new(vec![Package {
            name: "ConceptPkg".into(),
            imports: vec![
                Import::private_star("ScalarValues"),
                Import::private_star("SI"),
            ],
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    name: "PaperReq".into(),
                    short_name: Some("REQ-1".into()),
                    attributes: vec![
                        attr("limit", Some("100.0"), "W", false),
                        attr("draw", None, "W", true),
                    ],
                    require_constraints: vec!["draw <= limit".into()],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    name: "ProseReq".into(),
                    short_name: Some("REQ-2".into()),
                    doc: Some("Must be painted blue.".into()),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Unit".into(),
                    satisfies: vec![
                        SatisfyStmt {
                            requirement: "PaperReq".into(),
                            is_typed: true,
                            ..Default::default()
                        },
                        SatisfyStmt {
                            requirement: "ProseReq".into(),
                            is_typed: true,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);

        let mut concept_rep = audit_model("concept_only", &concept_model, None);
        assert!(concept_rep.ok, "{:#?}", concept_rep.findings);
        assert_eq!(concept_rep.readiness.achieved_phase, TbdPhase::Concept);
        assert!(
            concept_rep
                .readiness
                .uncoupled_requirements
                .contains(&"REQ-1 (PaperReq)".to_string()),
            "{:?}",
            concept_rep.readiness.uncoupled_requirements
        );
        assert!(
            concept_rep
                .readiness
                .prose_only_leaf_requirements
                .contains(&"REQ-2 (ProseReq)".to_string()),
            "{:?}",
            concept_rep.readiness.prose_only_leaf_requirements
        );

        apply_maturity(&mut concept_rep, TbdPhase::Preliminary, true);
        assert!(!concept_rep.ok);
        assert!(
            concept_rep
                .findings
                .iter()
                .any(|f| f.rule == "uncoupled-requirement" && f.severity == "error"),
            "{:#?}",
            concept_rep.findings
        );
        assert!(
            concept_rep
                .findings
                .iter()
                .any(|f| f.rule == "prose-only-requirement" && f.severity == "error"),
            "{:#?}",
            concept_rep.findings
        );

        // 2. Model with bind(...) + require_constraint + evidence + matching safe_state:
        //    clears Preliminary and Detailed (`achieved_phase == Detailed`),
        //    fails Release (`strict: true`) without verification report (`unverified-release-requirement`),
        //    and passes Release (`achieved_phase == Release`, `ok == true`) once a passing VerificationReport is supplied.
        let detailed_model = Model::new(vec![Package {
            name: "DetailedPkg".into(),
            imports: vec![
                Import::private_star("ScalarValues"),
                Import::private_star("SI"),
            ],
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    name: "TempSafetyReq".into(),
                    short_name: Some("SG-1".into()),
                    safety_goal: Some(SafetyGoalMeta {
                        asil: "B".into(),
                        safe_state: "SafeStop".into(),
                        ftti_ms: Some(50),
                    }),
                    attributes: vec![
                        attr("max_temp", Some("350.0"), "K", false),
                        attr("measured_temp", None, "K", true),
                    ],
                    require_constraints: vec!["measured_temp <= max_temp".into()],
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "ControllerState".into(),
                    subject_type: Some("Controller".into()),
                    initial_state: Some("Normal".into()),
                    states: vec![
                        StateUsage {
                            name: "Normal".into(),
                            ..Default::default()
                        },
                        StateUsage {
                            name: "SafeStop".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Controller".into(),
                    attributes: vec![attr("temp", Some("310.0"), "K", false)],
                    satisfies: vec![SatisfyStmt {
                        requirement: "TempSafetyReq".into(),
                        is_typed: true,
                        bindings: vec![RequirementBinding {
                            attribute: "measured_temp".into(),
                            value: Some("temp".into()),
                            total: None,
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);

        let mut detailed_rep = audit_model("detailed_ready", &detailed_model, None);
        assert!(detailed_rep.ok, "{:#?}", detailed_rep.findings);
        assert_eq!(detailed_rep.readiness.achieved_phase, TbdPhase::Detailed);
        assert!(detailed_rep.readiness.uncoupled_requirements.is_empty());
        assert!(detailed_rep
            .readiness
            .prose_only_leaf_requirements
            .is_empty());
        assert!(detailed_rep.readiness.tautological_requirements.is_empty());
        assert!(detailed_rep.readiness.missing_safe_states.is_empty());
        assert_eq!(
            detailed_rep.readiness.unverified_at_release,
            vec!["SG-1 (TempSafetyReq)".to_string()]
        );

        apply_maturity(&mut detailed_rep, TbdPhase::Preliminary, true);
        assert!(detailed_rep.ok, "{:#?}", detailed_rep.findings);

        apply_maturity(&mut detailed_rep, TbdPhase::Detailed, true);
        assert!(detailed_rep.ok, "{:#?}", detailed_rep.findings);

        apply_maturity(&mut detailed_rep, TbdPhase::Release, true);
        assert!(!detailed_rep.ok);
        assert!(
            detailed_rep
                .findings
                .iter()
                .any(|f| f.rule == "unverified-release-requirement" && f.severity == "error"),
            "{:#?}",
            detailed_rep.findings
        );

        let vrep = VerificationReport::from_verdicts(
            "release_ready",
            vec![VerificationVerdict {
                req_id: "SG-1".into(),
                req_name: "TempSafetyReq".into(),
                status: VerificationStatus::Pass,
                scenario: "thermal_bench".into(),
                satisfied_by: "Controller".into(),
                evidence: serde_json::json!({ "measured_temp": 310.0 }),
                message: "ok".into(),
            }],
        );
        let mut release_rep = audit_model("release_ready", &detailed_model, Some(&vrep));
        assert_eq!(release_rep.readiness.achieved_phase, TbdPhase::Release);
        assert!(release_rep.readiness.blockers_for_next_phase.is_empty());
        apply_maturity(&mut release_rep, TbdPhase::Release, true);
        assert!(release_rep.ok, "{:#?}", release_rep.findings);
    }

    #[test]
    fn zero_requirements_model_fails_preliminary_strict() {
        let model = Model::new(vec![Package {
            name: "PartsOnly".into(),
            members: vec![PackageMember::PartDef(PartDef {
                name: "Pump".into(),
                ..Default::default()
            })],
            ..Default::default()
        }]);

        let mut report = audit_model("parts_only", &model, None);
        assert!(report.ok, "{:#?}", report.findings);
        assert!(report.readiness.zero_requirements);
        assert_eq!(report.readiness.achieved_phase, TbdPhase::Concept);

        apply_maturity(&mut report, TbdPhase::Preliminary, true);
        assert!(!report.ok);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == "no-requirements" && f.severity == "error"),
            "{:#?}",
            report.findings
        );
    }
}
