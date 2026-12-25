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
    let dir = fs::canonicalize(crate_dir)
        .map_err(|e| format!("cannot access '{}': {e}", crate_dir.display()))?;
    let manifest = dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Err(format!(
            "no Cargo.toml found in '{}' (pass the model crate directory, e.g. `rsysdsl check ~/my_sys/my_model`)",
            dir.display()
        ));
    }
    let cargo_toml = fs::read_to_string(&manifest)
        .map_err(|e| format!("failed to read '{}': {e}", manifest.display()))?;
    let (pkg_name, declared_bin) = parse_cargo_emit_info(&cargo_toml);
    let bin_name = declared_bin.or_else(|| {
        if dir.join("src/bin/emit.rs").is_file() {
            Some("emit".to_string())
        } else {
            None
        }
    });

    // Stage 1: cargo check --message-format=json
    let cargo_bin = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let check_out = Command::new(&cargo_bin)
        .args(["check", "--manifest-path"])
        .arg(&manifest)
        .args(["--message-format=json", "--color=never"])
        .output()
        .map_err(|e| format!("failed to invoke cargo check: {e}"))?;

    if !check_out.status.success() {
        let mut diagnostics = Vec::new();
        for line in String::from_utf8_lossy(&check_out.stdout).lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if v.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
                continue;
            }
            let Some(msg_obj) = v.get("message") else {
                continue;
            };
            if msg_obj.get("level").and_then(|l| l.as_str()) != Some("error") {
                continue;
            }
            let msg = msg_obj
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("compiler error");
            if msg.starts_with("aborting due to") || msg.starts_with("could not compile") {
                continue;
            }
            let rendered = msg_obj
                .get("rendered")
                .and_then(|r| r.as_str())
                .unwrap_or("");
            let primary = msg_obj
                .get("spans")
                .and_then(|s| s.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|sp| sp.get("is_primary").and_then(|b| b.as_bool()) == Some(true))
                        .or_else(|| arr.first())
                });
            let file = primary
                .and_then(|sp| sp.get("file_name"))
                .and_then(|f| f.as_str())
                .map(str::to_string);
            let line_num = primary
                .and_then(|sp| sp.get("line_start"))
                .and_then(|n| n.as_u64())
                .map(|n| n as u32);
            diagnostics.push(CheckDiagnostic {
                stage: "rustc".into(),
                severity: Severity::Error,
                file,
                line: line_num,
                message: msg.to_string(),
                fix: suggest_rustc_fix(msg, rendered),
            });
        }
        if diagnostics.is_empty() {
            let stderr = String::from_utf8_lossy(&check_out.stderr)
                .trim()
                .to_string();
            diagnostics.push(CheckDiagnostic {
                stage: "rustc".into(),
                severity: Severity::Error,
                file: None,
                line: None,
                message: if stderr.is_empty() {
                    "cargo check failed".into()
                } else {
                    stderr
                },
                fix: "fix: run `cargo check` inside the crate directory to inspect build setup."
                    .into(),
            });
        }
        return Ok(CheckReport {
            ok: false,
            crate_dir: dir.display().to_string(),
            stage_reached: "rustc".into(),
            emitted_sysml: None,
            readiness: None,
            diagnostics,
        });
    }

    // Stage 2: emit .sysml
    let Some(bin_name) = bin_name else {
        return Ok(CheckReport {
            ok: true,
            crate_dir: dir.display().to_string(),
            stage_reached: "rustc".into(),
            emitted_sysml: None,
            readiness: None,
            diagnostics: vec![],
        });
    };
    let snake = pkg_name.replace('-', "_");
    let sysml_path: PathBuf = dir.join("target").join(format!("{snake}.sysml"));
    if let Some(parent) = sysml_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let emit_out = Command::new(&cargo_bin)
        .args(["run", "-q", "--manifest-path"])
        .arg(&manifest)
        .args(["--bin", &bin_name, "--", "-o"])
        .arg(&sysml_path)
        .arg("--omit-std")
        .output()
        .map_err(|e| format!("failed to invoke emit binary `{bin_name}`: {e}"))?;

    if !emit_out.status.success() {
        return Ok(CheckReport {
            ok: false,
            crate_dir: dir.display().to_string(),
            stage_reached: "emit".into(),
            emitted_sysml: None,
            readiness: None,
            diagnostics: vec![CheckDiagnostic {
                stage: "emit".into(),
                severity: Severity::Error,
                file: Some("src/bin/emit.rs".into()),
                line: None,
                message: String::from_utf8_lossy(&emit_out.stderr).trim().to_string(),
                fix: format!(
                    "fix: verify `{bin_name}` builds and writes valid SysML via build_model()."
                ),
            }],
        });
    }

    // Stage 3: strict OMG stdlib audit
    let stdlib_dir = discover_omg_stdlib();
    let all_units = crate::source::read_units_with_std(std::slice::from_ref(&sysml_path))?;
    let lifted = lift_sysml_units(&all_units);
    let audit = audit_units_with_lib(&all_units, &lifted.model, None, stdlib_dir.as_deref(), true);
    let readiness = Some(audit.readiness.clone());
    let mut diagnostics = Vec::new();
    for f in &audit.findings {
        diagnostics.push(CheckDiagnostic {
            stage: "audit".into(),
            severity: f.severity,
            file: None,
            line: None,
            message: format!("[{}] {}: {}", f.rule, f.element, f.message),
            fix: format!("fix: {}", audit_fix(f)),
        });
    }
    if !audit.ok {
        return Ok(CheckReport {
            ok: false,
            crate_dir: dir.display().to_string(),
            stage_reached: "audit".into(),
            emitted_sysml: Some(sysml_path.display().to_string()),
            readiness,
            diagnostics,
        });
    }

    // Stage 4: lint
    if !skip_lint {
        let lint = lint_model(&snake, &lifted.model);
        for f in &lint.findings {
            if f.severity == Severity::Info {
                continue;
            }
            diagnostics.push(CheckDiagnostic {
                stage: "lint".into(),
                severity: f.severity,
                file: None,
                line: None,
                message: format!("[{}] {}: {}", f.code, f.element, f.message),
                fix: format!("fix: {}", f.suggestion),
            });
        }
        if !lint.clean {
            return Ok(CheckReport {
                ok: false,
                crate_dir: dir.display().to_string(),
                stage_reached: "lint".into(),
                emitted_sysml: Some(sysml_path.display().to_string()),
                readiness,
                diagnostics,
            });
        }
    }

    // Stage 5: discrete BFS state-machine reachability check (zero extra tokens for small models)
    let fsm_reports = sysml_sim::bfs::check_ir_state_machines(&lifted.model);
    let mut fsm_failed = false;
    for fsm in &fsm_reports {
        let init_label = fsm.initial_state.as_deref().unwrap_or("<initial>");
        for u in &fsm.unreachable_states {
            fsm_failed = true;
            diagnostics.push(CheckDiagnostic {
                stage: "model-check".into(),
                severity: Severity::Error,
                file: None,
                line: None,
                message: format!(
                    "[FSM-UNREACHABLE] {}::{}: state `{}` is unreachable from `{}`",
                    fsm.package, fsm.state_machine, u, init_label
                ),
                fix: format!(
                    "fix: add a `#[sysml::transition(..., to = {})]` reaching `{}` from `{}` in `{}`, or remove the unused state variant.",
                    u, u, init_label, fsm.state_machine
                ),
            });
        }
    }
    if fsm_failed {
        return Ok(CheckReport {
            ok: false,
            crate_dir: dir.display().to_string(),
            stage_reached: "model-check".into(),
            emitted_sysml: Some(sysml_path.display().to_string()),
            readiness,
            diagnostics,
        });
    }

    Ok(CheckReport {
        ok: true,
        crate_dir: dir.display().to_string(),
        stage_reached: if !fsm_reports.is_empty() {
            "model-check".into()
        } else if skip_lint {
            "audit".into()
        } else {
            "lint".into()
        },
        emitted_sysml: Some(sysml_path.display().to_string()),
        readiness,
        diagnostics,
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
    let hint = snake_redefines_hint(&f.message).or_else(|| redefines_type_hint(&f.message));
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

#[cfg(test)]
mod advice_tests {
    use super::{audit_fix, redefines_type_hint, AuditFinding, Severity};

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
