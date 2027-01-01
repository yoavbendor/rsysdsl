//! Unified single-command model evaluation dossier (`rsysdsl review`).
//!
//! Combines Open-MBEE OMG stdlib audit, architecture/hierarchy lint, cross-view consistency checks,
//! Model Atlas coverage grid, TBD maturity status, budget rollups, and ISO 26262 safety summary
//! into one severity-ranked report with stable rule codes and 1-line `fix:` hints—designed so
//! both human engineers and small LLMs (`gemma4:e2b`, `gemini-flash`, Haiku) can evaluate a model
//! in a single tool call without juggling 7 separate CLI subcommands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use sysml_ir::names::closest;
use sysml_ir::names::last;

use serde::{Deserialize, Serialize};
use sysml_ir::{
    ActionUsage, Model, Package, PackageMember, PartDef, PartUsage, PortionUsage, Severity,
    StateUsage, TbdPhase,
};

use crate::audit::{
    apply_maturity, audit_model_with_lib, audit_units_with_lib, AuditReport, ReadinessSummary,
};
use crate::budget::{analyze_budgets, BudgetLimits};
use crate::lint::lint_model;
use crate::safety_report::build_safety_report;
use crate::trace::build_trace_matrix;
use crate::validate::discover_omg_stdlib;
use sysml_ir::metadata::model_has_budget_roles;
use sysml_ir::tbd::collect_tbd_ledger;

mod unused;

/// The grade of a model for a reviewer. Not a [`sysml_ir::Verdict`]: it counts the warnings too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewVerdict {
    Pass,
    NeedsFixes,
    Fail,
}

impl ReviewVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::NeedsFixes => "NEEDS_FIXES",
            Self::Fail => "FAIL",
        }
    }
}

/// Options controlling [`review_model`].
#[derive(Debug, Clone)]
pub struct ReviewOptions {
    /// Explicit OMG `sysml.library` directory; `None` auto-discovers it when `load_stdlib` is true.
    pub stdlib_path: Option<PathBuf>,
    /// Whether to load the OMG Standard Library during audit (default: true).
    pub load_stdlib: bool,
    /// Treat warnings as failing (`ok = false` on `NeedsFixes`).
    pub strict: bool,
    /// Optional design maturity phase for overdue-TBD gating.
    pub maturity: Option<TbdPhase>,
    /// Rule codes to suppress (e.g. `missing_doc`, `unverified_requirement`).
    /// Error-severity findings cannot be suppressed.
    pub ignore_codes: BTreeSet<String>,
}

impl Default for ReviewOptions {
    fn default() -> Self {
        Self {
            stdlib_path: None,
            load_stdlib: true,
            strict: false,
            maturity: None,
            ignore_codes: BTreeSet::new(),
        }
    }
}

/// A single actionable evaluation finding with a short handle (`F1`, `F2`, ...) and 1-line fix hint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub id: String,
    pub severity: Severity,
    pub code: String,
    pub category: String,
    pub package: String,
    pub element: String,
    pub issue: String,
    pub fix: String,
}

/// Per-package structural & traceability coverage row ("Model Atlas").
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageAtlasRow {
    pub package: String,
    pub part_defs: usize,
    pub abstract_defs: usize,
    pub port_defs: usize,
    pub interfaces: usize,
    pub connections: usize,
    pub requirements: usize,
    pub satisfied: usize,
    pub verified: usize,
    pub actions: usize,
    pub states: usize,
    pub tbds: usize,
    pub doc_pct: f64,
}

/// High-level numeric summary of a model review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewSummary {
    pub verdict: ReviewVerdict,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    #[serde(default)]
    pub suppressed: usize,
    pub part_defs: usize,
    pub requirements: usize,
    pub satisfied_requirements: usize,
    pub verified_requirements: usize,
    pub connections: usize,
    pub tbds: usize,
    pub overdue_tbds: usize,
    pub doc_coverage_pct: f64,
    pub budget_mass_kg: Option<f64>,
    pub budget_power_w: Option<f64>,
    pub budget_cost_usd: Option<f64>,
    pub safety_goals: usize,
    pub fmea_items: usize,
}

/// Complete unified evaluation report returned by [`review_model`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewReport {
    pub model: String,
    pub ok: bool,
    pub stdlib_loaded: bool,
    pub summary: ReviewSummary,
    #[serde(default)]
    pub readiness: ReadinessSummary,
    pub atlas: Vec<PackageAtlasRow>,
    pub findings: Vec<ReviewFinding>,
}

