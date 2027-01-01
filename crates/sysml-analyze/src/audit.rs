//! Traceability completeness and semantic validation audit (`rsysdsl audit`).
//!
//! Enforces that a Rust-authored SysML v2 model has:
//! 1. Zero Open-MBEE `sysml-toolkit` syntax, body-context, or semantic errors
//!    (and optionally zero warnings against the OMG Standard Library in `--strict` mode).
//! 2. Zero orphan `requirement def`s (every declared requirement must be satisfied
//!    by at least one part or specification `satisfy` link).
//! 3. Full verification coverage (when a `VerificationReport` is supplied, every
//!    constrained `requirement def` must have a recorded PASS verdict linked by ID).

use crate::blast_radius::Coupling;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use sysml_ir::{
    Model, Package, PackageMember, RequirementDef, Severity, TbdPhase, Verdict, VerificationReport,
};

use crate::tbd::overdue_at;
use sysml_ir::tbd::{collect_tbd_ledger, TbdEntry};

use crate::validate::{discover_omg_stdlib, validate_sysml_units_with_lib};
use sysml_emit::emit_model;

use crate::finding::gate_severity;
pub use crate::finding::AuditFinding;
use crate::requirement_checks;

mod readiness;
pub use crate::requirement_checks::RequirementEvaluation;
use readiness::{readiness, Gaps};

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
    pub hollow_requirements: Vec<String>,
    pub total_calcs: usize,
    pub findings: Vec<AuditFinding>,
    /// Number of TBD markers (escape hatches) in the model.
    pub tbd_count: usize,
    /// Every TBD marker: element, kind (unit|value|element|channel|custom_unit), reason,
    /// owner, resolve_by.
    pub tbd_ledger: Vec<TbdEntry>,
    /// Design maturity the model is audited at (`--maturity`, default `concept`).
    pub maturity: TbdPhase,
    /// TBDs due at or before `maturity` (`resolve_by <= maturity`); fail the audit in `--strict`.
    pub overdue_tbds: Vec<TbdEntry>,
    /// C2.1: every requirement with `require constraint`s, evaluated by the IR expression
    /// evaluator (`expr_eval`) on the requirement's own attribute values: `pass` / `fail` when
    /// every operand has a value, `unknown` (with reasons) when an operand is a TBD, unmeasured
    /// evidence or has no value, `error` for a dimension mismatch, unresolved reference or
    /// parse failure. Owner decision (C3.0b): an `error` verdict is a `requirement-evaluation-error`
    /// finding that fails the audit under `--strict` (a warning otherwise); `fail` and `unknown`
    /// never fail the audit; a `fail` is a `requirement-fails` warning. What a design supplies is
    /// judged apart from this, and a design that does not meet its requirement fails `--strict`.
    pub requirement_evaluations: Vec<RequirementEvaluation>,
    /// What the audit could not verify: open TBDs and the requirement evaluation counts. A
    /// passing audit can still have these, so they are summarized to keep a clean exit from being
    /// read as verified.
    pub verification: VerificationSummary,
    /// Maturity-gated implementation readiness summary.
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

/// Evaluate every requirement definition's `require constraint`s on its own values.
pub fn evaluate_requirements(model: &Model) -> Vec<RequirementEvaluation> {
    sysml_ir::scope::analyze(model, evaluate_all)
}

