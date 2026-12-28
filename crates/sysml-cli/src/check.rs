//! `rsysdsl check`: single-command compile -> emit -> audit -> lint loop with 1-line `fix:` hints
//! designed to minimize cognitive load for small LLMs and human engineers.

use serde::Serialize;
use std::path::Path;

use sysml_analyze::advice::audit_fix;
use sysml_analyze::model_checks::{lint_problems, unused_allowances};
use sysml_analyze::{
    audit_units_with_lib, discover_omg_stdlib, lint_model, AuditFinding, LintFinding, LintReport,
    Severity,
};
use sysml_emit::checks::Allowed;
use sysml_lift::lift_sysml_units;

mod compiler_advice;
mod model_crate;
use model_crate::ModelCrate;

#[derive(Debug, Clone, Serialize)]
pub struct CheckDiagnostic {
    pub stage: String,
    pub severity: Severity,
    pub file: Option<String>,
    pub line: Option<u32>,
    /// The line of the model that the message is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    pub fix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub ok: bool,
    pub crate_dir: String,
    pub stage_reached: String,
    pub emitted_sysml: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<sysml_analyze::ReadinessSummary>,
    pub diagnostics: Vec<CheckDiagnostic>,
}

/// Run the full `cargo check -> emit -> audit -> lint` pipeline on a model crate directory.
pub fn run_check(crate_dir: &Path, skip_lint: bool) -> Result<CheckReport, String> {
    let model = ModelCrate::open(crate_dir)?;
    let mut report = CheckReport {
        ok: false,
        crate_dir: model.dir.display().to_string(),
        stage_reached: "rustc".into(),
        emitted_sysml: None,
        readiness: None,
        diagnostics: model.compile()?,
    };
    let Some(emitter) = &model.emitter else {
        report.ok = report.diagnostics.is_empty();
        return Ok(report);
    };
    if !report.diagnostics.is_empty() {
        return Ok(report);
    }
    let text = model.text_file();
    if let Some(problem) = model.emit(emitter, &text)? {
        report.stage_reached = "emit".into();
        report.diagnostics.push(problem);
        return Ok(report);
    }
    report.emitted_sysml = Some(text.display().to_string());

    let units = crate::source::read_units_with_std(std::slice::from_ref(&text))?;
    let lifted = lift_sysml_units(&units).model;
    let library = discover_omg_stdlib();
    let audit = audit_units_with_lib(&units, &lifted, None, library.as_deref(), true);
    report.stage_reached = "audit".into();
    report.readiness = Some(audit.readiness.clone());
    report.diagnostics = audit.findings.iter().map(of_audit).collect();
    if !audit.ok {
        return Ok(report);
    }
    if !skip_lint {
        let lint = lint_model(model.name.replace('-', "_"), &lifted);
        report.stage_reached = "lint".into();
        let allowed = model.allowed(emitter);
        let shown = shown_of_lint(&lint, &allowed);
        report.diagnostics.extend(shown);
        if !lint_problems(&lint, &allowed).is_empty() {
            return Ok(report);
        }
    }
    let machines = sysml_sim::bfs::check_ir_state_machines(&lifted);
    if !machines.is_empty() {
        report.stage_reached = "model-check".into();
    }
    let unreachable: Vec<_> = machines.iter().flat_map(unreachable_states).collect();
    report.ok = unreachable.is_empty();
    report.diagnostics.extend(unreachable);
    report.diagnostics.extend(model.missing_line());
    Ok(report)
}

impl CheckDiagnostic {
    fn new(stage: &str, severity: Severity, message: String, fix: String) -> Self {
        Self {
            stage: stage.into(),
            severity,
            file: None,
            line: None,
            code: None,
            message,
            fix,
        }
    }
}

fn of_audit(f: &AuditFinding) -> CheckDiagnostic {
    let message = format!("[{}] {}: {}", f.rule, f.element, f.message);
    CheckDiagnostic::new(
        "audit",
        f.severity,
        message,
        format!("fix: {}", audit_fix(f)),
    )
}

/// Lint findings that `check` shows: the warnings, and the one note that is about a wrong run, not about style.
fn asks_the_modeler(f: &LintFinding) -> bool {
    f.severity != Severity::Info || f.code == "skipped_steps"
}