/// Run the combined model evaluation (OMG stdlib audit + lint + cross-view checks + Model Atlas +
/// TBD/trace/budget/safety summaries) and return a severity-ranked [`ReviewReport`].
pub fn review_model(
    model_name: impl Into<String>,
    model: &Model,
    opts: &ReviewOptions,
) -> ReviewReport {
    review_model_inner(model_name.into(), None, model, opts)
}

/// Like [`review_model`], but audits raw `.sysml` source units directly so Open-MBEE
/// diagnostics report the original filenames and line numbers instead of a re-emitted buffer.
pub fn review_units(
    model_name: impl Into<String>,
    units: &[(String, String)],
    model: &Model,
    opts: &ReviewOptions,
) -> ReviewReport {
    review_model_inner(model_name.into(), Some(units), model, opts)
}

fn review_model_inner(
    model_name: String,
    raw_units: Option<&[(String, String)]>,
    model: &Model,
    opts: &ReviewOptions,
) -> ReviewReport {
    let lib_dir = if opts.load_stdlib {
        opts.stdlib_path.clone().or_else(discover_omg_stdlib)
    } else {
        None
    };

    // 1. Open-MBEE OMG stdlib audit (+ optional maturity gate)
    let mut audit: AuditReport = match raw_units {
        Some(units) => audit_units_with_lib(units, model, None, lib_dir.as_deref(), opts.strict),
        None => audit_model_with_lib(&model_name, model, None, lib_dir.as_deref(), opts.strict),
    };
    if let Some(phase) = opts.maturity {
        apply_maturity(&mut audit, phase, opts.strict);
    }

    // 2. Architecture / hierarchy / readability / SW-HW lint
    let lint = lint_model(&model_name, model);

    // 3. Traceability matrix, TBD ledger, optional budget & safety reports
    let trace = build_trace_matrix(&model_name, model, None);
    let tbds = collect_tbd_ledger(model);
    let overdue_tbds = opts
        .maturity
        .map(|p| crate::tbd::overdue_at(&tbds, p).len())
        .unwrap_or(0);
    let (budget_mass_kg, budget_power_w, budget_cost_usd) = if model_has_budget_roles(model) {
        let b = analyze_budgets(model, &BudgetLimits::default());
        (
            (b.mass.total > 0.0).then_some(b.mass.total),
            (b.power.total > 0.0).then_some(b.power.total),
            (b.cost.total > 0.0).then_some(b.cost.total),
        )
    } else {
        (None, None, None)
    };
    let safety = build_safety_report(&model_name, model);

    // Collect model symbols for fuzzy "did you mean ...?" hints
    let model_symbols = collect_model_symbols(model);

    // 4. Merge findings from audit, lint, and cross-view checks
    let mut findings: Vec<ReviewFinding> = Vec::new();

    let packages = package_names(model);
    for af in &audit.findings {
        findings.push(audit_finding(af, &trace, &packages, &model_symbols));
    }

    for lf in &lint.findings {
        findings.push(ReviewFinding {
            id: String::new(),
            severity: lf.severity,
            code: lf.code.clone(),
            category: lint_code_category(&lf.code).to_string(),
            package: lf.package.clone(),
            element: lf.element.clone(),
            issue: lf.message.clone(),
            fix: lf.suggestion.clone(),
        });
    }

    // 5. Cross-view & hygiene checks (inspired by ortho / sysmlpy / sysml-style / sysmod)
    let verified_in_ir = collect_verified_reqs(model);
    findings.extend(cross_view_and_hygiene_findings(
        model,
        &trace,
        &verified_in_ir,
    ));

    // Apply --ignore filter (never suppress Error-severity findings so FAIL cannot become PASS)
    let mut suppressed = 0usize;
    if !opts.ignore_codes.is_empty() {
        let before = findings.len();
        findings.retain(|f| f.severity == Severity::Error || !opts.ignore_codes.contains(&f.code));
        suppressed = before - findings.len();
    }

    // Sort deterministically: Error -> Warning -> Info, then category, package, element, code
    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.category.cmp(&b.category))
            .then_with(|| a.package.cmp(&b.package))
            .then_with(|| a.element.cmp(&b.element))
            .then_with(|| a.code.cmp(&b.code))
    });
    for (idx, f) in findings.iter_mut().enumerate() {
        f.id = format!("F{}", idx + 1);
    }

    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warnings = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let infos = findings
        .iter()
        .filter(|f| f.severity == Severity::Info)
        .count();

    let verdict = if errors > 0 {
        ReviewVerdict::Fail
    } else if warnings > 0 {
        ReviewVerdict::NeedsFixes
    } else {
        ReviewVerdict::Pass
    };

    let atlas = build_model_atlas(model, &trace, &tbds, &verified_in_ir);
    let total_connections: usize = atlas.iter().map(|r| r.connections).sum();
    let total_parts: usize = atlas.iter().map(|r| r.part_defs).sum();
    let satisfied_reqs = trace
        .rows
        .iter()
        .filter(|r| !r.satisfied_by.is_empty())
        .count();
    let verified_reqs = trace
        .rows
        .iter()
        .filter(|r| row_is_verified(r, &verified_in_ir))
        .count();

    let ok = match verdict {
        ReviewVerdict::Pass => true,
        ReviewVerdict::NeedsFixes => !opts.strict,
        ReviewVerdict::Fail => false,
    };

    ReviewReport {
        model: model_name,
        ok,
        stdlib_loaded: audit.stdlib_loaded,
        summary: ReviewSummary {
            verdict,
            errors,
            warnings,
            infos,
            suppressed,
            part_defs: total_parts,
            requirements: trace.rows.len(),
            satisfied_requirements: satisfied_reqs,
            verified_requirements: verified_reqs,
            connections: total_connections,
            tbds: tbds.len(),
            overdue_tbds,
            doc_coverage_pct: lint.summary.readability.doc_coverage_pct,
            budget_mass_kg,
            budget_power_w,
            budget_cost_usd,
            safety_goals: safety.total_safety_goals,
            fmea_items: safety.total_fmea_entries,
        },
        readiness: audit.readiness,
        atlas,
        findings,
    }
}

