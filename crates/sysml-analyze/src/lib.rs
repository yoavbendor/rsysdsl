//! What a model says about itself: its values, its limits, its requirements and what is missing.
//!
//! | Question | Modules |
//! | --- | --- |
//! | What is the value of this? | [`expr_eval`], [`roles`] |
//! | Is the text valid SysML? | [`validate`] |
//! | Is the model complete and consistent? | [`audit`], [`lint`], [`trace`], [`tbd`], [`safety_report`], [`review`], [`sw_rules`], [`ir_validate`] |
//! | Does the design fit its limits, and what if not? | [`budget`], [`design_space`], [`trade_study`], [`refute`] |
//! | What depends on this requirement? | [`blast_radius`], [`codependence`], [`reconcile`] |
//! | How is the model layered? | [`product_line`], [`product_rules`], [`layer_proposal`], [`refactor`] |

pub mod advice;
pub mod audit;
pub mod blast_radius;
pub mod budget;
pub mod codependence;
pub mod design_space;
pub mod evidence;
pub mod expr_eval;
mod finding;
pub mod freeze;
pub mod ir_behavior;
pub mod ir_validate;
pub mod layer_proposal;
pub mod lint;
mod logic_lines;
pub mod model_checks;
mod numbers;
pub mod product_line;
pub mod product_rules;
pub mod reconcile;
pub mod refactor;
pub mod refute;
mod requirement_checks;
pub mod review;
pub mod roles;
pub mod safety_report;
mod satisfied_parts;
pub mod sw_rules;
pub mod tbd;
#[cfg(test)]
mod test_model;
pub mod trace;
pub mod trade_study;
mod unsaid;
pub mod validate;

pub use audit::{
    apply_maturity, audit_model, audit_model_with_lib, audit_model_with_stdlib,
    audit_units_with_lib, evaluate_requirements, readiness_of, AuditFinding, AuditReport,
    ReadinessSummary, RequirementEvaluation, RequirementVerdictCounts, VerificationSummary,
};
pub use blast_radius::{
    compute_blast_radius, render_blast_radius_markdown, BlastRadiusReport, BoundTarget,
    BudgetBinding, ConnectedNeighbor,
};
pub use budget::{
    analyze_budgets, render_budget_markdown, BudgetLimits, BudgetReport, DomainRollup, HotSpot,
    RollupMode, TimingBudget, UntrackedAttr,
};
pub use codependence::{
    compute_codependence, render_codependence_markdown, CodependenceReport,
    RequirementPairCoupling, TensionDriver,
};
pub use design_space::{RangeSpec, SpaceOptions, TotalLimits};
pub use finding::LintFinding;
pub use freeze::{check_frozen_packages, no_such_package};
pub use ir_behavior::{check_ir_behavior, is_port_kind};
pub use ir_validate::{validate_model_ir, IrDiagnostic, IrValidationReport};
pub use lint::{lint_model, render_lint_markdown, LintReport, LintSummary};
pub use product_line::product_matrix;
pub use reconcile::{
    reconcile_model_with_min_coverage, render_reconcile_markdown, KgConflict, KgEntity, KgExport,
    ReconcileFinding, ReconcileReport, ReconcileSummary, DEFAULT_MIN_ENTITY_COVERAGE_PCT,
};
pub use refactor::{
    classify_model, elevate_model, render_elevate_markdown, slice_model_report,
    AspectClassification, ElevateProposal, ElevateReport, ModelAspect,
};
pub use refute::{
    refute_requirements, refute_with, render_refute_markdown, ActiveConstraint,
    FeasibilityBoundary, RefuteLimits, RefuteOptions, RefuteReport, RelaxationSuggestion,
};
pub use review::{
    render_review_markdown, review_model, review_units, PackageAtlasRow, ReviewFinding,
    ReviewOptions, ReviewReport, ReviewSummary, ReviewVerdict,
};
pub use safety_report::{
    build_safety_report, render_safety_report_markdown, AsilDecompositionSummary, FaultCutSet,
    FmeaSummary, SafetyGoalSummary, SafetyReport,
};
pub use sw_rules::{check_software_rules, SOFTWARE_PACKAGE};
pub use sysml_ir::products::product_slice;
pub use sysml_ir::tbd::{collect_tbd_ledger, TbdEntry};
pub use sysml_ir::{Severity, Verdict};
pub use tbd::{
    check_tbd_ratchet, count_by_kind, overdue_at, render_tbd_markdown, tbd_ledger_report,
    TbdLedger, TbdRatchet,
};
pub use trace::{
    build_trace_matrix, render_trace_matrix_csv, render_trace_matrix_markdown, TraceMatrix,
    TraceMatrixSummary, TraceRow,
};
pub use trade_study::{
    render_trade_study_markdown, render_what_if_markdown, run_trade_study_with, run_what_if_with,
    Margin, SensitivityDriver, TradeOptions, TradePoint, TradeStudyReport, UnevaluatedConstraint,
    WhatIfReport,
};
pub use unsaid::UnsaidAmount;
pub use validate::{
    discover_omg_stdlib, validate_sysml_source, validate_sysml_source_with_stdlib,
    validate_sysml_units, validate_sysml_units_with_lib, ValidationDiagnostic, ValidationReport,
};
