//! Stateful transactional `MicroSession` for sub-20 ms AI modeling loops.
//!
//! Every `apply_patch` runs on a cloned snapshot, executes static checks + lint + gap checks
//! (and optional strict OMG `sysml.library` audit), and rolls back automatically on any error.

use std::collections::BTreeSet;

#[cfg(not(target_arch = "wasm32"))]
struct Clock(std::time::Instant);

#[cfg(not(target_arch = "wasm32"))]
impl Clock {
    fn now() -> Self {
        Self(std::time::Instant::now())
    }
    fn elapsed_us(&self) -> u64 {
        self.0.elapsed().as_micros() as u64
    }
}

#[cfg(target_arch = "wasm32")]
struct Clock;

#[cfg(target_arch = "wasm32")]
impl Clock {
    fn now() -> Self {
        Self
    }
    fn elapsed_us(&self) -> u64 {
        0
    }
}

use sysml_analyze::advice::in_msysml;
use sysml_analyze::lint_model;
use sysml_analyze::model_checks::{audit_problems, gap_problems, lint_problems, product_problems};
use sysml_emit::emit_model;
use sysml_ir::{Model, Severity};
use sysml_lift::generate_rust_dsl_with_drops;

use crate::ast::ScriptItem;
use crate::check::check_program;
use crate::check_names::check_names;
use crate::diag::{MicroDiagnostic, MicroReport, MicroTimings};
use crate::late_errors::{in_terms_of_the_source, FILE};
use crate::lower::MicroProgram;
use crate::parser::parse_script;
use crate::sysml_text::in_sysml;
use crate::wasm_jit::{compile_program, CompiledWasm};
use crate::wasm_run::WasmRunner;

/// Stateful in-memory modeling session backing the `.msysml` Micro-DSL.
#[derive(Debug, Clone, Default)]
pub struct MicroSession {
    program: MicroProgram,
    cached_model: Option<Model>,
    frozen: BTreeSet<String>,
}

impl MicroSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock a package against further edits via [`Self::apply_patch`].
    pub fn freeze_package(&mut self, name: &str) {
        self.frozen.insert(name.to_string());
    }

    /// Return whether `name` is currently write-locked.
    pub fn is_frozen(&self, name: &str) -> bool {
        self.frozen.contains(name)
    }

    /// Apply a full `.msysml` declaration or incremental patch transactionally.
    /// Rolls back cleanly if any error diagnostic is reported or if a frozen package is targeted.
    pub fn apply_patch(&mut self, source: &str, audit_stdlib: bool) -> MicroReport {
        let t0 = Clock::now();
        let script = match parse_script(source) {
            Ok(s) => s,
            Err(diags) => {
                let mut timings = MicroTimings::default();
                timings.parse_us = t0.elapsed_us();
                timings.total_us = timings.parse_us;
                return MicroReport::from_diagnostics(diags, timings, false, 0, true);
            }
        };
        let parse_us = t0.elapsed_us();
        let frozen_hits = self.check_frozen_targets(&script);
        if !frozen_hits.is_empty() {
            let timings = MicroTimings {
                parse_us,
                total_us: t0.elapsed_us(),
                ..Default::default()
            };
            return MicroReport::from_diagnostics(frozen_hits, timings, false, 0, true);
        }
        self.apply_checked_script(&script, audit_stdlib, parse_us, t0)
    }

    fn check_frozen_targets(&self, script: &crate::ast::MicroScript) -> Vec<MicroDiagnostic> {
        script
            .items
            .iter()
            .filter(|ScriptItem::Pkg(p)| self.frozen.contains(&p.name))
            .map(|ScriptItem::Pkg(p)| {
                let mut d = MicroDiagnostic::error(
                    "frozen_package",
                    &p.name,
                    format!("package `{}` is frozen and cannot be modified", p.name),
                    "put design changes in an unlocked package instead of editing frozen requirements or physics",
                );
                if let Some((line, cs, ce)) = script.source.pkg_span(&p.name) {
                    d.line = Some(line);
                    d.col_start = Some(cs);
                    d.col_end = Some(ce);
                }
                d
            })
            .collect()
    }

    fn apply_checked_script(
        &mut self,
        script: &crate::ast::MicroScript,
        audit_stdlib: bool,
        parse_us: u64,
        t0: Clock,
    ) -> MicroReport {
        let t1 = Clock::now();
        let mut next = self.program.clone();
        let mut diags = check_names(script);
        diags.extend(next.apply_script(script));
        let model = next.build_model();
        let lower_us = t1.elapsed_us();

        let t2 = Clock::now();
        diags.extend(check_program(&model, &next.meta));
        let check_us = t2.elapsed_us();
        if !diags.iter().any(|d| d.severity == Severity::Error) {
            diags.extend(simulation_problems(&model, &next));
        }

        let t3 = Clock::now();
        let spelled = in_sysml(model.clone(), &next.meta.calc_sigs);
        run_lint_and_gaps(&spelled, &mut diags);
        let lint_us = t3.elapsed_us();
        let has_static_errors = diags.iter().any(|d| d.severity == Severity::Error);
        let (stdlib_audit_us, product_count) = if audit_stdlib && !has_static_errors {
            run_stdlib_audit(&spelled, &mut diags)
        } else {
            (0, 0)
        };
        let has_errors = diags.iter().any(|d| d.severity == Severity::Error);
        if !has_errors {
            self.program = next;
            self.cached_model = Some(model.clone().with_checks());
        }
        if diags.iter().any(|d| d.element == FILE) {
            let generated = emit_model(&spelled);
            diags
                .iter_mut()
                .filter(|d| d.element == FILE)
                .for_each(|d| in_terms_of_the_source(d, &generated));
        }
        diags.iter_mut().for_each(|d| script.source.locate(d));
        let timings = MicroTimings {
            parse_us,
            lower_us,
            check_us,
            lint_us,
            stdlib_audit_us,
            total_us: t0.elapsed_us(),
        };
        let audited = audit_stdlib && !has_static_errors;
        MicroReport::from_diagnostics(diags, timings, audited, product_count, has_errors)
    }

    /// Return the current committed [`Model`] (user packages + `sysml-std` / metadata if enabled).
    pub fn model(&self) -> Model {
        self.cached_model
            .clone()
            .unwrap_or_else(|| self.program.build_model())
    }

    /// The model as SysML writes it, with `target.temp` and `RealFunctions::sqrt` in its formulas.
    pub fn sysml_model(&self) -> Model {
        in_sysml(self.model(), &self.program.meta.calc_sigs)
    }

    /// Emit deterministic OMG SysML v2 textual notation from the committed model.
    pub fn emit_sysml(&self) -> String {
        emit_model(&self.sysml_model())
    }

    /// The model as source of the Rust DSL, and what of it that cannot say.
    pub fn emit_rust(&self) -> (String, Vec<sysml_lift::RustDropped>) {
        let options = sysml_lift::CodegenOptions::default();
        generate_rust_dsl_with_drops(&self.sysml_model(), &options)
    }

    /// Compile the committed model's behavior directly to WebAssembly 1.0 bytes in < 1 ms.
    pub fn emit_wasm(&self) -> CompiledWasm {
        compile_program(&self.model(), &self.program.meta)
    }
}