/// Render a compact, small-LLM-friendly Markdown dossier for `rsysdsl review --format markdown`.
pub fn render_review_markdown(report: &ReviewReport) -> String {
    let s = &report.summary;
    let mut out = String::new();
    out.push_str(&format!(
        "# Model Review: `{}` — **{}**\n\n",
        report.model,
        s.verdict.label()
    ));
    let sup_note = if s.suppressed > 0 {
        format!(", {} suppressed", s.suppressed)
    } else {
        String::new()
    };
    out.push_str(&format!(
        "- **Findings:** {} error(s), {} warning(s), {} info(s){sup_note} | **OMG stdlib:** {}\n",
        s.errors,
        s.warnings,
        s.infos,
        if report.stdlib_loaded {
            "loaded"
        } else {
            "not loaded"
        }
    ));
    out.push_str(&format!(
        "- **Coverage:** {} part defs ({:.0}% documented), {} connections, {}/{} requirements satisfied ({} verified), {} TBDs{}\n",
        s.part_defs,
        s.doc_coverage_pct,
        s.connections,
        s.satisfied_requirements,
        s.requirements,
        s.verified_requirements,
        s.tbds,
        if s.overdue_tbds > 0 {
            format!(" ({} overdue)", s.overdue_tbds)
        } else {
            String::new()
        }
    ));
    if report.readiness.blockers_for_next_phase.is_empty() {
        out.push_str(&format!(
            "- **Readiness:** achieved `{}`\n",
            report.readiness.achieved_phase.as_str()
        ));
    } else {
        out.push_str(&format!(
            "- **Readiness:** achieved `{}` — next phase blockers: {}\n",
            report.readiness.achieved_phase.as_str(),
            report.readiness.blockers_for_next_phase.join("; ")
        ));
    }
    if s.budget_mass_kg.is_some() || s.budget_power_w.is_some() || s.budget_cost_usd.is_some() {
        let mut parts = Vec::new();
        if let Some(m) = s.budget_mass_kg {
            parts.push(format!("mass={m:.2} kg"));
        }
        if let Some(p) = s.budget_power_w {
            parts.push(format!("power={p:.2} W"));
        }
        if let Some(c) = s.budget_cost_usd {
            parts.push(format!("cost=${c:.2}"));
        }
        out.push_str(&format!("- **Budgets:** {}\n", parts.join(", ")));
    }
    if s.safety_goals > 0 || s.fmea_items > 0 {
        out.push_str(&format!(
            "- **Safety (ISO 26262):** {} safety goal(s), {} FMEA item(s)\n",
            s.safety_goals, s.fmea_items
        ));
    }

    if !report.atlas.is_empty() {
        out.push_str("\n## Model Atlas\n\n");
        out.push_str("| Package | Parts (Abstract) | Ports | Ifaces | Connects | Reqs (Sat/Ver) | Actions | States | TBDs | Doc % |\n");
        out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
        for row in &report.atlas {
            out.push_str(&format!(
                "| `{}` | {} ({}) | {} | {} | {} | {} ({}/{}) | {} | {} | {} | {:.0}% |\n",
                row.package,
                row.part_defs,
                row.abstract_defs,
                row.port_defs,
                row.interfaces,
                row.connections,
                row.requirements,
                row.satisfied,
                row.verified,
                row.actions,
                row.states,
                row.tbds,
                row.doc_pct
            ));
        }
    }

    if report.findings.is_empty() {
        out.push_str("\n## Findings\n\nNo findings — model is clean.\n");
    } else {
        out.push_str("\n## Findings\n\n");
        for f in &report.findings {
            out.push_str(&format!(
                "- **[{}] `{}` (`{}` / `{}`)** `{}`: {}\n  - `fix:` {}\n",
                f.id,
                f.severity.as_str().to_uppercase(),
                f.code,
                f.category,
                f.element,
                f.issue,
                f.fix
            ));
        }
    }
    out
}

