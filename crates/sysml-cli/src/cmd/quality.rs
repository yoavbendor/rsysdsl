//! Is the model valid, complete and traced.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sysml_analyze::advice::in_msysml;
use sysml_analyze::{
    audit_model_with_lib, audit_units_with_lib, build_safety_report, build_trace_matrix,
    check_tbd_ratchet, discover_omg_stdlib, lint_model, render_lint_markdown,
    render_review_markdown, render_safety_report_markdown, render_tbd_markdown,
    render_trace_matrix_csv, render_trace_matrix_markdown, review_model, review_units,
    tbd_ledger_report, validate_sysml_units_with_lib, AuditReport, ReviewOptions, TbdLedger,
};
use sysml_lift::lift_sysml_units;

use super::{requirements, CliPhase};
use crate::output::{exit, print_json, show, show_table, write_file, Format, Outcome, TableFormat};
use crate::source::{read_units_with_std, Source};
use crate::tool::Tool;

/// The folder of the OMG standard library, if a command shall resolve names in it.
fn library(stdlib: bool, lib: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    match lib {
        Some(dir) if dir.is_dir() => Ok(Some(dir)),
        Some(dir) => Err(format!(
            "standard library path '{}' does not exist or is not a directory",
            dir.display()
        )),
        None if stdlib => discover_omg_stdlib().map(Some).ok_or_else(|| {
            "OMG standard library (`sysml.library`) could not be auto-discovered; pass `--lib <PATH>` or set `SYSML_LIBRARY_DIR`".into()
        }),
        None => Ok(None),
    }
}

#[derive(clap::Args)]
pub(crate) struct SafetyReportArgs {
    #[command(flatten)]
    source: Source,

