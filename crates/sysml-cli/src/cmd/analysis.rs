//! Numbers and consequences: budgets, design spaces, coupling.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sysml_analyze::{
    analyze_budgets, compute_blast_radius, compute_codependence, elevate_model,
    render_blast_radius_markdown, render_budget_markdown, render_codependence_markdown,
    render_elevate_markdown, render_reconcile_markdown, render_refute_markdown,
    render_trade_study_markdown, render_what_if_markdown, BudgetLimits, KgExport, RangeSpec,
    RefuteLimits, Severity, Verdict,
};
use sysml_emit::emit_model;

use super::CliAspect;
use crate::output::{exit, show, write_file, Format, Outcome};
use crate::source::{ProductSource, Source};
use crate::tool::Tool;

/// The design space that `trade-study`, `what-if` and `refute` search.
#[derive(clap::Args)]
pub(crate) struct Space {
    /// Continuous design range `<Def.attr>=<lo>..<hi>` (bounds in the attribute's unit,
    /// optionally written `1.5[kg]..2.5[kg]`); repeatable.
    #[arg(long = "range")]
    ranges: Vec<String>,

    /// Context root(s) whose totals are reported and limited (default: the roots holding a
    /// variation usage, else a ranged definition, else every root); repeatable.
    #[arg(long = "context")]
    contexts: Vec<String>,

    /// Grid points per `--range` (endpoints included).
    #[arg(long, default_value_t = 9)]
    grid: usize,
}

impl Space {
    fn ranges(&self) -> Result<Vec<RangeSpec>, String> {
        self.ranges.iter().map(|r| r.parse()).collect()
    }

    fn options(self, limits: BudgetLimits) -> Result<sysml_analyze::TradeOptions, String> {
        Ok(sysml_analyze::TradeOptions {
            limits,
            ranges: self.ranges()?,
            contexts: self.contexts,
            grid: self.grid,
        })
    }
}

#[derive(clap::Args)]
pub(crate) struct ElevateArgs {
    #[command(flatten)]
    source: Source,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,
}

