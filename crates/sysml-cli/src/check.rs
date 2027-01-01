//! `rsysdsl check`: single-command compile -> emit -> audit -> lint loop with 1-line `fix:` hints
//! designed to minimize cognitive load for small LLMs and human engineers.

use serde::Serialize;
use std::path::{Path, PathBuf};

use sysml_analyze::advice::audit_fix;
use sysml_analyze::model_checks::{lint_problems, unused_allowances};
use sysml_analyze::{
    audit_units_with_lib, discover_omg_stdlib, lint_model, AuditFinding, LintFinding, LintReport,
    Severity,
};
use sysml_emit::checks::Allowed;
use sysml_lift::lift_sysml_units;

mod compiler_advice;
mod locate;
mod model_crate;
use model_crate::ModelCrate;

#[derive(Debug, Clone, Serialize)]
pub struct CheckDiagnostic {
    pub stage: String,
    pub severity: Severity,
    pub file: Option<String>,
    pub line: Option<u32>,
    /// What `rsysdsl explain` knows. For an error of the compiler (stage `rustc`), which has no such
    /// code: the line of the model that the message is about.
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
    /// How many gaps the model names (`TBD`): it can be right and still not finished.
    pub open_tbds: usize,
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
        open_tbds: 0,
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
    report.open_tbds = audit.tbd_count;
    report.diagnostics = audit.findings.iter().map(of_audit).collect();
    if !audit.ok {
        locate::attach_rust_locations(&model.dir, &mut report.diagnostics);
        return Ok(report);
    }
    if !skip_lint {
        let lint = lint_model(model.name.replace('-', "_"), &lifted);
        report.stage_reached = "lint".into();
        let allowed = model.allowed(emitter);
        let shown = shown_of_lint(&lint, &allowed);
        report.diagnostics.extend(shown);
        if !lint_problems(&lint, &allowed).is_empty() {
            locate::attach_rust_locations(&model.dir, &mut report.diagnostics);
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
    locate::attach_rust_locations(&model.dir, &mut report.diagnostics);
    Ok(report)
}

/// Compile a Rust model crate and emit its `.sysml` file, returning the emitted path.
pub(crate) fn emit_crate_sysml(crate_dir: &Path) -> Result<std::path::PathBuf, String> {
    let model = ModelCrate::open(crate_dir)?;
    let diags = model.compile()?;
    if !diags.is_empty() {
        let msgs: Vec<_> = diags.iter().map(|d| d.message.as_str()).collect();
        return Err(format!("crate failed to compile:\n{}", msgs.join("\n")));
    }
    let emitter = model
        .emitter
        .as_deref()
        .ok_or_else(|| format!("crate '{}' has no emit binary", model.dir.display()))?;
    let text = model.text_file();
    if let Some(problem) = model.emit(emitter, &text)? {
        return Err(format!("emit failed: {}", problem.message));
    }
    Ok(text)
}

/// Like [`run_check`], plus shared IR behavior checks and optional frozen-package governance
/// against a baseline `.sysml` or `.msysml` model file.
pub fn run_check_with_baseline(
    crate_dir: &Path,
    skip_lint: bool,
    baseline: Option<&Path>,
    freezes: &[String],
) -> Result<CheckReport, String> {
    let mut report = run_check(crate_dir, skip_lint)?;
    let Some(emitted_path) = report.emitted_sysml.clone() else {
        return Ok(report);
    };
    let units = crate::source::read_units_with_std(&[std::path::PathBuf::from(&emitted_path)])?;
    let candidate = lift_sysml_units(&units).model;
    let behavior: Vec<_> = sysml_analyze::check_ir_behavior(&candidate)
        .into_iter()
        .map(of_ir_diag)
        .collect();
    if !behavior.is_empty() {
        report.ok = false;
        report.diagnostics.extend(behavior);
    }
    if let Some(base_path) = baseline {
        let base_units = crate::source::read_units_with_std(&[base_path.to_path_buf()])?;
        let base_model = lift_sysml_units(&base_units).model;
        let frozen_diags: Vec<_> =
            sysml_analyze::check_frozen_packages(&base_model, &candidate, freezes)
                .into_iter()
                .map(of_ir_diag)
                .collect();
        if !frozen_diags.is_empty() {
            report.stage_reached = "freeze".into();
            report.ok = false;
            report.diagnostics.extend(frozen_diags);
        }
    }
    locate::attach_rust_locations(crate_dir, &mut report.diagnostics);
    Ok(report)
}

fn of_ir_diag(d: sysml_analyze::IrDiagnostic) -> CheckDiagnostic {
    let stage = if d.code == "frozen_package" {
        "freeze"
    } else {
        "behavior"
    };
    CheckDiagnostic {
        stage: stage.into(),
        severity: d.severity,
        file: None,
        line: None,
        code: Some(d.code.clone()),
        message: format!("[{}] {}: {}", d.code, d.element, d.message),
        fix: format!("fix: {}", d.suggested_fix),
    }
}

/// What `rsysdsl check` looks at beside the `.msysml` file itself.
pub(crate) struct MsysmlOptions<'a> {
    pub patches: &'a [PathBuf],
    pub baseline: Option<&'a Path>,
    pub freezes: &'a [String],
    pub skip_lint: bool,
    pub no_stdlib: bool,
}

/// Whether the argument stands for text that comes on standard input, not for a file.
pub(crate) fn is_stdin(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// The name of a model text in the findings, and the text.
fn read_model(path: &Path) -> Result<(&Path, String), String> {
    let (name, text) = if is_stdin(path) {
        let name = Path::new("<stdin>");
        (name, std::io::read_to_string(std::io::stdin()))
    } else {
        (path, std::fs::read_to_string(path))
    };
    let text = text.map_err(|e| format!("failed to read '{}': {e}", name.display()))?;
    Ok((name, text))
}

/// Check a `.msysml` file, with patches on it and packages that must not change, without `rustc`.
pub(crate) fn run_check_msysml(
    file: &Path,
    options: &MsysmlOptions<'_>,
) -> Result<CheckReport, String> {
    let mut session = sysml_micro::MicroSession::new();
    let mut sources: Vec<(&Path, String)> = Vec::new();
    let mut diagnostics = Vec::new();
    let mut stage = "micro";
    let mut ok = true;
    let files = std::iter::once(file).chain(options.patches.iter().map(PathBuf::as_path));
    for (i, path) in files.enumerate() {
        let (path, text) = read_model(path)?;
        let is_last = i == options.patches.len();
        let audit = !options.no_stdlib && is_last;
        let micro = crate::source::apply_msysml(&mut session, &text, audit);
        let has_network = sysml_micro::split_net(&text).1.is_some();
        sources.push((path, text));
        diagnostics = micro_diagnostics_to_check(path, &micro, options.skip_lint);
        if micro.stdlib_audited {
            stage = "audit";
        }
        ok = micro.ok;
        if ok && i == 0 {
            let empty = !has_network && is_empty(&session);
            diagnostics.extend(empty.then(|| nothing_in(path)));
            diagnostics.extend(freeze(&mut session, options.freezes));
            ok = diagnostics.iter().all(|d| d.severity != Severity::Error);
        }
        if !ok {
            break;
        }
    }
    if let (true, Some(baseline)) = (ok, options.baseline) {
        let changed = changed_since(baseline, &session, options.freezes)?;
        ok = changed.is_empty();
        diagnostics.extend(changed);
    }
    if diagnostics.iter().any(|d| d.stage == "freeze") {
        stage = "freeze";
    }
    let ok = ok && run_msysml_bfs(&sources, &session, &mut stage, &mut diagnostics);
    let model = session.model();
    Ok(CheckReport {
        ok,
        crate_dir: if is_stdin(file) {
            "<stdin>".into()
        } else {
            file.display().to_string()
        },
        stage_reached: stage.into(),
        emitted_sysml: None,
        readiness: ok.then(|| sysml_analyze::readiness_of(&model)),
        open_tbds: sysml_analyze::collect_tbd_ledger(&model).len(),
        diagnostics,
    })
}

fn is_empty(session: &sysml_micro::MicroSession) -> bool {
    let packages = session.model().packages;
    packages
        .iter()
        .all(|p| p.comes_with_the_tool() || p.members.is_empty())
}

fn nothing_in(file: &Path) -> CheckDiagnostic {
    let mut out = CheckDiagnostic::new(
        "micro",
        Severity::Error,
        "[empty_model] there is no model in the file".into(),
        "fix: write a package: `pkg Name { part Thing { attr mass = 1.0 [kg] } }`".into(),
    );
    out.file = Some(file.display().to_string());
    out.code = Some("empty_model".into());
    out
}

/// Locks the packages; what it returns are the names that no package has.
fn freeze(session: &mut sysml_micro::MicroSession, names: &[String]) -> Vec<CheckDiagnostic> {
    let model = session.model();
    let is_there = |name: &&String| model.packages.iter().any(|p| p.name == **name);
    names
        .iter()
        .filter(is_there)
        .for_each(|n| session.freeze_package(n));
    let unknown = names.iter().filter(|n| !is_there(n));
    unknown
        .map(|name| of_ir_diag(sysml_analyze::no_such_package(name, &model)))
        .collect()
}

/// The packages of `names` that differ from those in the file `baseline`.
fn changed_since(
    baseline: &Path,
    session: &sysml_micro::MicroSession,
    names: &[String],
) -> Result<Vec<CheckDiagnostic>, String> {
    let units = crate::source::read_units_with_std(&[baseline.to_path_buf()])?;
    let before = crate::source::lifted_model(&units)?;
    // Both models from their text, as one written in SysML has no other form.
    let now = lift_sysml_units(&[("now.sysml".into(), session.emit_sysml())]).model;
    let changed = sysml_analyze::check_frozen_packages(&before, &now, names);
    Ok(changed.into_iter().map(of_ir_diag).collect())
}

fn micro_diagnostics_to_check(
    file: &Path,
    report: &sysml_micro::MicroReport,
    skip_lint: bool,
) -> Vec<CheckDiagnostic> {
    let fname = file.display().to_string();
    report
        .diagnostics
        .iter()
        .filter(|d| !(skip_lint && d.code == "lint"))
        .map(|d| {
            let stage = match d.code.as_str() {
                "frozen_package" => "freeze",
                "audit" | "product_audit" => "audit",
                "lint" => "lint",
                _ => "micro",
            };
            CheckDiagnostic {
                stage: stage.into(),
                severity: d.severity,
                file: Some(fname.clone()),
                line: d.line.map(|n| n as u32),
                code: Some(code_of(d)),
                message: format!("[{}] {}: {}", d.code, d.element, d.problem),
                fix: format!("fix: {}", d.fix),
            }
        })
        .collect()
}

/// The code of a finding: `lint` and the audit of products pass on one that stands in the message.
fn code_of(d: &sysml_micro::MicroDiagnostic) -> String {
    let passes_on = matches!(d.code.as_str(), "lint" | "audit" | "product_audit");
    let inner = passes_on.then(|| sysml_ir::codes::leading(&d.problem));
    inner.flatten().map_or(d.code.as_str(), |c| c.id).into()
}

fn run_msysml_bfs(
    sources: &[(&Path, String)],
    session: &sysml_micro::MicroSession,
    stage: &mut &str,
    diagnostics: &mut Vec<CheckDiagnostic>,
) -> bool {
    let machines = sysml_sim::bfs::check_ir_state_machines(&session.sysml_model());
    if !machines.is_empty() {
        *stage = "model-check";
    }
    let unreachable: Vec<_> = machines
        .iter()
        .flat_map(|m| unreachable_states_msysml(sources, m))
        .collect();
    let ok = unreachable.is_empty();
    diagnostics.extend(unreachable);
    ok
}

fn unreachable_states_msysml<'a>(
    sources: &'a [(&Path, String)],
    machine: &'a sysml_sim::bfs::IrStateMachineReport,
) -> impl Iterator<Item = CheckDiagnostic> + use<'a> {
    let (package, name) = (&machine.package, &machine.state_machine);
    let start = machine.initial_state.as_deref().unwrap_or("<initial>");
    machine.unreachable_states.iter().map(move |state| {
        // The last file that has the state: a patch says it anew.
        let place = sources.iter().rev().find_map(|(file, text)| {
            Some((*file, locate::find_msysml_state_line(text, name, state)?))
        });
        CheckDiagnostic {
            stage: "model-check".into(),
            severity: Severity::Error,
            file: place.map(|(file, _)| file.display().to_string()),
            line: place.map(|(_, line)| line),
            code: Some("FSM-UNREACHABLE".into()),
            message: format!(
                "[FSM-UNREACHABLE] {package}::{name}: state `{state}` is unreachable from `{start}`"
            ),
            fix: format!(
                "fix: add a transition reaching `{state}` from `{start}` in `state {name}`, or remove `mode {state}`."
            ),
        }
    })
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
    let mut out = CheckDiagnostic::new(
        "audit",
        f.severity,
        message,
        format!("fix: {}", audit_fix(f)),
    );
    // A rule of the SysML validator has no code of its own.
    out.code = Some(
        sysml_ir::codes::find(&f.rule)
            .map_or("audit", |c| c.id)
            .into(),
    );
    out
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
    out.extend(unused_allowances(lint, allowed).into_iter().map(|p| {
        let fix = format!("fix: {}", p.fix);
        let mut out = CheckDiagnostic::new("lint", Severity::Error, p.what, fix);
        out.code = Some("unused_allowance".into());
        out
    }));
    out
}

fn of_lint(f: &LintFinding) -> CheckDiagnostic {
    let message = format!("[{}] {}: {}", f.code, f.element, f.message);
    let mut out = CheckDiagnostic::new(
        "lint",
        f.severity,
        message,
        format!("fix: {}", f.suggestion),
    );
    out.code = Some(f.code.clone());
    out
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
        let mut d = CheckDiagnostic::new("model-check", Severity::Error, message, fix);
        d.code = Some("FSM-UNREACHABLE".into());
        d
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
        if report.open_tbds > 0 {
            out.push_str(&format!("Open: {} TBD(s)\n", report.open_tbds));
        }
        let to_show = |d: &&CheckDiagnostic| d.stage == "checks" || d.stage == "micro";
        for d in report.diagnostics.iter().filter(to_show) {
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
