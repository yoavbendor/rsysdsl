use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use sysml_emit::{
    audit_model_with_lib, audit_units_with_lib, build_safety_report, build_trace_matrix,
    lint_model, render_lint_markdown, render_review_markdown, render_safety_report_markdown,
    render_trace_matrix_csv, render_trace_matrix_markdown, review_model, review_units,
    validate_sysml_units_with_lib, ReviewOptions,
};
use sysml_lift::lift_sysml_units;

use crate::{
    builtin_verification, load_model, print_json, read_units_with_std, resolve_builtin_model,
    resolve_lib_dir, LintFormat, SafetyFormat, TraceFormat,
};

pub(crate) fn cmd_safety_report(
    model_name: &str,
    files: &[PathBuf],
    format: SafetyFormat,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model)
    };

    let report = build_safety_report(label, &model);
    let rendered = match format {
        SafetyFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize safety report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        SafetyFormat::Markdown => render_safety_report_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

pub(crate) fn cmd_tbd(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = match load_model(model_name, files) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let ledger = sysml_emit::tbd_ledger_report(label, &model);
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&ledger)
            } else {
                serde_json::to_string(&ledger)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize TBD ledger: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => sysml_emit::render_tbd_markdown(&ledger),
    };
    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

/// `rsysdsl tbd --baseline <file> --check | --write-baseline`.
pub(crate) fn cmd_tbd_baseline(
    model_name: &str,
    files: &[PathBuf],
    baseline_path: &std::path::Path,
    write: bool,
    pretty: bool,
) -> ExitCode {
    let (label, model) = match load_model(model_name, files) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let current = sysml_emit::tbd_ledger_report(label, &model);
    if write {
        let text = match serde_json::to_string_pretty(&current) {
            Ok(t) => format!("{t}\n"),
            Err(e) => {
                eprintln!("error: failed to serialize TBD baseline: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = fs::write(baseline_path, text) {
            eprintln!("error: failed to write '{}': {e}", baseline_path.display());
            return ExitCode::from(2);
        }
        eprintln!(
            "wrote TBD baseline {} ({} TBD(s))",
            baseline_path.display(),
            current.tbd_count
        );
        print_json(&current, pretty);
        return ExitCode::SUCCESS;
    }
    let baseline: sysml_emit::TbdLedger = match fs::read_to_string(baseline_path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(b) => b,
        Err(e) => {
            eprintln!(
                "error: cannot read TBD baseline '{}': {e} (create it with `rsysdsl tbd --files ... --baseline {} --write-baseline`)",
                baseline_path.display(),
                baseline_path.display()
            );
            return ExitCode::from(2);
        }
    };
    let ratchet = sysml_emit::check_tbd_ratchet(&baseline, &current);
    print_json(&ratchet, pretty);
    if ratchet.ok {
        if !ratchet.resolved_entries.is_empty() {
            eprintln!(
                "note: {} baseline TBD(s) resolved; lower the baseline with --write-baseline to lock that in",
                ratchet.resolved_entries.len()
            );
        }
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "error: TBD count rose above the baseline ({}); new TBDs:",
            ratchet.rose.join(", ")
        );
        for e in &ratchet.new_entries {
            eprintln!(
                "  + {} [{}, resolve by {}]: {}",
                e.element,
                e.kind.as_str(),
                e.resolve_by.as_str(),
                e.reason
            );
        }
        eprintln!(
            "help: resolve them, or raise the baseline deliberately in the same commit: rsysdsl tbd --files ... --baseline {} --write-baseline",
            baseline_path.display()
        );
        ExitCode::from(1)
    }
}

pub(crate) fn cmd_lint(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    strict: bool,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model)
    };

    let report = lint_model(label, &model);
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize lint report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => render_lint_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    if report.summary.error_count > 0 {
        eprintln!(
            "error: lint found {} rule violation(s) (E003/E004) and {} warning(s)",
            report.summary.error_count, report.summary.warning_count
        );
        ExitCode::from(1)
    } else if strict && !report.clean {
        eprintln!(
            "error: lint failed in strict mode with {} warning(s)",
            report.summary.warning_count
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_review(
    model_name: &str,
    files: &[PathBuf],
    format: LintFormat,
    load_stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    maturity: Option<sysml_ir::TbdPhase>,
    ignore: &[String],
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model, raw_units) = if !files.is_empty() {
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model, Some(units))
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        (model_name.to_string(), model, None)
    };

    let opts = ReviewOptions {
        stdlib_path: lib,
        load_stdlib,
        strict,
        maturity,
        ignore_codes: ignore.iter().cloned().collect(),
    };
    let report = match &raw_units {
        Some(units) => review_units(label, units, &model, &opts),
        None => review_model(label, &model, &opts),
    };
    let rendered = match format {
        LintFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize review report: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        LintFormat::Markdown => render_review_markdown(&report),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    if !report.ok {
        eprintln!(
            "error: review verdict is {} ({} error(s), {} warning(s))",
            report.summary.verdict.label(),
            report.summary.errors,
            report.summary.warnings
        );
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cmd_audit(
    model_name: &str,
    files: &[PathBuf],
    with_verify: bool,
    stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    maturity: sysml_ir::TbdPhase,
    pretty: bool,
) -> ExitCode {
    let lib_dir = match resolve_lib_dir(stdlib, lib) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut report = if !files.is_empty() {
        if with_verify {
            eprintln!(
                "error: `--verify` is only supported for executable built-in models, not `--files`"
            );
            return ExitCode::from(2);
        }
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        audit_units_with_lib(&units, &lifted.model, None, lib_dir.as_deref(), strict)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let verification = if with_verify {
            match builtin_verification(model_name) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        } else {
            None
        };
        audit_model_with_lib(
            model_name,
            &model,
            verification.as_ref(),
            lib_dir.as_deref(),
            strict,
        )
    };
    sysml_emit::apply_maturity(&mut report, maturity, strict);
    let v = &report.verification;
    eprintln!(
        "audit: {} open TBDs; requirements: {} pass, {} fail, {} unknown, {} error",
        v.open_tbds,
        v.requirements.pass,
        v.requirements.fail,
        v.requirements.unknown,
        v.requirements.error
    );
    let r = &report.readiness;
    if r.blockers_for_next_phase.is_empty() {
        eprintln!("readiness: achieved `{}`", r.achieved_phase.as_str());
    } else {
        eprintln!(
            "readiness: achieved `{}`; next phase blockers: {}",
            r.achieved_phase.as_str(),
            r.blockers_for_next_phase.join("; ")
        );
    }
    print_json(&report, pretty);
    if report.ok {
        ExitCode::SUCCESS
    } else {
        if !report.overdue_tbds.is_empty() && strict {
            eprintln!(
                "error: {} TBD(s) due by maturity `{}` are still open (see `overdue_tbds`)",
                report.overdue_tbds.len(),
                report.maturity.as_str()
            );
        }
        eprintln!(
            "error: audit failed with {} finding(s)",
            report.findings.len()
        );
        ExitCode::from(1)
    }
}

pub(crate) fn cmd_trace_matrix(
    model_name: &str,
    files: &[PathBuf],
    format: TraceFormat,
    with_verify: bool,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let (label, model, verification) = if !files.is_empty() {
        if with_verify {
            eprintln!(
                "error: `--verify` is only supported for executable built-in models, not `--files`"
            );
            return ExitCode::from(2);
        }
        let units = match read_units_with_std(files) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let lifted = lift_sysml_units(&units);
        if !lifted.parse_errors.is_empty() {
            for err in &lifted.parse_errors {
                eprintln!("parse error: {err}");
            }
            return ExitCode::from(2);
        }
        let label = if files.len() == 1 {
            files[0].display().to_string()
        } else {
            format!("{} files", files.len())
        };
        (label, lifted.model, None)
    } else {
        let model = match resolve_builtin_model(model_name) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let verification = if with_verify {
            match builtin_verification(model_name) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        } else {
            None
        };
        (model_name.to_string(), model, verification)
    };

    let matrix = build_trace_matrix(label, &model, verification.as_ref());
    let rendered = match format {
        TraceFormat::Json => {
            let text = if pretty {
                serde_json::to_string_pretty(&matrix)
            } else {
                serde_json::to_string(&matrix)
            };
            match text {
                Ok(s) => format!("{s}\n"),
                Err(e) => {
                    eprintln!("error: failed to serialize trace matrix: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        TraceFormat::Markdown => render_trace_matrix_markdown(&matrix),
        TraceFormat::Csv => render_trace_matrix_csv(&matrix),
    };

    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &rendered) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{rendered}");
    ExitCode::SUCCESS
}

pub(crate) fn cmd_validate(
    files: &[PathBuf],
    stdlib: bool,
    lib: Option<PathBuf>,
    strict: bool,
    pretty: bool,
) -> ExitCode {
    let units = match read_units_with_std(files) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let lib_dir = match resolve_lib_dir(stdlib, lib) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let report = validate_sysml_units_with_lib(&units, lib_dir.as_deref());
    print_json(&report, pretty);
    let ok = report.valid && (!strict || report.warning_count == 0);
    if ok {
        ExitCode::SUCCESS
    } else if !report.valid {
        eprintln!(
            "error: validation failed with {} error(s)",
            report.error_count
        );
        ExitCode::from(1)
    } else {
        eprintln!(
            "error: strict validation failed with {} warning(s)",
            report.warning_count
        );
        ExitCode::from(1)
    }
}