pub(crate) fn cmd_elevate(a: ElevateArgs, tool: &Tool) -> Outcome {
    let report = elevate_model(&a.source.load(tool)?.model);
    show(
        &report,
        a.format,
        render_elevate_markdown,
        None,
        tool.pretty,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct SliceArgs {
    #[command(flatten)]
    source: Source,

    /// Domain aspect to project onto.
    #[arg(long, value_enum)]
    aspect: CliAspect,

    /// Optional output `.sysml` file path (prints to stdout when omitted).
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_slice(a: SliceArgs, tool: &Tool) -> Outcome {
    let aspect = a.aspect.into();
    let model = a.source.load(tool)?.model;
    let (sliced, unclassified) = sysml_analyze::slice_model_report(&model, aspect);
    super::report_unclassified(&unclassified);
    let sysml = emit_model(&sliced);
    let Some(out) = a.output else {
        print!("{sysml}");
        return Ok(ExitCode::SUCCESS);
    };
    write_file(&out, &sysml)?;
    let (file, bytes, aspect) = (out.display(), sysml.len(), aspect.as_str());
    eprintln!("wrote {file} ({bytes} bytes, aspect={aspect})");
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct RefuteArgs {
    #[command(flatten)]
    source: ProductSource,

    /// Candidate limit on the total mass [kg] of the context roots (budget rollup).
    #[arg(long)]
    max_mass_kg: Option<f64>,

    /// Candidate limit on the total power [W] of the context roots (budget rollup).
    #[arg(long)]
    max_power_w: Option<f64>,

    /// Candidate limit on the total cost of the context roots (budget rollup).
    #[arg(long)]
    max_cost_usd: Option<f64>,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Exit with non-zero code if the requirement set is refuted (UNSAT; `not_applicable` exits 0).
    #[arg(long)]
    strict: bool,

    #[command(flatten)]
    space: Space,
}

pub(crate) fn cmd_refute(a: RefuteArgs, tool: &Tool) -> Outcome {
    let opts = sysml_analyze::RefuteOptions {
        limits: RefuteLimits {
            max_mass_kg: a.max_mass_kg,
            max_power_w: a.max_power_w,
            max_cost_usd: a.max_cost_usd,
        },
        ranges: a.space.ranges()?,
        contexts: a.space.contexts,
        grid: a.space.grid,
    };
    let report = sysml_analyze::refute_with(&a.source.load(tool)?, &opts)?;
    show(&report, a.format, render_refute_markdown, None, tool.pretty)?;
    Ok(exit(!a.strict || report.status != Verdict::Fail))
}

#[derive(clap::Args)]
pub(crate) struct TradeStudyArgs {
    #[command(flatten)]
    source: ProductSource,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Optional maximum mass [kg].
    #[arg(long)]
    max_mass_kg: Option<f64>,

    /// Optional maximum power [W].
    #[arg(long)]
    max_power_w: Option<f64>,

    /// Optional limit on the total cost of the context roots.
    #[arg(long)]
    max_cost_usd: Option<f64>,

    #[command(flatten)]
    space: Space,
}

pub(crate) fn cmd_trade_study(a: TradeStudyArgs, tool: &Tool) -> Outcome {
    let limits = BudgetLimits {
        max_mass_kg: a.max_mass_kg,
        max_power_w: a.max_power_w,
        max_cost_usd: a.max_cost_usd,
        ..Default::default()
    };
    let opts = a.space.options(limits)?;
    let report = sysml_analyze::run_trade_study_with(&a.source.load(tool)?, &opts)?;
    show(
        &report,
        a.format,
        render_trade_study_markdown,
        None,
        tool.pretty,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct WhatIfArgs {
    #[command(flatten)]
    source: ProductSource,

    /// Perturbation percentage (±%, default 10.0); ignored for `--range` parameters.
    #[arg(long, default_value_t = 10.0)]
    delta_pct: f64,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    #[command(flatten)]
    space: Space,
}

pub(crate) fn cmd_what_if(a: WhatIfArgs, tool: &Tool) -> Outcome {
    let opts = a.space.options(BudgetLimits::default())?;
    let report = sysml_analyze::run_what_if_with(&a.source.load(tool)?, a.delta_pct, &opts)?;
    show(
        &report,
        a.format,
        render_what_if_markdown,
        None,
        tool.pretty,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct BudgetArgs {
    #[command(flatten)]
    source: ProductSource,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Maximum allowed critical-path latency [ms].
    #[arg(long)]
    max_latency_ms: Option<f64>,

    /// Minimum required pipeline FPS.
    #[arg(long)]
    min_fps: Option<f64>,

    /// Maximum allowed total power [W].
    #[arg(long)]
    max_power_w: Option<f64>,

    /// Maximum allowed total mass [kg].
    #[arg(long)]
    max_mass_kg: Option<f64>,

    /// Maximum allowed BOM cost [USD].
    #[arg(long)]
    max_cost_usd: Option<f64>,

    /// Exit 1 unless `ok`: every domain with a limit must be `pass` (`fail` or `incomplete` exit 1).
    /// `ok` is also false when every domain is `not_applicable` (nothing to check); that case still exits 0.
    #[arg(long)]
    strict: bool,
}

pub(crate) fn cmd_budget(a: BudgetArgs, tool: &Tool) -> Outcome {
    let limits = BudgetLimits {
        max_latency_ms: a.max_latency_ms,
        min_fps: a.min_fps,
        max_power_w: a.max_power_w,
        max_mass_kg: a.max_mass_kg,
        max_cost_usd: a.max_cost_usd,
    };
    let report = analyze_budgets(&a.source.load(tool)?, &limits);
    show(&report, a.format, render_budget_markdown, None, tool.pretty)?;
    // Without a limit nothing is checked: that is no pass, but no error of the model either.
    Ok(exit(!a.strict || !report.status.is_problem()))
}

#[derive(clap::Args)]
pub(crate) struct ReconcileArgs {
    #[command(flatten)]
    source: Source,

    /// Path to `kg_export.json` produced by `tools/corpus_kg/`.
    #[arg(long)]
    kg: PathBuf,

    /// Optional corpus directory containing `manifest.json` for stale-document detection.
    #[arg(long)]
    corpus_dir: Option<PathBuf>,

    /// Output format (`json` or `markdown`).
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Exit with non-zero code on any error OR warning (alias drift, missing entity, unresolved conflict).
    #[arg(long)]
    strict: bool,

    /// Minimum percentage of KG entities the model must match (`matched / kg entities`).
    /// Below it the status is `incomplete` and the run exits non-zero.
    #[arg(long, default_value_t = sysml_analyze::DEFAULT_MIN_ENTITY_COVERAGE_PCT)]
    min_entity_coverage: f64,
}

pub(crate) fn cmd_reconcile(a: ReconcileArgs, tool: &Tool) -> Outcome {
    if !(0.0..=100.0).contains(&a.min_entity_coverage) {
        return Err("--min-entity-coverage must be between 0 and 100".into());
    }
    let kg_file = a.kg.display();
    let kg = fs::read_to_string(&a.kg)
        .map_err(|e| format!("failed to read KG export '{kg_file}': {e}"))?;
    let kg: KgExport =
        serde_json::from_str(&kg).map_err(|e| format!("invalid KG JSON '{kg_file}': {e}"))?;
    let report = sysml_analyze::reconcile_model_with_min_coverage(
        &a.source.load(tool)?.model,
        &kg,
        a.corpus_dir.as_deref(),
        a.min_entity_coverage,
    );
    show(
        &report,
        a.format,
        render_reconcile_markdown,
        None,
        tool.pretty,
    )?;
    let warned = |f: &sysml_analyze::ReconcileFinding| f.severity == Severity::Warning;
    Ok(exit(
        report.ok && !(a.strict && report.findings.iter().any(warned)),
    ))
}

#[derive(clap::Args)]
pub(crate) struct BlastRadiusArgs {
    #[command(flatten)]
    source: Source,

    /// Requirement ID, name, or `Package::Name` to analyze.
    #[arg(long)]
    req: String,

    /// Output format: json or markdown.
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Fail with exit code 1 if the requirement has zero design/test coupling (`!design_coupled`).
    #[arg(long)]
    strict: bool,
}

pub(crate) fn cmd_blast_radius(a: BlastRadiusArgs, tool: &Tool) -> Outcome {
    let loaded = a.source.load(tool)?;
    let report = compute_blast_radius(loaded.label, &loaded.model, &a.req);
    show(
        &report,
        a.format,
        render_blast_radius_markdown,
        None,
        tool.pretty,
    )?;
    let (req, model) = (&a.req, &report.model);
    if !report.found {
        return Err(format!("requirement '{req}' not found in model '{model}'"));
    }
    if a.strict && !report.design_coupled {
        eprintln!("error: requirement '{req}' has zero design/test coupling (paper satisfy)");
        return Ok(exit(false));
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct CodependenceArgs {
    #[command(flatten)]
    source: Source,

    /// Optional requirement ID(s) or name(s) (0 = full model matrix, 1 = all peers of that req, 2+ = pairwise).
    #[arg(long = "req")]
    reqs: Vec<String>,

    /// Perturbation percentage for `what-if` sensitivity tension detection (default 10%).
    #[arg(long, default_value_t = 10.0)]
    delta_pct: f64,

    /// Output format: json or markdown.
    #[arg(long, value_enum, default_value = "json")]
    format: Format,
}

pub(crate) fn cmd_codependence(a: CodependenceArgs, tool: &Tool) -> Outcome {
    if !a.delta_pct.is_finite() || a.delta_pct < 0.0 {
        return Err("--delta-pct must be a finite non-negative number".into());
    }
    let loaded = a.source.load(tool)?;
    let report = compute_codependence(loaded.label, &loaded.model, &a.reqs, a.delta_pct);
    show(
        &report,
        a.format,
        render_codependence_markdown,
        None,
        tool.pretty,
    )?;
    if !report.missing_requirements.is_empty() {
        let missing = report.missing_requirements.join(", ");
        let model = &report.model;
        return Err(format!(
            "requirement(s) not found in model '{model}': {missing}"
        ));
    }
    Ok(ExitCode::SUCCESS)
}