/// What lint has to say to the modeler, without the warnings that the model allows with a reason.
fn shown_of_lint(lint: &LintReport, allowed: &[Allowed<'_>]) -> Vec<CheckDiagnostic> {
    let is_allowed = |f: &LintFinding| {
        let names_it = |a: &Allowed| a.rule == f.code && a.element == f.element;
        f.severity == Severity::Warning && allowed.iter().any(names_it)
    };
    let notes = lint.findings.iter().filter(|f| !is_allowed(f));
    let mut out: Vec<_> = notes.filter(|f| asks_the_modeler(f)).map(of_lint).collect();
    out.extend(
        unused_allowances(lint, allowed).into_iter().map(|p| {
            CheckDiagnostic::new("lint", Severity::Error, p.what, format!("fix: {}", p.fix))
        }),
    );
    out
}

fn of_lint(f: &LintFinding) -> CheckDiagnostic {
    let message = format!("[{}] {}: {}", f.code, f.element, f.message);
    CheckDiagnostic::new(
        "lint",
        f.severity,
        message,
        format!("fix: {}", f.suggestion),
    )
}

/// The states of a machine that no sequence of events leads to.
fn unreachable_states(
    machine: &sysml_sim::bfs::IrStateMachineReport,
) -> impl Iterator<Item = CheckDiagnostic> + use<'_> {
    let (package, name) = (&machine.package, &machine.state_machine);
    let start = machine.initial_state.as_deref().unwrap_or("<initial>");
    machine.unreachable_states.iter().map(move |state| {
        let message = format!(
            "[FSM-UNREACHABLE] {package}::{name}: state `{state}` is unreachable from `{start}`"
        );
        let fix = format!(
            "fix: add a `#[sysml::transition(..., to = {state})]` reaching `{state}` from `{start}` in `{name}`, or remove the unused state variant."
        );
        CheckDiagnostic::new("model-check", Severity::Error, message, fix)
    })
}

pub fn render_check_markdown(report: &CheckReport) -> String {
    let readiness_line = report.readiness.as_ref().map(|r| {
        if r.blockers_for_next_phase.is_empty() {
            format!("Readiness: achieved `{}`\n", r.achieved_phase.as_str())
        } else {
            format!(
                "Readiness: achieved `{}` (next phase blockers: {})\n",
                r.achieved_phase.as_str(),
                r.blockers_for_next_phase.join("; ")
            )
        }
    });
    if report.ok {
        let mut out = format!(
            "PASS `rsysdsl check` ({}, reached `{}`)\nEmitted: {}\n",
            report.crate_dir,
            report.stage_reached,
            report.emitted_sysml.as_deref().unwrap_or("(none)")
        );
        if let Some(line) = readiness_line {
            out.push_str(&line);
        }
        for d in report.diagnostics.iter().filter(|d| d.stage == "checks") {
            out.push_str(&format!("[{}] {}\n   {}\n", d.severity, d.message, d.fix));
        }
        return out;
    }
    let mut out = format!(
        "FAIL `rsysdsl check` at stage `{}` ({} issue(s)):\n",
        report.stage_reached,
        report.diagnostics.len()
    );
    if let Some(line) = readiness_line {
        out.push_str(&line);
    }
    out.push('\n');
    for (i, d) in report.diagnostics.iter().enumerate() {
        let loc = match (&d.file, d.line) {
            (Some(f), Some(l)) => format!("{f}:{l}"),
            (Some(f), None) => f.clone(),
            _ => d.stage.clone(),
        };
        let code = d.code.as_ref().map(|c| format!("   code: `{c}`\n"));
        let code = code.unwrap_or_default();
        out.push_str(&format!(
            "{}. [{} {}] `{loc}` — {}\n{code}   {}\n",
            i + 1,
            d.stage,
            d.severity,
            d.message,
            d.fix
        ));
    }
    out
}

#[cfg(test)]
mod shown_tests {
    use super::{asks_the_modeler, Severity};

    #[test]
    fn check_shows_warnings_and_skipped_steps_but_no_other_notes() {
        let shown = |severity, code: &str| {
            asks_the_modeler(&sysml_analyze::LintFinding {
                code: code.into(),
                severity,
                package: "M".into(),
                element: "Cycle.filling".into(),
                message: String::new(),
                suggestion: String::new(),
            })
        };
        assert!(shown(Severity::Warning, "unreachable_state"));
        assert!(shown(Severity::Info, "skipped_steps"));
        assert!(!shown(Severity::Info, "dead_end_state"));
    }
}