fn lint_code_category(code: &str) -> &'static str {
    match code {
        "unconnected_port" | "untyped_connections" | "unclassified_interfaces" => "connectivity",
        "inherited_std_default" | "missing_physical_unit" => "tbd",
        "E003" | "E004" | "W001" | "missing_safe_state" => "safety",
        "paper_satisfy" | "tautological_requirement" => "traceability",
        "unreachable_state" | "dead_end_state" | "overlapping_guards" | "skipped_steps"
        | "unperformed_action" | "unused_calc" => "cross_view",
        _ => "hierarchy",
    }
}

/// Category and fix of an audit rule that has one fix.
pub fn audit_rule_fix(rule: &str) -> Option<(&'static str, &'static str)> {
    Some(match rule {
        "orphan-requirement" => ("traceability",
            "Add `#[sysml::satisfy(req = ReqType, id = \"...\")]` on a realizing `#[sysml::part]`.",
        ),
        "requirement-not-satisfied" => (
            "traceability",
            "Change the design until it meets the requirement and write `satisfy`, or agree with its stakeholder on what it can meet.",
        ),
        "tbd-overdue" | "overdue-tbd" => (
            "tbd",
            "Replace the overdue `tbd_value` / `#[sysml::tbd]` with the verified source value or update `resolve_by` if deferred.",
        ),
        "hollow-requirement" | "hollow-requirement-strict" => (
            "traceability",
            "Mark the measured attribute `#[sysml::attr(unit = \"...\", evidence)]` (with no default) instead of copying the limit value.",
        ),
        "uncoupled-requirement" => (
            "traceability",
            "Add `bind(req_attr = self.path)` / `bind(req_attr = budget(role))` on `#[sysml::satisfy]` or link a `#[sysml::verification]` case with `#[sysml::verify]`.",
        ),
        "prose-only-requirement" => (
            "traceability",
            "Add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic(\"...\")]`, refine with child requirements, or mark `#[sysml::tbd(reason = \"...\")]`.",
        ),
        "no-requirements" => (
            "traceability",
            "Add `#[sysml::requirement(id = \"...\")]` definitions and `#[sysml::satisfy]` links on realizing parts.",
        ),
        "tautological-requirement" => (
            "traceability",
            "Mark measured attributes `#[sysml::attr(..., evidence)]` (without a default) or bind them via `#[sysml::satisfy(..., bind(...))]`.",
        ),
        "missing-safe-state" => (
            "safety",
            "Add a matching state variant to the relevant `#[sysml::state]` enum or align `safe_state = \"...\"` with the modeled safe state name.",
        ),
        "unverified-release-requirement" => (
            "traceability",
            "Supply a `VerificationReport` with passing verdicts covering every constrained requirement (`--verify`).",
        ),
        "duplicate-requirement-id" => (
            "traceability",
            "Assign a unique `id = \"...\"` to each `#[sysml::requirement(id = \"...\")]` across the model.",
        ),
        "requirement-evaluation-error" => (
            "validity",
            "Align attribute names and SI unit dimensions in `#[sysml::require_constraint(...)]`.",
        ),
        "requirement-not-judged" => (
            "validity",
            "Correct the value that the part supplies (`bind(...)`): name an attribute that the part has, in a unit of the same kind.",
        ),
        "requirement-fails" => (
            "traceability",
            "Compare both values with the source document. Correct the one that was copied wrongly; if both are right, report the conflict. Never adjust a value to make the requirement pass.",
        ),
        _ => return None,
    })
}

