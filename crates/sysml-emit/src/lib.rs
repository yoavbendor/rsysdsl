//! Deterministic SysML v2 textual emitter, Open-MBEE normative validator,
//! traceability audit, and ASPICE bidirectional traceability matrix generator.

#[cfg(feature = "validate")]
pub mod audit;
mod behavior;
pub mod blast_radius;
pub mod budget;
pub mod codependence;
pub mod design_space;
pub mod emit;
pub mod emit_cli;
pub mod evidence;
pub mod expr_eval;
pub mod ir_validate;
pub mod lint;
pub mod layer_proposal;
pub mod product_line;
pub mod product_line_view;
pub mod reconcile;
pub mod refactor;
pub mod refute;
pub mod resolve;
#[cfg(feature = "validate")]
pub mod review;
pub mod roles;
pub mod safety_report;
pub mod sw_rules;
pub mod tbd;
pub mod trace;
pub mod trade_study;
#[cfg(feature = "validate")]
pub mod validate;
pub mod viewer;

#[cfg(feature = "validate")]
pub use audit::{
    apply_maturity, audit_model, audit_model_with_lib, audit_model_with_stdlib,
    audit_units_with_lib, evaluate_requirements, AuditFinding, AuditReport, ReadinessSummary,
    RequirementEvaluation, RequirementVerdictCounts, VerificationSummary,
};
pub use blast_radius::{
    compute_blast_radius, render_blast_radius_markdown, BlastRadiusReport, BoundTarget,
    BudgetBinding, ConnectedNeighbor,
};
pub use budget::{
    analyze_budgets, overall_not_applicable, render_budget_markdown, BudgetLimits, BudgetReport,
    BudgetStatus, DomainRollup, HotSpot, RollupMode, TimingBudget, UntrackedAttr,
};
pub use codependence::{
    compute_codependence, render_codependence_markdown, CodependenceReport,
    RequirementPairCoupling, TensionDriver,
};
pub use design_space::{RangeSpec, SpaceOptions, TotalLimits};
pub use emit::{
    budget_metadata_package, units_metadata_package, emit_model, emit_package, escape_sysml_name,
    model_has_budget_roles, model_has_pl_roles, emit_packages_separately, tbd_metadata_package,
};
pub use sysml_ir::iso26262_metadata_package;
pub use emit_cli::{emit_model_split_std, is_sysml_std_package};
pub use ir_validate::{
    validate_ir, validate_model_ir, IrDiagnostic, IrSeverity, IrValidationReport,
};
pub use lint::{
    lint_model, render_lint_markdown, LintFinding, LintReport, LintSeverity, LintSummary,
};
pub use reconcile::{
    reconcile_model, reconcile_model_with_min_coverage, render_reconcile_markdown, KgConflict,
    KgEntity, KgExport, ReconcileFinding, ReconcileReport, ReconcileSeverity, ReconcileStatus,
    ReconcileSummary, DEFAULT_MIN_ENTITY_COVERAGE_PCT,
};
pub use refactor::{
    classify_model, elevate_model, render_elevate_markdown, slice_model, slice_model_report,
    AspectClassification, ElevateProposal, ElevateReport, ModelAspect,
};
pub use refute::{
    refute_requirements, refute_with, render_refute_markdown, ActiveConstraint,
    FeasibilityBoundary, RefuteLimits, RefuteOptions, RefuteReport, RefuteStatus,
    RelaxationSuggestion,
};
pub use resolve::qualify_requirement_refs;
#[cfg(feature = "validate")]
pub use review::{
    render_review_markdown, review_model, review_units, PackageAtlasRow, ReviewFinding, ReviewOptions,
    ReviewReport, ReviewSeverity, ReviewSummary, ReviewVerdict,
};
pub use safety_report::{
    build_safety_report, render_safety_report_markdown, AsilDecompositionSummary, FaultCutSet,
    FmeaSummary, SafetyGoalSummary, SafetyReport,
};
pub use sw_rules::{check_software_rules, SOFTWARE_PACKAGE};
pub use tbd::{
    check_tbd_ratchet, collect_tbd_ledger, count_by_kind, model_has_tbd, overdue_at,
    render_tbd_markdown, tbd_ledger_report, TbdEntry, TbdLedger, TbdRatchet,
};
pub use trace::{
    build_trace_matrix, render_trace_matrix_csv, render_trace_matrix_markdown, TraceMatrix,
    TraceMatrixSummary, TraceRow,
};
pub use trade_study::{
    render_trade_study_markdown, render_what_if_markdown, run_trade_study, run_trade_study_with,
    run_what_if, run_what_if_with, Margin, SensitivityDriver, TradeOptions, TradePoint,
    TradeStudyReport, TradeStudyStatus, UnevaluatedConstraint, WhatIfReport,
};
#[cfg(feature = "validate")]
pub use validate::{
    discover_omg_stdlib, validate_sysml_source, validate_sysml_source_with_stdlib,
    validate_sysml_units, validate_sysml_units_with_lib, ValidationDiagnostic, ValidationReport,
};
#[cfg(feature = "viewer")]
pub use viewer::render_standalone_html;
pub use viewer::{
    build_viewer_snapshot, product_dim_sets, ProductDimSet, ViewerElement, ViewerOptions,
    ViewerRelationship, ViewerSnapshot, ViewerTheme, ViewerView,
};