    /// Output format: json or markdown.
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Optional file path to write the rendered report.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_safety_report(a: SafetyReportArgs, tool: &Tool) -> Outcome {
    let loaded = a.source.load(tool)?;
    let report = build_safety_report(loaded.label, &loaded.model);
    let output = a.output.as_deref();
    show(
        &report,
        a.format,
        render_safety_report_markdown,
        output,
        tool.pretty,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct TbdArgs {
    #[command(flatten)]
    source: Source,

    /// Output format: json or markdown.
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Optional file path to write the rendered ledger.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// TBD baseline JSON (a ledger written by `--write-baseline`), used by `--check`.
    #[arg(long)]
    baseline: Option<PathBuf>,

    /// Ratchet: exit 1 if the TBD count (total or any kind) rose above `--baseline`, printing
    /// the new entries. Raising the baseline must be a deliberate change in the same commit.
    #[arg(long, requires = "baseline")]
    check: bool,

    /// Write the current ledger to `--baseline` (creates or overwrites it).
    #[arg(long, requires = "baseline", conflicts_with = "check")]
    write_baseline: bool,
}

pub(crate) fn cmd_tbd(a: TbdArgs, tool: &Tool) -> Outcome {
    let loaded = a.source.load(tool)?;
    let ledger = tbd_ledger_report(loaded.label, &loaded.model);
    match &a.baseline {
        Some(file) if a.write_baseline => write_tbd_baseline(&ledger, file, tool.pretty),
        Some(file) if a.check => check_tbd_baseline(&ledger, file, tool.pretty),
        _ => {
            show(
                &ledger,
                a.format,
                render_tbd_markdown,
                a.output.as_deref(),
                tool.pretty,
            )?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn write_tbd_baseline(ledger: &TbdLedger, file: &Path, pretty: bool) -> Outcome {
    let text = serde_json::to_string_pretty(ledger).expect("ledgers serialize");
    write_file(file, &(text + "\n"))?;
    let (file, count) = (file.display(), ledger.tbd_count);
    eprintln!("wrote TBD baseline {file} ({count} TBD(s))");
    print_json(ledger, pretty);
    Ok(ExitCode::SUCCESS)
}

/// The count of open TBDs may only fall.
fn check_tbd_baseline(ledger: &TbdLedger, file: &Path, pretty: bool) -> Outcome {
    let text = fs::read_to_string(file).map_err(|e| e.to_string());
    let baseline = text.and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
    let file = file.display();
    let baseline: TbdLedger = baseline.map_err(|e| {
        format!(
            "cannot read TBD baseline '{file}': {e} (create it with `rsysdsl tbd --files ... --baseline {file} --write-baseline`)"
        )
    })?;
    let ratchet = check_tbd_ratchet(&baseline, ledger);
    print_json(&ratchet, pretty);
    if ratchet.ok {
        if !ratchet.resolved_entries.is_empty() {
            eprintln!(
                "note: {} baseline TBD(s) resolved; lower the baseline with --write-baseline to lock that in",
                ratchet.resolved_entries.len()
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    let rose = ratchet.rose.join(", ");
    eprintln!("error: TBD count rose above the baseline ({rose}); new TBDs:");
    for e in &ratchet.new_entries {
        let (kind, by) = (e.kind.as_str(), e.resolve_by.as_str());
        eprintln!("  + {} [{kind}, resolve by {by}]: {}", e.element, e.reason);
    }
    eprintln!(
        "help: resolve them, or raise the baseline deliberately in the same commit: rsysdsl tbd --files ... --baseline {file} --write-baseline"
    );
    Ok(exit(false))
}

#[derive(clap::Args)]
pub(crate) struct LintArgs {
    #[command(flatten)]
    source: Source,

    /// Output format: json or markdown.
    #[arg(long, value_enum, default_value = "json")]
    format: Format,

    /// Fail with exit code 1 if any lint warnings are detected (`!report.clean`). Rule
    /// violations (`E003` / `E004`, SW/HW execution rules) always exit 1.
    #[arg(long)]
    strict: bool,

    /// Optional file path to write the rendered lint report.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_lint(a: LintArgs, tool: &Tool) -> Outcome {
    let loaded = a.source.load(tool)?;
    let mut report = lint_model(loaded.label, &loaded.model);
    if a.source.is_msysml() {
        for f in &mut report.findings {
            f.suggestion = in_msysml(&f.code, &f.suggestion);
        }
    }
    show(
        &report,
        a.format,
        render_lint_markdown,
        a.output.as_deref(),
        tool.pretty,
    )?;
    let (errors, warnings) = (report.summary.error_count, report.summary.warning_count);
    if errors > 0 {
        eprintln!(
            "error: lint found {errors} rule violation(s) (E003/E004) and {warnings} warning(s)"
        );
        return Ok(exit(false));
    }
    if a.strict && !report.clean {
        eprintln!("error: lint failed in strict mode with {warnings} warning(s)");
        return Ok(exit(false));
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct ReviewArgs {
    #[command(flatten)]
    source: Source,

    /// Review the requirements of one `.msysml` file, which needs no design yet: contradictions,
    /// copies, and what cannot be tested or traced.
    #[arg(long, conflicts_with_all = ["model", "stdlib", "no_stdlib", "lib", "maturity"])]
    requirements: bool,

    /// Output format: markdown or json.
    #[arg(long, value_enum, default_value = "markdown")]
    format: Format,

    /// Auto-discover and load the official OMG Standard Library (`sysml.library`) (enabled by default; accepted for CLI compatibility).
    #[arg(long)]
    stdlib: bool,

    /// Skip loading the OMG Standard Library (`sysml.library`).
    #[arg(long)]
    no_stdlib: bool,

    /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
    #[arg(long)]
    lib: Option<PathBuf>,

    /// Fail with exit code 1 if any warnings are detected (`NEEDS_FIXES` or `FAIL`).
    #[arg(long)]
    strict: bool,

    /// Optional design maturity phase (`concept`, `preliminary`, `detailed`, `release`) for overdue-TBD gating.
    #[arg(long, value_enum)]
    maturity: Option<CliPhase>,

    /// Comma-separated rule codes to suppress (e.g. `missing_doc,unverified_requirement`).
    #[arg(long, value_delimiter = ',')]
    ignore: Vec<String>,

    /// Optional file path to write the rendered review dossier.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_review(a: ReviewArgs, tool: &Tool) -> Outcome {
    if a.requirements {
        let options = requirements::Options {
            is_strict: a.strict,
            ignored: &a.ignore,
            format: a.format,
            output: a.output.as_deref(),
            pretty: tool.pretty,
        };
        return requirements::review(&a.source.files(), &options);
    }
    let loaded = a.source.load(tool)?;
    let opts = ReviewOptions {
        stdlib_path: a.lib,
        load_stdlib: !a.no_stdlib,
        strict: a.strict,
        maturity: a.maturity.map(Into::into),
        ignore_codes: a.ignore.into_iter().collect(),
    };
    let mut report = match &loaded.units {
        Some(units) => review_units(loaded.label, units, &loaded.model, &opts),
        None => review_model(loaded.label, &loaded.model, &opts),
    };
    if a.source.is_msysml() {
        for f in &mut report.findings {
            f.fix = in_msysml(&f.code, &f.fix);
        }
    }
    show(
        &report,
        a.format,
        render_review_markdown,
        a.output.as_deref(),
        tool.pretty,
    )?;
    if !report.ok {
        let s = &report.summary;
        let (verdict, errors, warnings) = (s.verdict.label(), s.errors, s.warnings);
        eprintln!("error: review verdict is {verdict} ({errors} error(s), {warnings} warning(s))");
    }
    Ok(exit(report.ok))
}

#[derive(clap::Args)]
pub(crate) struct AuditArgs {
    #[command(flatten)]
    source: Source,

    /// Also run executable verification and require PASS verdicts for all constrained requirements.
    #[arg(long)]
    verify: bool,

    /// Auto-discover and load the official OMG Standard Library (`sysml.library`).
    #[arg(long)]
    stdlib: bool,

    /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
    #[arg(long)]
    lib: Option<PathBuf>,

    /// Fail with exit code 1 if any Open-MBEE validation warnings are emitted (and if any
    /// TBD is overdue at `--maturity`).
    #[arg(long)]
    strict: bool,

    /// Design maturity: every TBD whose `resolve_by` is at or before this phase is overdue
    /// (an error in `--strict`). `release` therefore allows no TBDs.
    #[arg(long, value_enum, default_value = "concept")]
    maturity: CliPhase,
}

pub(crate) fn cmd_audit(a: AuditArgs, tool: &Tool) -> Outcome {
    let lib = library(a.stdlib, a.lib)?;
    let verification = a.verify.then(|| a.source.verification(tool)).transpose()?;
    // A file that cannot be read in full is a finding of the audit.
    let mut report = match a.source.units()? {
        Some(units) => {
            let model = lift_sysml_units(&units).model;
            audit_units_with_lib(&units, &model, None, lib.as_deref(), a.strict)
        }
        None => {
            let loaded = a.source.load(tool)?;
            let (name, results) = (&loaded.label, verification.as_ref());
            audit_model_with_lib(name, &loaded.model, results, lib.as_deref(), a.strict)
        }
    };
    sysml_analyze::apply_maturity(&mut report, a.maturity.into(), a.strict);
    tell_audit(&report);
    print_json(&report, tool.pretty);
    if !report.ok {
        if !report.overdue_tbds.is_empty() && a.strict {
            let (count, phase) = (report.overdue_tbds.len(), report.maturity.as_str());
            eprintln!(
                "error: {count} TBD(s) due by maturity `{phase}` are still open (see `overdue_tbds`)"
            );
        }
        let findings = report.findings.len();
        eprintln!("error: audit failed with {findings} finding(s)");
    }
    Ok(exit(report.ok))
}

/// What a clean audit has not verified, and what is missing for the next phase.
fn tell_audit(report: &AuditReport) {
    let (tbds, r) = (
        report.verification.open_tbds,
        &report.verification.requirements,
    );
    eprintln!(
        "audit: {tbds} open TBDs; requirements: {} pass, {} fail, {} unknown, {} error",
        r.pass, r.fail, r.unknown, r.error
    );
    let (phase, blockers) = (
        report.readiness.achieved_phase.as_str(),
        &report.readiness.blockers_for_next_phase,
    );
    match blockers.is_empty() {
        true => eprintln!("readiness: achieved `{phase}`"),
        false => eprintln!(
            "readiness: achieved `{phase}`; next phase blockers: {}",
            blockers.join("; ")
        ),
    }
}

#[derive(clap::Args)]
pub(crate) struct TraceMatrixArgs {
    #[command(flatten)]
    source: Source,

    /// Output format: json, markdown, or csv.
    #[arg(long, value_enum, default_value = "json")]
    format: TableFormat,

    /// Run executable verification on the built-in model and populate pass/fail verdicts & evidence.
    #[arg(long)]
    verify: bool,

    /// Optional file path to write the rendered traceability matrix.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_trace_matrix(a: TraceMatrixArgs, tool: &Tool) -> Outcome {
    let verification = a.verify.then(|| a.source.verification(tool)).transpose()?;
    let loaded = a.source.load(tool)?;
    let matrix = build_trace_matrix(loaded.label, &loaded.model, verification.as_ref());
    let texts = (
        render_trace_matrix_markdown as _,
        render_trace_matrix_csv as _,
    );
    show_table(&matrix, a.format, texts, a.output.as_deref(), tool.pretty)?;
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct ValidateArgs {
    /// Input `.sysml` file paths.
    #[arg(required = true)]
    files: Vec<PathBuf>,

    /// Auto-discover and load the official OMG Standard Library (`sysml.library`).
    #[arg(long)]
    stdlib: bool,

    /// Explicit path to the OMG Standard Library (`sysml.library`) directory.
    #[arg(long)]
    lib: Option<PathBuf>,

    /// Fail with exit code 1 if any Open-MBEE validation warnings are emitted.
    #[arg(long)]
    strict: bool,
}

pub(crate) fn cmd_validate(a: ValidateArgs, tool: &Tool) -> Outcome {
    let units = read_units_with_std(&a.files)?;
    let lib = library(a.stdlib, a.lib)?;
    let report = validate_sysml_units_with_lib(&units, lib.as_deref());
    print_json(&report, tool.pretty);
    let (errors, warnings) = (report.error_count, report.warning_count);
    if !report.valid {
        eprintln!("error: validation failed with {errors} error(s)");
        return Ok(exit(false));
    }
    if a.strict && warnings > 0 {
        eprintln!("error: strict validation failed with {warnings} warning(s)");
        return Ok(exit(false));
    }
    Ok(ExitCode::SUCCESS)
}