/// What the program that is made of `model` cannot compute.
fn simulation_problems(model: &Model, program: &MicroProgram) -> Vec<MicroDiagnostic> {
    let compiled = compile_program(model, &program.meta);
    let not_a_number = not_a_number(&compiled);
    let layout = compiled.layout;
    let cycles = layout.cycles.into_iter().map(|c| {
        let fix = "give one of the values as a number";
        MicroDiagnostic::error("value_cycle", c.element, c.problem, fix)
    });
    let problems = layout.problems.into_iter().map(|p| {
        let problem = format!("not simulated: {}", p.problem);
        let fix = "`rsysdsl run` cannot compute with it; the model itself can be right";
        MicroDiagnostic::warning("not_simulated", p.element, problem, fix)
    });
    cycles.chain(problems).chain(not_a_number).collect()
}

/// Values that a division by zero makes infinite before anything has happened.
fn not_a_number(compiled: &CompiledWasm) -> Vec<MicroDiagnostic> {
    let layout = &compiled.layout;
    let begin = || {
        let mut vm = WasmRunner::new(&compiled.bytes, 10_000_000)?;
        vm.call_void("init_defaults")?;
        Ok::<_, String>(vm)
    };
    // Without the program there is no value to look at; `run` tells what is wrong with it.
    let (true, Ok(vm)) = (
        layout.problems.is_empty() && layout.cycles.is_empty(),
        begin(),
    ) else {
        return Vec::new();
    };
    let all = layout.attrs.iter().chain(&layout.instances);
    let known = all.filter(|(key, _)| !layout.uncertain.contains(*key));
    let wrong = known.filter(|(_, at)| vm.read_f64(**at).is_ok_and(|v| !v.is_finite()));
    wrong
        .map(|(key, _)| {
            let problem =
                format!("`{key}` is not a number at the start: is there a division by zero?");
            let fix = "give what it is divided by a value that is not 0";
            MicroDiagnostic::error("not_a_number", key, problem, fix)
        })
        .collect()
}

fn run_lint_and_gaps(model: &Model, diags: &mut Vec<MicroDiagnostic>) {
    let lint_report = lint_model(FILE, model);
    for p in lint_problems(&lint_report, &[]) {
        let fix = p.fix.replace(
            "`#[sysml::transition(on = Evt, to = ThisState)]` on a source variant",
            "`on Evt from <Src> -> <ThisMode>` inside the `state` block",
        );
        let fix = in_msysml(rule_of(&p.what), &fix);
        diags.push(MicroDiagnostic::warning("lint", FILE, p.what, fix));
    }
    for p in gap_problems(model) {
        diags.push(MicroDiagnostic::error("gap_no_reason", FILE, p.what, p.fix));
    }
}

/// The rule of a problem: `[wide_part] Site: ..`, or after the name of the product.
fn rule_of(what: &str) -> &str {
    let rest = what.split_once('[').map_or("", |(_, rest)| rest);
    rest.split_once(']').map_or("", |(rule, _)| rule)
}

fn run_stdlib_audit(model: &Model, diags: &mut Vec<MicroDiagnostic>) -> (u64, usize) {
    let t4 = Clock::now();
    for p in audit_problems(FILE, model, &[]) {
        let fix = in_msysml(rule_of(&p.what), &p.fix);
        diags.push(MicroDiagnostic::error("audit", FILE, p.what, fix));
    }
    let matrix = sysml_analyze::product_matrix(model);
    let product_count = matrix.products.len();
    for p in product_problems(model, &[]) {
        let fix = in_msysml(rule_of(&p.what), &p.fix);
        diags.push(MicroDiagnostic::error("product_audit", FILE, p.what, fix));
    }
    (t4.elapsed_us(), product_count)
}
