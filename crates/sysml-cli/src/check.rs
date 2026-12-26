//! `rsysdsl check`: single-command compile -> emit -> audit -> lint loop with 1-line `fix:` hints
//! designed to minimize cognitive load for small LLMs and human engineers.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sysml_analyze::review::audit_rule_fix;
use sysml_analyze::{
    audit_units_with_lib, discover_omg_stdlib, lint_model, AuditFinding, Severity,
};
use sysml_lift::lift_sysml_units;

#[derive(Debug, Clone, Serialize)]
pub struct CheckDiagnostic {
    pub stage: String,
    pub severity: Severity,
    pub file: Option<String>,
    pub line: Option<u32>,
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

/// Translate raw `rustc` / proc-macro error text into a concise, actionable 1-line `fix:` hint.
pub fn suggest_rustc_fix(message: &str, rendered: &str) -> String {
    let combined = format!("{message}\n{rendered}");
    if combined.contains("expected `&Conjugated<") && combined.contains("found `&") {
        if combined.contains("found `&Conjugated<") {
            return "fix: incompatible port types in #[sysml::connect] — both endpoints must use the same port type (Port <-> Conjugated<Port>).".into();
        }
        return "fix: port polarity mismatch — wrap the receiving port field in Conjugated<YourPort>, or swap from/to in #[sysml::connect].".into();
    }
    if combined.contains("found `&Conjugated<") && combined.contains("expected `&") {
        return "fix: port polarity mismatch — `from` must be the un-conjugated output port and `to` must be `Conjugated<Port>`.".into();
    }
    if combined.contains("assert_interface_connect_core")
        || combined.contains("assert_ports_connect_core")
    {
        return "fix: check #[sysml::connect] endpoints — `from` and `to` must match the interface's EndA (Port) and EndB (Conjugated<Port>).".into();
    }
    if combined.contains("no field `") {
        return "fix: unknown subsystem or port field name — check exact snake_case field names on the assembly and child part structs.".into();
    }
    if combined.contains("AsilDecomposable") {
        return "fix: invalid ISO 26262 ASIL split — valid splits: AsilD -> (B,B)|(C,A)|(D,QM), AsilC -> (B,A)|(C,QM), AsilB -> (A,A)|(B,QM).".into();
    }
    if combined.contains("IndependentFrom") {
        return "fix: add #[sysml::independent(PartA, PartB)] on the parent assembly struct."
            .into();
    }
    if combined.contains("Specializes<") || combined.contains("Specializes`") {
        return "fix: add #[sysml::specializes(BasePart)] on the subtype struct (or match the base type of #[sysml::variation(of = ...)]).".into();
    }
    if combined.contains("must declare one of:") || combined.contains("unit =") {
        return "fix: add `unit = \"<SI>\"` (e.g. \"W\", \"V\", \"s\", \"kg\", \"K\"), `dimensionless`, or `tbd_unit = \"reason\"` to this #[sysml::attr].".into();
    }
    if combined.contains("dimension mismatch") {
        return "fix: align SI units on both sides of the comparison/arithmetic operator so their dimensions match.".into();
    }
    if combined.contains("unannotated `struct`") || combined.contains("unannotated `enum`") {
        return "fix: annotate every struct/enum inside #[sysml::package] with #[sysml::item], #[sysml::port], #[sysml::interface], #[sysml::part], #[sysml::requirement], or #[sysml::state].".into();
    }
    if combined.contains("forbidden inside #[sysml::package]")
        || combined.contains("semantic leakage")
    {
        return "fix: remove raw Rust fn/impl/static from #[sysml::package]; use #[sysml::calc] pub fn for pure formulas or move helpers to #[cfg(test)].".into();
    }
    if combined.contains("PortConnectable<") {
        return "fix: interface endpoints must connect the SAME port type (`pub src: MyPort` and `pub dst: Conjugated<MyPort>`), never two different port types.".into();
    }
    if combined.contains("must declare two `end` port fields") {
        return "fix: every concrete #[sysml::interface] must have EXACTLY two #[sysml::end] fields (`src: MyPort` and `dst: Conjugated<MyPort>`); do not model subsystems as interfaces.".into();
    }
    if combined.contains("SysmlItemCore") {
        return "fix: port fields (#[sysml::out_item]/#[sysml::in_item]) MUST be a #[sysml::item] struct, never Quantity<f64> or f64.".into();
    }
    if combined.contains("cannot find type `") || combined.contains("cannot find value `") {
        return "fix: import the missing type/item with `use super::<layer>::*;` (Rust) and `#[sysml::import(\"<Pkg>::*\")]` (SysML).".into();
    }
    "fix: inspect the compiler error at the file/line above (see MINI_SKILL.md or ERRORS.md)."
        .into()
}

/// Discover the emit binary name and package name from a crate's `Cargo.toml`.
pub fn parse_cargo_emit_info(cargo_toml: &str) -> (String, Option<String>) {
    let mut pkg_name = String::from("model");
    let mut emit_bin: Option<String> = None;
    let mut section = "";
    for raw in cargo_toml.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if let Some(rest) = line.strip_prefix("name") {
            if let Some(val) = rest.trim_start().strip_prefix('=') {
                let val = val.trim().trim_matches('"').trim_matches('\'');
                if section == "[package]" {
                    pkg_name = val.to_string();
                } else if section == "[[bin]]"
                    && (val == "emit" || val.starts_with("emit-") || val.starts_with("emit_"))
                {
                    emit_bin = Some(val.to_string());
                }
            }
        }
    }
    (pkg_name, emit_bin)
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
        let shown = lint.findings.iter().filter(|f| asks_the_modeler(f));
        report.diagnostics.extend(shown.map(of_lint));
        if !lint.clean {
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
    Ok(report)
}

impl CheckDiagnostic {
    fn new(stage: &str, severity: Severity, message: String, fix: String) -> Self {
        Self {
            stage: stage.into(),
            severity,
            file: None,
            line: None,
            message,
            fix,
        }
    }
}

/// The crate of a model.
struct ModelCrate {
    dir: PathBuf,
    name: String,
    /// The program in it that writes the SysML.
    emitter: Option<String>,
}

impl ModelCrate {
    fn open(dir: &Path) -> Result<Self, String> {
        let path = fs::canonicalize(dir);
        let dir = path.map_err(|e| format!("cannot access '{}': {e}", dir.display()))?;
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            return Err(format!(
                "no Cargo.toml found in '{}' (pass the model crate directory, e.g. `rsysdsl check ~/my_sys/my_model`)",
                dir.display()
            ));
        }
        let text = fs::read_to_string(&manifest);
        let text = text.map_err(|e| format!("failed to read '{}': {e}", manifest.display()))?;
        let (name, declared) = parse_cargo_emit_info(&text);
        let has_usual = dir.join("src/bin/emit.rs").is_file();
        let emitter = declared.or_else(|| has_usual.then(|| "emit".to_string()));
        Ok(Self { dir, name, emitter })
    }