fn audit_finding_category_and_fix(
    f: &crate::finding::AuditFinding,
    symbols: &BTreeSet<String>,
) -> (&'static str, String) {
    let message = &f.message;
    if let Some((category, _)) = audit_rule_fix(&f.rule) {
        return (category, crate::advice::audit_fix(f));
    }
    let hint = crate::advice::hint(message).or_else(|| fuzzy_unresolved_hint(message, symbols));
    if let Some(hint) = hint {
        ("validity", hint)
    } else if message.to_lowercase().contains("import") {
        (
            "validity",
            "Add the missing `#[sysml::import(\"<Package>::*\")]` and Rust `use super::<module>::*;`.".to_string(),
        )
    } else {
        (
            "validity",
            "Inspect the emitted SysML element and resolve the Open-MBEE semantic diagnostic."
                .to_string(),
        )
    }
}

fn audit_finding(
    f: &crate::finding::AuditFinding,
    trace: &crate::trace::TraceMatrix,
    packages: &BTreeSet<&str>,
    symbols: &BTreeSet<String>,
) -> ReviewFinding {
    let (category, fix) = audit_finding_category_and_fix(f, symbols);
    // That of a requirement is `<id> (<name>)`.
    let name = f.element.trim_end_matches(')').split_once(" (");
    let row = name.and_then(|(_, name)| trace.rows.iter().find(|r| r.req_name == name));
    let package = match row {
        Some(row) => row.package.as_str(),
        None if f.element.contains("::") => package_of(&f.element, packages),
        None => "",
    };
    ReviewFinding {
        id: String::new(),
        severity: f.severity,
        code: f.rule.clone(),
        category: category.to_string(),
        package: package.to_string(),
        element: f.element.clone(),
        issue: f.message.clone(),
        fix,
    }
}

fn package_names(model: &Model) -> BTreeSet<&str> {
    fn walk<'a>(pkg: &'a Package, out: &mut BTreeSet<&'a str>) {
        out.insert(&pkg.name);
        for m in &pkg.members {
            if let PackageMember::Package(sub) = m {
                walk(sub, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    model.packages.iter().for_each(|p| walk(p, &mut out));
    out
}

/// The innermost package of `Plant::Rules::Open::limit`: `Rules`.
fn package_of<'a>(path: &'a str, packages: &BTreeSet<&str>) -> &'a str {
    let parts = path.split("::");
    let inside = parts.take_while(|part| packages.contains(part));
    let first = path.split("::").next().unwrap_or_default();
    inside.last().unwrap_or(first)
}

/// Extract an unresolved identifier from an Open-MBEE diagnostic and suggest the closest symbol.
fn fuzzy_unresolved_hint(message: &str, symbols: &BTreeSet<String>) -> Option<String> {
    // What stands between two quotes: also the text after one name and before the next, which has spaces.
    let between = |quote: char| {
        let pieces: Vec<&str> = message.split(quote).collect();
        let inner = pieces.len().saturating_sub(2);
        pieces.into_iter().skip(1).take(inner)
    };
    let mut names = between('\'').chain(between('`'));
    names.find_map(|name| {
        if name.contains(char::is_whitespace) || symbols.contains(name) {
            return None;
        }
        let best = closest(name, symbols.iter().map(String::as_str))?;
        Some(format!(
            "Did you mean `{best}` instead of `{name}`? Update the reference or import its package."
        ))
    })
}

fn collect_model_symbols(model: &Model) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    fn walk(pkg: &Package, out: &mut BTreeSet<String>) {
        if pkg.is_library {
            return;
        }
        out.insert(pkg.name.clone());
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, out),
                PackageMember::PartDef(p) => {
                    out.insert(p.name.clone());
                    for a in &p.attributes {
                        if let Some(n) = &a.name {
                            out.insert(n.clone());
                        }
                    }
                    for pt in &p.ports {
                        out.insert(pt.name.clone());
                    }
                }
                PackageMember::PortDef(p) => {
                    out.insert(p.name.clone());
                }
                PackageMember::InterfaceDef(i) => {
                    out.insert(i.name.clone());
                }
                PackageMember::ItemDef(i) => {
                    out.insert(i.name.clone());
                }
                PackageMember::RequirementDef(r) => {
                    out.insert(r.name.clone());
                }
                PackageMember::ActionDef(a) => {
                    out.insert(a.name.clone());
                }
                PackageMember::StateDef(s) => {
                    out.insert(s.name.clone());
                }
                _ => {}
            }
        }
    }
    for pkg in &model.packages {
        walk(pkg, &mut out);
    }
    out
}