fn evaluate_all(model: &Model) -> Vec<RequirementEvaluation> {
    use crate::expr_eval::{
        combine, evaluate_constraint, ConstraintOutcome, Evaluator, PartScope, RequirementScope,
    };
    let index = index_requirements(model);
    let parts = crate::roles::RoleIndex::new(model);
    let ev = Evaluator::new(model);
    index
        .defs
        .iter()
        .filter(|e| !e.def.require_constraints.is_empty())
        .map(|e| {
            let r = e.def;
            // What it says of its subject holds for every part of that kind.
            let subject = r.subject.as_ref().and_then(|s| parts.get(&s.type_name));
            let about = subject.filter(|def| !def.is_abstract && !r.reads_of_subject().is_empty());
            let subject = subject.map(|def| PartScope::new(&parts, def));
            let scope = RequirementScope::new(model, r).about(subject);
            let scope = scope.with_actors(&parts, r);
            let is_false = |a: &&sysml_ir::Formula| {
                ev.value_of(a, &scope)
                    .is_ok_and(|v| v.truth() == Some(false))
            };
            let unmet = r.assume_constraints.iter().find(is_false);
            let constraints: Vec<_> = r
                .require_constraints
                .iter()
                .map(|c| match unmet {
                    Some(a) => ConstraintOutcome {
                        constraint: c.to_string(),
                        verdict: Verdict::Pass,
                        reasons: vec![format!("not applicable: assume `{a}` is false")],
                    },
                    None => evaluate_constraint(&ev, c, &scope),
                })
                .collect();
            let id = requirement_id(r);
            RequirementEvaluation {
                requirement: format!("{id} ({})", e.def.name),
                about: about.map(|def| def.name.clone()),
                verdict: combine(&constraints),
                constraints,
            }
        })
        .collect()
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
    let severity = gate_severity(strict);
    let mut gate_failed = !report.overdue_tbds.is_empty();

    for e in &report.overdue_tbds {
        report.findings.push(AuditFinding {
            rule: "tbd-overdue".to_string(),
            severity,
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
                severity,
                element: el.clone(),
                message: "requirement has `satisfy` only (paper link, blast radius = 0); add `bind(...)` design bindings on `#[sysml::satisfy]` or link a `#[sysml::verification]` case with `#[sysml::verify]`".to_string(),
            });
        }
        for el in &report.readiness.prose_only_leaf_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "prose-only-requirement".to_string(),
                severity,
                element: el.clone(),
                message: "leaf requirement has no `require_constraint`, no `Logic:` line, and no `#[sysml::tbd]`; add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic(\"...\")]`, refine with child requirements, or mark `#[sysml::tbd]`".to_string(),
            });
        }
        if report.readiness.zero_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "no-requirements".to_string(),
                severity,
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
                severity,
                element: el.clone(),
                message: "constrained requirement attributes are all static literal defaults (0 `evidence`, 0 `bind`); mark measured attributes `#[sysml::attr(..., evidence)]` without a default or bind via `#[sysml::satisfy(..., bind(...))]`".to_string(),
            });
        }
        for el in &report.hollow_requirements {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "hollow-requirement-strict".to_string(),
                severity,
                element: el.clone(),
                message: "hollow requirement comparison (measured value copied from limit) fails detailed maturity gate; mark measured attribute `#[sysml::attr(..., evidence)]` without a default".to_string(),
            });
        }
        for el in &report.readiness.missing_safe_states {
            gate_failed = true;
            report.findings.push(AuditFinding {
                rule: "missing-safe-state".to_string(),
                severity,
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
                severity,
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
    let report = sysml_ir::scope::analyze(model, |model| {
        audit_report(model, verification, val, strict)
    });
    sysml_ir::codes::assert_registered(report.findings.iter().map(|f| f.rule.as_str()));
    report
}

fn audit_report(
    model: &Model,
    verification: Option<&VerificationReport>,
    val: crate::validate::ValidationReport,
    strict: bool,
) -> AuditReport {
    let index = index_requirements(model);
    let mut findings = syntax_findings(&val, strict);
    let orphans = orphans(&index, &mut findings);
    let unverified = match verification {
        Some(report) => unverified(&index, report, &mut findings),
        None => Vec::new(),
    };
    let hollow = hollow(&index, &mut findings);
    let (requirement_evaluations, of_requirements) = sysml_ir::scope::analyze(model, |model| {
        let evaluations = evaluate_all(model);
        let findings = requirement_checks::findings(model, &evaluations, strict);
        (evaluations, findings)
    });
    let requirements_ok = !of_requirements.iter().any(AuditFinding::is_error);
    findings.extend(of_requirements);
    let has_twice = repeated_ids(&index, &mut findings);
    let ok = val.valid
        && (!strict || val.warning_count == 0)
        && requirements_ok
        && orphans.is_empty()
        && unverified.is_empty()
        && !has_twice;

    let tbd_ledger = collect_tbd_ledger(model);
    let gaps = Gaps {
        orphans: &orphans,
        hollow: &hollow,
        has_twice,
        tbd_ledger: &tbd_ledger,
    };
    let unverified_at_release = match verification {
        Some(_) => unverified.clone(),
        None => constrained(&index).map(label).collect(),
    };
    let readiness = readiness(model, &index, &gaps, unverified_at_release);
    let mut report = AuditReport {
        ok,
        stdlib_loaded: val.stdlib_loaded,
        validation_ok: val.valid,
        validation_errors: val.error_count,
        validation_warnings: val.warning_count,
        total_requirements: index.defs.len(),
        satisfied_requirements: index.defs.len().saturating_sub(orphans.len()),
        orphan_requirements: orphans,
        unverified_constrained_requirements: unverified,
        hollow_requirements: hollow,
        total_calcs: index.total_calcs,
        findings,
        verification: VerificationSummary {
            open_tbds: tbd_ledger.len(),
            requirements: RequirementVerdictCounts::of(&requirement_evaluations),
        },
        requirement_evaluations,
        tbd_count: tbd_ledger.len(),
        tbd_ledger,
        maturity: TbdPhase::Concept,
        overdue_tbds: Vec::new(),
        readiness,
    };
    apply_maturity(&mut report, TbdPhase::Concept, strict);
    report
}
/// How far `model` is, without a look at its text.
pub fn readiness_of(model: &Model) -> ReadinessSummary {
    sysml_ir::scope::analyze(model, |model| {
        let index = index_requirements(model);
        let mut findings = Vec::new();
        let gaps = Gaps {
            orphans: &orphans(&index, &mut findings),
            hollow: &hollow(&index, &mut findings),
            has_twice: repeated_ids(&index, &mut findings),
            tbd_ledger: &collect_tbd_ledger(model),
        };
        readiness(
            model,
            &index,
            &gaps,
            constrained(&index).map(label).collect(),
        )
    })
}

/// `REQ-1 (MaxMass)`
fn label(e: &ReqDefEntry<'_>) -> String {
    format!("{} ({})", requirement_id(e.def), e.def.name)
}

/// The requirements that have a constraint to check.
fn constrained<'i, 'a>(
    index: &'i ReqIndex<'a>,
) -> impl Iterator<Item = &'i ReqDefEntry<'a>> + use<'i, 'a> {
    let defs = index.defs.iter();
    defs.filter(|e| !e.def.require_constraints.is_empty())
}

fn finding(rule: &str, severity: Severity, element: String, message: String) -> AuditFinding {
    AuditFinding {
        rule: rule.to_string(),
        severity,
        element,
        message,
    }
}

/// What the validator says about the text.
fn syntax_findings(val: &crate::validate::ValidationReport, strict: bool) -> Vec<AuditFinding> {
    let of_unit = |unit: &str, line, column| format!("{unit}:{line}:{column}");
    let mut out = Vec::new();
    let errors = val.syntax_errors.iter().chain(&val.context_errors);
    for e in errors.chain(&val.model_errors).filter(|_| !val.valid) {
        out.push(finding(
            &format!("openmbee:{}", e.stage),
            Severity::Error,
            of_unit(&e.unit, e.line, e.column),
            e.message.clone(),
        ));
    }
    let kind = if strict { "strict-warning" } else { "warning" };
    for w in &val.warnings {
        out.push(finding(
            &format!("openmbee:{kind}:{}", w.stage),
            gate_severity(strict),
            of_unit(&w.unit, w.line, w.column),
            w.message.clone(),
        ));
    }
    out
}

/// The requirements that nothing satisfies.
fn orphans(index: &ReqIndex<'_>, findings: &mut Vec<AuditFinding>) -> Vec<String> {
    let defs = index.defs.iter();
    let orphans = defs.filter(|e| !index.coupling(e).is_satisfied);
    let report = |e: &ReqDefEntry<'_>| {
        let name = &e.def.name;
        let (rule, message) = match index.coupling(e).is_denied {
            true => (
                "requirement-not-satisfied",
                format!("nothing satisfies `{name}`, and the design says so: `not satisfy`"),
            ),
            false => (
                "orphan-requirement",
                format!("requirement `{name}` has no `satisfy` link in any part or specification"),
            ),
        };
        findings.push(finding(rule, Severity::Error, label(e), message));
        label(e)
    };
    orphans.map(report).collect()
}

/// The requirements with a constraint that did not pass in `report`.
fn unverified(
    index: &ReqIndex<'_>,
    report: &VerificationReport,
    findings: &mut Vec<AuditFinding>,
) -> Vec<String> {
    let passed = report.verdicts.iter().filter(|v| v.status == Verdict::Pass);
    let passed: BTreeSet<&str> = passed
        .flat_map(|v| [v.req_id.as_str(), v.req_name.as_str()])
        .collect();
    let mut out = Vec::new();
    for e in constrained(index) {
        let id = requirement_id(e.def);
        if passed.contains(id) || passed.contains(e.def.name.as_str()) {
            continue;
        }
        let message =
            format!("constrained requirement `{id}` has no PASS verdict in verification report");
        let rule = "unverified-constrained-requirement";
        findings.push(finding(rule, Severity::Error, label(e), message));
        out.push(label(e));
    }
    out
}

/// The requirements that compare a value with itself.
fn hollow(index: &ReqIndex<'_>, findings: &mut Vec<AuditFinding>) -> Vec<String> {
    let mut out = Vec::new();
    for e in &index.defs {
        let same = crate::evidence::analyze_requirement(e.def).hollow_comparisons;
        if same.is_empty() {
            continue;
        }
        let message = format!(
            "constraint operands hold the same model value ({}): the measured value looks copied from the limit. Mark it `#[sysml::attr(..., evidence)]` without a default and let a verification case supply it",
            same.join("; ")
        );
        let rule = "hollow-requirement";
        findings.push(finding(rule, Severity::Warning, label(e), message));
        out.push(label(e));
    }
    out
}

/// Reports each id that a second requirement has too. Returns whether there is one.
fn repeated_ids(index: &ReqIndex<'_>, findings: &mut Vec<AuditFinding>) -> bool {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    let mut has_twice = false;
    for e in &index.defs {
        let id = e.def.short_name.as_deref().unwrap_or_default().trim();
        if id.is_empty() {
            continue;
        }
        let Some(first) = seen.get(id) else {
            seen.insert(id, &e.def.name);
            continue;
        };
        has_twice = true;
        let message =
            format!("duplicate requirement id `{id}` across model (also declared on `{first}`)");
        let element = format!("{id} ({})", e.def.name);
        let rule = "duplicate-requirement-id";
        findings.push(finding(rule, Severity::Error, element, message));
    }
    has_twice
}

impl RequirementVerdictCounts {
    fn of(evaluations: &[RequirementEvaluation]) -> Self {
        let mut out = Self::default();
        for e in evaluations {
            *match e.verdict {
                Verdict::Pass => &mut out.pass,
                Verdict::Fail => &mut out.fail,
                Verdict::Unknown | Verdict::NotApplicable => &mut out.unknown,
                Verdict::Error => &mut out.error,
            } += 1;
        }
        out
    }
}

/// A requirement definition, with its package-qualified name (`PkgA::MaxTempReq`).
struct ReqDefEntry<'a> {
    qname: String,
    def: &'a RequirementDef,
}

