use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sysml_emit::{
    analyze_budgets, compute_blast_radius, compute_codependence, elevate_model, emit_model,
    overall_not_applicable, render_blast_radius_markdown, render_budget_markdown,
    render_codependence_markdown, render_elevate_markdown, render_reconcile_markdown,
    render_refute_markdown, render_trade_study_markdown, render_what_if_markdown, BudgetLimits,
    KgExport, ModelAspect, ReconcileSeverity, RefuteLimits,
};
use sysml_lift::lift_sysml_units;

use crate::{
    load_files_or_builtin, load_model, print_json, product_line_cmd, read_units_with_std,
    report_unclassified, resolve_builtin_model, trace_log, LintFormat,
};

pub(crate) fn cmd_elevate(
    files: &[PathBuf],
    model_name: &str,
    format: LintFormat,
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = elevate_model(&model);
    match format {
        LintFormat::Markdown => print!("{}", render_elevate_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

pub(crate) fn cmd_slice(
    aspect: ModelAspect,
    files: &[PathBuf],
    model_name: &str,
    output: Option<PathBuf>,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (sliced, unclassified) = sysml_emit::slice_model_report(&model, aspect);
    report_unclassified(&unclassified);
    let sysml = emit_model(&sliced);
    if let Some(out) = output {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(&out, &sysml) {
            eprintln!("error: failed to write '{}': {e}", out.display());
            return ExitCode::FAILURE;
        }
        eprintln!(
            "wrote {} ({} bytes, aspect={})",
            out.display(),
            sysml.len(),
            aspect.as_str()
        );
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}

fn parse_ranges(raw: &[String]) -> Result<Vec<sysml_emit::RangeSpec>, String> {
    raw.iter().map(|r| r.parse()).collect()
}

pub(crate) fn cmd_refute(
    files: &[PathBuf],
    model_name: &str,
    limits: RefuteLimits,
    (ranges, contexts, grid): (Vec<String>, Vec<String>, usize),
    format: LintFormat,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let ranges = match parse_ranges(&ranges) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let opts = sysml_emit::RefuteOptions {
        limits,
        ranges,
        contexts,
        grid,
    };
    let report = match sysml_emit::refute_with(&model, &opts) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_refute_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    if strict && report.status == sysml_emit::RefuteStatus::Refuted {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn trade_options(
    limits: BudgetLimits,
    (ranges, contexts, grid): (Vec<String>, Vec<String>, usize),
) -> Result<sysml_emit::TradeOptions, String> {
    Ok(sysml_emit::TradeOptions {
        limits,
        ranges: parse_ranges(&ranges)?,
        contexts,
        grid,
    })
}

pub(crate) fn cmd_trade_study(
    files: &[PathBuf],
    model_name: &str,
    format: LintFormat,
    limits: BudgetLimits,
    space: (Vec<String>, Vec<String>, usize),
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = match trade_options(limits, space)
        .and_then(|o| sysml_emit::run_trade_study_with(&model, &o))
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_trade_study_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

pub(crate) fn cmd_what_if(
    files: &[PathBuf],
    model_name: &str,
    delta_pct: f64,
    format: LintFormat,
    space: (Vec<String>, Vec<String>, usize),
    pretty: bool,
) -> ExitCode {
    let model = match load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let report = match trade_options(BudgetLimits::default(), space)
        .and_then(|o| sysml_emit::run_what_if_with(&model, delta_pct, &o))
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match format {
        LintFormat::Markdown => print!("{}", render_what_if_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_reconcile(
    kg_path: &Path,
    files: &[PathBuf],
    model_name: &str,
    corpus_dir: Option<&Path>,
    format: LintFormat,
    strict: bool,
    min_entity_coverage: f64,
    pretty: bool,
) -> ExitCode {
    if !(0.0..=100.0).contains(&min_entity_coverage) {
        eprintln!("error: --min-entity-coverage must be between 0 and 100");
        return ExitCode::from(2);
    }
    let kg_raw = match fs::read_to_string(kg_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "error: failed to read KG export '{}': {e}",
                kg_path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let kg: KgExport = match serde_json::from_str(&kg_raw) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("error: invalid KG JSON '{}': {e}", kg_path.display());
            return ExitCode::FAILURE;
        }
    };
    let model = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        lift_sysml_units(&units).model
    } else {
        match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    let report =
        sysml_emit::reconcile_model_with_min_coverage(&model, &kg, corpus_dir, min_entity_coverage);
    match format {
        LintFormat::Markdown => print!("{}", render_reconcile_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    let has_warn = report
        .findings
        .iter()
        .any(|f| f.severity == ReconcileSeverity::Warning);
    if !report.ok || (strict && has_warn) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub(crate) fn cmd_budget(
    files: &[PathBuf],
    model_name: &str,
    format: LintFormat,
    limits: BudgetLimits,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let model = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        lift_sysml_units(&units).model
    } else {
        match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let model = match product_line_cmd::apply_product(model) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    let report = analyze_budgets(&model, &limits);
    match format {
        LintFormat::Markdown => print!("{}", render_budget_markdown(&report)),
        LintFormat::Json => print_json(&report, pretty),
    }
    // Nothing to check at all (every domain `not_applicable`) keeps the exit code it had before:
    // `ok` is false there, so it does not read as a pass, but `--strict` does not start to fail.
    if strict && !report.ok && !overall_not_applicable(&report) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub(crate) fn cmd_blast_radius(
    req: &str,
    files: &[PathBuf],
    model: &str,
    format: &str,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let is_markdown = match format.to_ascii_lowercase().as_str() {
        "json" => false,
        "markdown" | "md" => true,
        other => {
            eprintln!("error: unknown format '{other}' (expected 'json' or 'markdown')");
            return ExitCode::from(2);
        }
    };
    let (label, ir_model) = match load_model(model, files) {
        Ok(v) => v,
        Err(code) => return code,
    };

    let report = compute_blast_radius(label, &ir_model, req);
    if is_markdown {
        let md = render_blast_radius_markdown(&report);
        trace_log::emit_output("markdown", &md);
        print!("{md}");
    } else {
        print_json(&report, pretty);
    }

    if !report.found {
        eprintln!(
            "error: requirement '{}' not found in model '{}'",
            req, report.model
        );
        ExitCode::from(2)
    } else if strict && !report.design_coupled {
        eprintln!(
            "error: requirement '{}' has zero design/test coupling (paper satisfy)",
            req
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

pub(crate) fn cmd_codependence(
    reqs: &[String],
    files: &[PathBuf],
    model: &str,
    delta_pct: f64,
    format: &str,
    pretty: bool,
) -> ExitCode {
    let is_markdown = match format.to_ascii_lowercase().as_str() {
        "json" => false,
        "markdown" | "md" => true,
        other => {
            eprintln!("error: unknown format '{other}' (expected 'json' or 'markdown')");
            return ExitCode::from(2);
        }
    };
    if !delta_pct.is_finite() || delta_pct < 0.0 {
        eprintln!("error: --delta-pct must be a finite non-negative number");
        return ExitCode::from(2);
    }
    let (label, ir_model) = match load_model(model, files) {
        Ok(v) => v,
        Err(code) => return code,
    };

    let report = compute_codependence(label, &ir_model, reqs, delta_pct);
    if is_markdown {
        let md = render_codependence_markdown(&report);
        trace_log::emit_output("markdown", &md);
        print!("{md}");
    } else {
        print_json(&report, pretty);
    }

    if !report.missing_requirements.is_empty() {
        eprintln!(
            "error: requirement(s) not found in model '{}': {}",
            report.model,
            report.missing_requirements.join(", ")
        );
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}