fn collect_verified_reqs(model: &Model) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    fn record(req: &str, out: &mut BTreeSet<String>) {
        out.insert(crate::lint::normalize_req_ref(req));
    }
    fn walk(pkg: &Package, out: &mut BTreeSet<String>) {
        if pkg.is_library {
            return;
        }
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, out),
                PackageMember::PartDef(p) => {
                    for v in &p.verifies {
                        record(&v.requirement, out);
                    }
                }
                PackageMember::RequirementUsage(r) => {
                    for v in &r.verifies {
                        record(&v.requirement, out);
                    }
                }
                PackageMember::VerificationDef(vdef) => {
                    for v in &vdef.verifies {
                        record(&v.requirement, out);
                    }
                }
                _ => {}
            }
        }
    }
    for pkg in &model.packages {
        walk(pkg, &mut out);
    }
    out
}

fn row_is_verified(r: &crate::trace::TraceRow, verified_in_ir: &BTreeSet<String>) -> bool {
    verified_in_ir.contains(&r.req_name)
        || verified_in_ir.contains(&r.req_id)
        || verified_in_ir.contains(&format!("{}::{}", r.package, last(&r.req_name)))
}

/// Cross-view & hygiene findings (`unperformed_action` is reported via `lint_model`):
/// - `unverified_requirement`: satisfied `requirement def` with no `verify` link.
/// - `unused_definition`: `port def` or `item def` never referenced anywhere in the model.
fn cross_view_and_hygiene_findings(
    model: &Model,
    trace: &crate::trace::TraceMatrix,
    verified_in_ir: &BTreeSet<String>,
) -> Vec<ReviewFinding> {
    let mut findings = unused::unused_definitions(model);
    for row in &trace.rows {
        if row.satisfied_by.is_empty() || row_is_verified(row, verified_in_ir) {
            continue;
        }
        // One of two with the same name has its package before it already.
        let name = last(&row.req_name);
        findings.push(ReviewFinding {
            id: String::new(),
            severity: Severity::Info,
            code: "unverified_requirement".to_string(),
            category: "traceability".to_string(),
            package: row.package.clone(),
            element: format!("{}::{name}", row.package),
            issue: format!(
                "Requirement `{name}` is satisfied by {} but has no `verify` case.",
                row.satisfied_by.join(", ")
            ),
            fix: format!(
                "Add a fieldless unit struct `#[sysml::verification] #[sysml::verify(req = {name})] #[derive(Debug, Clone, Copy, Default)] pub struct {name}Verification;` in the requirements package."
            ),
        });
    }
    findings
}

fn tbds_by_package(model: &Model, tbds: &[sysml_ir::tbd::TbdEntry]) -> BTreeMap<String, usize> {
    let packages = package_names(model);
    let mut out = BTreeMap::new();
    for t in tbds {
        let package = package_of(&t.element, &packages).to_string();
        *out.entry(package).or_default() += 1;
    }
    out
}