    fn cargo(&self, command: &[&str]) -> Command {
        let mut cargo = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
        cargo.args(command).arg("--manifest-path");
        cargo.arg(self.dir.join("Cargo.toml"));
        cargo
    }

    /// Compiles the model. Returns what is wrong with it.
    fn compile(&self) -> Result<Vec<CheckDiagnostic>, String> {
        let mut cargo = self.cargo(&["check"]);
        cargo.args(["--message-format=json", "--color=never"]);
        let run = cargo.output();
        let run = run.map_err(|e| format!("failed to invoke cargo check: {e}"))?;
        if run.status.success() {
            return Ok(Vec::new());
        }
        let messages = String::from_utf8_lossy(&run.stdout);
        let mut out: Vec<_> = messages.lines().filter_map(compiler_error).collect();
        if out.is_empty() {
            let text = String::from_utf8_lossy(&run.stderr);
            let message = match text.trim() {
                "" => "cargo check failed",
                text => text,
            };
            let fix = "fix: run `cargo check` inside the crate directory to inspect build setup.";
            let severity = Severity::Error;
            out.push(CheckDiagnostic::new(
                "rustc",
                severity,
                message.into(),
                fix.into(),
            ));
        }
        Ok(out)
    }

    fn text_file(&self) -> PathBuf {
        let name = self.name.replace('-', "_");
        self.dir.join("target").join(format!("{name}.sysml"))
    }

    /// Lets the model write itself to `file`. Returns what went wrong, if anything did.
    fn emit(&self, emitter: &str, file: &Path) -> Result<Option<CheckDiagnostic>, String> {
        if let Some(parent) = file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut cargo = self.cargo(&["run", "-q"]);
        cargo.args(["--bin", emitter, "--", "-o"]);
        let run = cargo.arg(file).arg("--omit-std").output();
        let run = run.map_err(|e| format!("failed to invoke emit binary `{emitter}`: {e}"))?;
        if run.status.success() {
            return Ok(None);
        }
        let message = String::from_utf8_lossy(&run.stderr).trim().to_string();
        let fix =
            format!("fix: verify `{emitter}` builds and writes valid SysML via build_model().");
        Ok(Some(CheckDiagnostic {
            file: Some("src/bin/emit.rs".into()),
            ..CheckDiagnostic::new("emit", Severity::Error, message, fix)
        }))
    }
}