#[derive(Default)]
struct ReqIndex<'a> {
    defs: Vec<ReqDefEntry<'a>>,
    total_calcs: usize,
    has_non_lib_part: bool,
    /// What is known of a requirement, by its qualified name.
    couplings: BTreeMap<String, Coupling>,
}

impl ReqIndex<'_> {
    fn coupling(&self, e: &ReqDefEntry<'_>) -> Coupling {
        self.couplings.get(&e.qname).copied().unwrap_or_default()
    }
}

/// The short name that a report starts with, or else the name.
fn requirement_id(r: &RequirementDef) -> &str {
    let name = sysml_ir::names::written(&r.name);
    r.short_name.as_deref().unwrap_or(name)
}

/// The requirements of `model`, whose names are unique.
fn index_requirements(model: &Model) -> ReqIndex<'_> {
    let mut idx = ReqIndex {
        couplings: crate::blast_radius::couplings(model),
        ..Default::default()
    };
    for pkg in &model.packages {
        index_pkg(pkg, "", false, &mut idx);
    }
    let by_name = |a: &ReqDefEntry<'_>, b: &ReqDefEntry<'_>| a.def.name.cmp(&b.def.name);
    idx.defs.sort_by(by_name);
    idx
}

/// The definitions of a library are there to be used, so nothing of the model is missing when one
/// is not.
fn index_pkg<'a>(pkg: &'a Package, parent: &str, in_library: bool, idx: &mut ReqIndex<'a>) {
    let path = match parent {
        "" => pkg.name.clone(),
        _ => format!("{parent}::{}", pkg.name),
    };
    let in_library = in_library || pkg.is_library;
    for member in &pkg.members {
        match member {
            PackageMember::Package(sub) => index_pkg(sub, &path, in_library, idx),
            PackageMember::RequirementDef(def) if !in_library => idx.defs.push(ReqDefEntry {
                qname: format!("{path}::{}", def.name),
                def,
            }),
            PackageMember::CalcDef(_) => idx.total_calcs += 1,
            PackageMember::PartDef(_) if !in_library && !sysml_ir::is_sysml_std_package(pkg) => {
                idx.has_non_lib_part = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{AttributeUsage, Import, PackageMember, PartDef, SatisfyStmt, TbdKind, TbdMark};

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
            value: value.map(sysml_ir::Formula::from),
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
        // The failing requirement is a warning, not an error: the only error on it is the orphan
        // check's, because none of these has a `satisfy`.
        let on_it = report.findings.iter();
        let on_it: Vec<_> = on_it
            .filter(|f| f.element.contains("Exceeds"))
            .map(|f| (f.rule.as_str(), f.severity))
            .collect();
        assert_eq!(
            on_it,
            [
                ("orphan-requirement", Severity::Error),
                ("requirement-fails", Severity::Warning)
            ]
        );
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
                .any(|f| f.rule == "duplicate-requirement-id" && f.severity == Severity::Error),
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
                .any(|f| f.rule == "uncoupled-requirement" && f.severity == Severity::Error),
            "{:#?}",
            concept_rep.findings
        );
        assert!(
            concept_rep
                .findings
                .iter()
                .any(|f| f.rule == "prose-only-requirement" && f.severity == Severity::Error),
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
            detailed_rep.findings.iter().any(
                |f| f.rule == "unverified-release-requirement" && f.severity == Severity::Error
            ),
            "{:#?}",
            detailed_rep.findings
        );

        let vrep = VerificationReport::from_verdicts(
            "release_ready",
            vec![VerificationVerdict {
                req_id: "SG-1".into(),
                req_name: "TempSafetyReq".into(),
                status: Verdict::Pass,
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
                .any(|f| f.rule == "no-requirements" && f.severity == Severity::Error),
            "{:#?}",
            report.findings
        );
    }
}