fn build_model_atlas(
    model: &Model,
    trace: &crate::trace::TraceMatrix,
    tbds: &[sysml_ir::tbd::TbdEntry],
    verified_in_ir: &BTreeSet<String>,
) -> Vec<PackageAtlasRow> {
    let tbd_by_pkg = tbds_by_package(model, tbds);
    let mut sat_by_pkg: BTreeMap<String, usize> = BTreeMap::new();
    let mut ver_by_pkg: BTreeMap<String, usize> = BTreeMap::new();
    for r in &trace.rows {
        if !r.satisfied_by.is_empty() {
            *sat_by_pkg.entry(r.package.clone()).or_default() += 1;
        }
        if row_is_verified(r, verified_in_ir) {
            *ver_by_pkg.entry(r.package.clone()).or_default() += 1;
        }
    }

    fn collect_pkg_row(
        pkg: &Package,
        tbd_by_pkg: &BTreeMap<String, usize>,
        sat_by_pkg: &BTreeMap<String, usize>,
        ver_by_pkg: &BTreeMap<String, usize>,
        out: &mut Vec<PackageAtlasRow>,
    ) {
        if pkg.is_library {
            return;
        }
        let mut row = PackageAtlasRow {
            package: pkg.name.clone(),
            satisfied: sat_by_pkg.get(&pkg.name).copied().unwrap_or(0),
            verified: ver_by_pkg.get(&pkg.name).copied().unwrap_or(0),
            tbds: tbd_by_pkg.get(&pkg.name).copied().unwrap_or(0),
            ..Default::default()
        };
        let mut doc_parts = 0usize;
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => {
                    collect_pkg_row(sub, tbd_by_pkg, sat_by_pkg, ver_by_pkg, out);
                }
                PackageMember::PartDef(p) => {
                    row.part_defs += 1;
                    if p.is_abstract {
                        row.abstract_defs += 1;
                    }
                    if p.doc.as_deref().is_some_and(|d| !d.trim().is_empty()) {
                        doc_parts += 1;
                    }
                    row.connections += p.connections.len();
                }
                PackageMember::PortDef(_) => row.port_defs += 1,
                PackageMember::InterfaceDef(_) => row.interfaces += 1,
                PackageMember::RequirementDef(_) => row.requirements += 1,
                PackageMember::ActionDef(_) => row.actions += 1,
                PackageMember::StateDef(_) => row.states += 1,
                _ => {}
            }
        }
        row.doc_pct = if row.part_defs == 0 {
            100.0
        } else {
            doc_parts as f64 * 100.0 / row.part_defs as f64
        };
        out.push(row);
    }

    let mut rows = Vec::new();
    for pkg in &model.packages {
        collect_pkg_row(pkg, &tbd_by_pkg, &sat_by_pkg, &ver_by_pkg, &mut rows);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{ActionDef, ItemDef, PortDef, RequirementDef, SatisfyStmt};

    #[test]
    fn a_finding_of_the_lint_has_a_category() {
        let of_category = [
            (
                "connectivity",
                "unconnected_port untyped_connections unclassified_interfaces",
            ),
            ("tbd", "inherited_std_default missing_physical_unit"),
            ("safety", "E003 E004 W001 missing_safe_state"),
            ("traceability", "paper_satisfy tautological_requirement"),
            (
                "cross_view",
                "unreachable_state unperformed_action unused_calc",
            ),
            ("hierarchy", "orphan_part_def"),
        ];
        for (category, codes) in of_category {
            for code in codes.split(' ') {
                assert!(sysml_ir::codes::find(code).is_some(), "{code}");
                assert_eq!(lint_code_category(code), category, "{code}");
            }
        }
    }

    #[test]
    fn only_an_unknown_name_is_a_misspelling() {
        let known = ["Motor", "Motors"].map(String::from).into();
        let hint = |message: &str| fuzzy_unresolved_hint(message, &known);
        assert_eq!(hint("'Motor' is abstract"), None);
        assert_eq!(hint("not 'Motor ' here"), None);
        assert_eq!(hint("don't use Motr"), None);
        let found = hint("`Motor` has no 'Motorz'").unwrap();
        assert!(found.contains("`Motor` instead of `Motorz`"), "{found}");
    }

    #[test]
    fn review_reports_atlas_cross_view_findings_ignore_and_verdict() {
        let model = Model::new(vec![
            Package {
                name: "Types".into(),
                members: vec![
                    PackageMember::ItemDef(ItemDef {
                        name: "UnusedSignal".into(),
                        ..Default::default()
                    }),
                    PackageMember::PortDef(PortDef {
                        name: "UnusedPort".into(),
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
            Package {
                name: "Reqs".into(),
                members: vec![PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-1".into()),
                    name: "PressureReq".into(),
                    doc: Some("Max pressure".into()),
                    ..Default::default()
                })],
                ..Default::default()
            },
            Package {
                name: "Subsystems".into(),
                members: vec![
                    PackageMember::ActionDef(ActionDef {
                        name: "PumpFluid".into(),
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "Pump".into(),
                        doc: Some("Main pump".into()),
                        satisfies: vec![SatisfyStmt {
                            requirement: "Reqs::PressureReq".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            },
        ]);

        let opts = ReviewOptions {
            load_stdlib: false,
            strict: false,
            ..Default::default()
        };
        let rep = review_model("pump_demo", &model, &opts);
        assert_eq!(rep.atlas.len(), 3);
        assert!(rep.findings.iter().any(|f| f.code == "unperformed_action"));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "unused_definition" && f.element.contains("UnusedPort")));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "unused_definition" && f.element.contains("UnusedSignal")));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "unverified_requirement"));
        assert!(rep
            .findings
            .iter()
            .all(|f| f.id.starts_with('F') && !f.fix.is_empty()));

        let md = render_review_markdown(&rep);
        assert!(md.contains("## Model Atlas"));
        assert!(md.contains("`fix:`"));

        // Verify --ignore suppresses specific rule codes
        let mut opts_ign = opts.clone();
        opts_ign.ignore_codes.insert("unperformed_action".into());
        opts_ign.ignore_codes.insert("unused_definition".into());
        let rep2 = review_model("pump_demo", &model, &opts_ign);
        assert!(!rep2.findings.iter().any(|f| f.code == "unperformed_action"));
        assert!(!rep2.findings.iter().any(|f| f.code == "unused_definition"));
    }

    #[test]
    fn fuzzy_hint_suggests_closest_symbol() {
        let syms: BTreeSet<String> = ["PumpPlatform", "HydraulicPort", "PressureReq"]
            .into_iter()
            .map(String::from)
            .collect();
        let hint =
            fuzzy_unresolved_hint("Couldn't resolve reference to Type 'PumpPlatfrom'", &syms)
                .expect("expected fuzzy hint for single-quoted symbol");
        assert!(hint.contains("PumpPlatform"), "{hint}");

        let hint_bt = fuzzy_unresolved_hint("unresolved reference `PumpPlatfrom`", &syms)
            .expect("expected fuzzy hint for backtick-quoted symbol");
        assert!(hint_bt.contains("PumpPlatform"), "{hint_bt}");
    }

    #[test]
    fn review_options_default_enables_stdlib_and_ignore_never_hides_errors() {
        use sysml_ir::AttributeUsage;

        assert!(ReviewOptions::default().load_stdlib);

        let broken = Model::new(vec![Package {
            name: "Broken".into(),
            members: vec![PackageMember::RequirementDef(RequirementDef {
                short_name: Some("ERR-1".into()),
                name: "BadUnits".into(),
                attributes: vec![
                    AttributeUsage {
                        name: Some("limit".into()),
                        value: Some("100.0".into()),
                        unit: Some("W".into()),
                        ..Default::default()
                    },
                    AttributeUsage {
                        name: Some("time".into()),
                        value: Some("2.0".into()),
                        unit: Some("s".into()),
                        ..Default::default()
                    },
                ],
                require_constraints: vec!["time <= limit".into()],
                ..Default::default()
            })],
            ..Default::default()
        }]);
        let mut opts = ReviewOptions {
            load_stdlib: false,
            ..Default::default()
        };
        let baseline = review_model("broken", &broken, &opts);
        assert_eq!(
            baseline.summary.verdict,
            ReviewVerdict::Fail,
            "{:#?}",
            baseline.findings
        );
        assert!(baseline.summary.errors > 0);
        for f in &baseline.findings {
            opts.ignore_codes.insert(f.code.clone());
        }
        let after = review_model("broken", &broken, &opts);
        assert_eq!(
            after.summary.verdict,
            ReviewVerdict::Fail,
            "--ignore must never turn FAIL into PASS"
        );
        assert_eq!(after.summary.errors, baseline.summary.errors);
    }

    #[test]
    fn review_tracks_nested_part_ports_flow_items_and_state_subactions() {
        use sysml_ir::{FlowUsage, PortUsage, StateDef};

        let model = Model::new(vec![Package {
            name: "Deep".into(),
            members: vec![
                PackageMember::ItemDef(ItemDef {
                    name: "Fuel".into(),
                    ..Default::default()
                }),
                PackageMember::PortDef(PortDef {
                    name: "DeepPort".into(),
                    ..Default::default()
                }),
                PackageMember::ActionDef(ActionDef {
                    name: "Ignite".into(),
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "EngineStates".into(),
                    entry_action: Some(ActionUsage {
                        name: "start".into(),
                        type_name: Some("Ignite".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Assembly".into(),
                    parts: vec![PartUsage {
                        name: Some("outer".into()),
                        nested_parts: vec![PartUsage {
                            name: Some("inner".into()),
                            ports: vec![PortUsage {
                                name: "p".into(),
                                type_name: "DeepPort".into(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    flows: vec![FlowUsage {
                        name: None,
                        item_type: Some("Fuel".into()),
                        from: Some("a.p".into()),
                        to: Some("b.p".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);
        let opts = ReviewOptions {
            load_stdlib: false,
            ..Default::default()
        };
        let rep = review_model("deep", &model, &opts);
        assert!(
            !rep.findings.iter().any(|f| f.code == "unused_definition"),
            "nested port and flow payload should count as used: {:#?}",
            rep.findings
        );
        assert!(
            !rep.findings.iter().any(|f| f.code == "unperformed_action"),
            "state entry_action should count as performed: {:#?}",
            rep.findings
        );
    }
}