/// The error in a line of the JSON that cargo writes.
fn compiler_error(line: &str) -> Option<CheckDiagnostic> {
    let line: serde_json::Value = serde_json::from_str(line).ok()?;
    let error = &line["message"];
    if line["reason"] != "compiler-message" || error["level"] != "error" {
        return None;
    }
    let message = error["message"].as_str().unwrap_or("compiler error");
    if message.starts_with("aborting due to") || message.starts_with("could not compile") {
        return None;
    }
    let spans = error["spans"].as_array().map_or(&[][..], Vec::as_slice);
    let primary = spans.iter().find(|s| s["is_primary"] == true);
    let at = primary.or(spans.first());
    let fix = suggest_rustc_fix(message, error["rendered"].as_str().unwrap_or(""));
    Some(CheckDiagnostic {
        file: at.and_then(|s| Some(s["file_name"].as_str()?.to_string())),
        line: at.and_then(|s| Some(s["line_start"].as_u64()? as u32)),
        ..CheckDiagnostic::new("rustc", Severity::Error, message.into(), fix)
    })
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
fn asks_the_modeler(f: &sysml_analyze::LintFinding) -> bool {
    f.severity != Severity::Info || f.code == "skipped_steps"
}

fn of_lint(f: &sysml_analyze::LintFinding) -> CheckDiagnostic {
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
        out.push_str(&format!(
            "{}. [{} {}] `{}` — {}\n   {}\n",
            i + 1,
            d.stage,
            d.severity,
            loc,
            d.message,
            d.fix
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_polarity_and_asil_and_unit_errors() {
        assert!(suggest_rustc_fix(
            "mismatched types",
            "expected `&Conjugated<ThermalPort>`, found `&ThermalPort`"
        )
        .contains("Conjugated<YourPort>"));

        assert!(suggest_rustc_fix(
            "the trait bound `AsilD: AsilDecomposable<AsilB, AsilA>` is not satisfied",
            ""
        )
        .contains("ISO 26262 ASIL split"));

        assert!(suggest_rustc_fix(
            "numeric #[sysml::attr] `power` must declare one of: unit = ...",
            ""
        )
        .contains("unit ="));

        assert!(suggest_rustc_fix(
            "unannotated `struct` is forbidden inside `#[sysml::package]`",
            ""
        )
        .contains("#[sysml::item]"));

        assert!(suggest_rustc_fix(
            "the trait bound `sysml_dsl::Quantity: SysmlItemCore` is not satisfied",
            ""
        )
        .contains("#[sysml::item]"));

        assert!(suggest_rustc_fix(
            "the trait bound `types::CommandPort: PortConnectable<StatusPort>` is not satisfied",
            ""
        )
        .contains("SAME port type"));

        assert!(suggest_rustc_fix(
            "#[sysml::interface] struct must declare two `end` port fields",
            ""
        )
        .contains("EXACTLY two #[sysml::end]"));
    }

    #[test]
    fn parses_emit_bin_name_from_cargo_toml() {
        let toml = r#"
[package]
name = "solar-pump"

[[bin]]
name = "emit-solar-pump"
path = "src/bin/emit.rs"
"#;
        let (pkg, bin) = parse_cargo_emit_info(toml);
        assert_eq!(pkg, "solar-pump");
        assert_eq!(bin.as_deref(), Some("emit-solar-pump"));
    }
}

/// What to do about one finding of the audit.
fn audit_fix(f: &AuditFinding) -> String {
    // The element is `<id> (<name>)`.
    let requirement = f.element.trim_end_matches(')').split_once(" (");
    if let ("orphan-requirement", Some((id, name))) = (f.rule.as_str(), requirement) {
        return format!(
            "add `#[sysml::satisfy(req = {name}, id = \"{id}\")]` on the realizing #[sysml::part]."
        );
    }
    if let Some((_, fix)) = audit_rule_fix(&f.rule) {
        return fix.to_string();
    }
    let hint = snake_redefines_hint(&f.message)
        .or_else(|| redefines_type_hint(&f.message))
        .or_else(|| taken_name_hint(&f.message));
    hint.unwrap_or_else(|| match f.severity {
        Severity::Error => "check imports (`#[sysml::import(\"SI::*\")]`, `ScalarValues::*`) and package layer order.".into(),
        _ => "resolve OMG stdlib warning (use `#[sysml::port(redefines)]` when reusing inherited ports).".into(),
    })
}

/// `redefines = "hull_thickness"` passes the compile-time ancestor check (which accepts both the
/// Rust and the SysML field name) but is emitted verbatim, so the strict audit reports an
/// unresolved reference. Point at the emitted camelCase name instead of imports.
fn snake_redefines_hint(message: &str) -> Option<String> {
    let rest = message.split("unresolved reference `").nth(1)?;
    let name = rest.split('`').next()?;
    if !name.contains('_') || name.contains("::") || name.contains('.') {
        return None;
    }
    let mut camel = String::new();
    let mut up = false;
    for ch in name.chars() {
        if ch == '_' {
            up = !camel.is_empty();
        } else if up {
            camel.extend(ch.to_uppercase());
            up = false;
        } else {
            camel.push(ch);
        }
    }
    Some(format!(
        "`{name}` looks like a Rust field name; if it is a `redefines = \"...\"` target, use the emitted SysML name `redefines = \"{camel}\"` (inherited features are emitted in camelCase)."
    ))
}

/// Hint for "feature redefines `x` but none of its declared types conform to the target's type `T`":
/// the new type must specialize the old one.
fn redefines_type_hint(message: &str) -> Option<String> {
    let rest = message
        .split("none of its declared types conform to the target's type `")
        .nth(1)?;
    let target = rest.split('`').next()?;
    let feature = message
        .split("redefines `")
        .nth(1)
        .and_then(|r| r.split('`').next())
        .unwrap_or("it");
    Some(format!(
        "a redefinition of `{feature}` must keep its type or narrow it: make the new type specialize `{target}` \
         (`#[sysml::specializes({target})]`, or `#[sysml::module(variant_of = {target})]` in a product line), or type \
         the original usage by an abstract base both specialize; otherwise declare a new usage instead of redefining."
    ))
}

/// Hint for a name that the element inherits from the SysML library, such as a state called `Done`.
fn taken_name_hint(message: &str) -> Option<String> {
    let (before, after) = message.split_once("` duplicates the inherited member name from `")?;
    let name = before.rsplit('`').next()?;
    let owner = after.split('`').next()?;
    let example = match name {
        "done" => " (`Finished`)",
        "start" => " (`Starting`)",
        _ => "",
    };
    Some(format!(
        "`{name}` is taken: every element of this kind already has a `{name}` from the SysML library's `{owner}`. Give yours another name{example}."
    ))
}

#[cfg(test)]
mod advice_tests {
    use super::{asks_the_modeler, audit_fix, redefines_type_hint, AuditFinding, Severity};

    #[test]
    fn a_state_named_done_is_told_to_take_another_name() {
        let fix = audit_fix(&AuditFinding {
            rule: "openmbee:strict-warning:semantics".into(),
            severity: Severity::Error,
            element: "m.sysml:5:15".into(),
            message: "`done` duplicates the inherited member name from `StateAction` — redefine it (`:>>`) or rename it [validateNamespaceDistinguishibility]".into(),
        });
        assert!(
            fix.contains("`done` is taken") && fix.contains("`Finished`"),
            "{fix}"
        );
    }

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

    #[test]
    fn a_missing_satisfy_can_be_copied_from_the_advice() {
        let fix = audit_fix(&AuditFinding {
            rule: "orphan-requirement".into(),
            severity: Severity::Error,
            element: "SYS-REQ-001 (MaxMass)".into(),
            message: String::new(),
        });
        let line = "`#[sysml::satisfy(req = MaxMass, id = \"SYS-REQ-001\")]`";
        assert!(fix.contains(line), "{fix}");
    }

    #[test]
    fn names_the_target_type() {
        let m = "file.sysml:105:44: feature redefines `processor` but none of its declared types conform to the target's type `Stm32Processor`";
        let h = redefines_type_hint(m).unwrap();
        assert!(
            h.contains("specialize `Stm32Processor`") && h.contains("`processor`"),
            "{h}"
        );
        assert!(redefines_type_hint("unresolved reference `x`").is_none());
    }
}

#[cfg(test)]
mod snake_redefines_hint_tests {
    use super::snake_redefines_hint;

    #[test]
    fn suggests_camel_case_for_snake_reference() {
        let hint = snake_redefines_hint("[openmbee:strict-warning:model_ref] x.sysml:211:23: unresolved reference `hull_thickness`").unwrap();
        assert!(hint.contains("redefines = \"hullThickness\""), "{hint}");
        assert!(snake_redefines_hint("unresolved reference `Mass`").is_none());
        assert!(snake_redefines_hint("unresolved reference `SI::kg`").is_none());
    }
}
