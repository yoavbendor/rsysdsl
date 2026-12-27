//! The tests that `sysml_emit::sysml_checks!` adds to a model.
//!
//! A failed test names each problem in one line, with what to do about it. The complete report,
//! with the SysML text that the line numbers are about, goes to a file that the message names.

use std::fmt::Write as _;
use std::path::PathBuf;

use sysml_emit::checks::Allowed;
use sysml_emit::emit_model;
use sysml_ir::products::product_slice;
use sysml_ir::tbd::collect_tbd_ledger;
use sysml_ir::{Model, Severity};

use crate::advice::audit_fix;
use crate::audit::{audit_units_with_lib, AuditFinding};
use crate::finding::LintFinding;
use crate::lint::{lint_model, LintReport};
use crate::product_line::product_matrix;
use crate::validate::discover_omg_stdlib;

/// A failed test shows this many problems; the report file has them all.
const SHOWN: usize = 12;

/// One thing that is wrong, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub what: String,
    pub fix: String,
}

/// A model with the tests that every model has to pass.
pub struct ModelChecks {
    /// The module of the tests that the macro made: `<crate>::<module of the model>::sysml_checks`.
    pub module: &'static str,
    pub build: fn() -> Model,
    /// The SysML text that the model imports and does not contain: name and text.
    pub library: &'static [(&'static str, &'static str)],
    pub allowed: &'static [Allowed<'static>],
}

impl ModelChecks {
    /// The module that the model is in.
    fn name(&self) -> &'static str {
        let tests = "::sysml_checks";
        self.module.strip_suffix(tests).unwrap_or(self.module)
    }

    /// The SysML is valid against the official library, every requirement is met by a part, and
    /// nothing is overdue.
    pub fn audit(&self) {
        let model = (self.build)();
        self.expect_none(
            "audit",
            audit_problems(self.name(), &model, self.library),
            &model,
        );
    }

    /// Lint has no error, and no warning that is not allowed with a reason.
    pub fn lint(&self) {
        let model = (self.build)();
        let report = lint_model(self.name(), &model);
        self.expect_none("lint", lint_problems(&report, self.allowed), &model);
    }

    /// Every gap (TBD) says why it is open.
    pub fn gaps(&self) {
        let model = (self.build)();
        self.expect_none("gaps", gap_problems(&model), &model);
    }

    /// Every product of a product line passes the audit without the others.
    pub fn products(&self) {
        let model = (self.build)();
        self.expect_none("products", product_problems(&model, self.library), &model);
    }

    fn expect_none(&self, check: &str, problems: Vec<Problem>, model: &Model) {
        if problems.is_empty() {
            return;
        }
        let all = listed(&problems);
        let name = self.name();
        let report = report_file(&format!("{}-{check}.txt", name.replace("::", "-")));
        let text = format!("{all}\n--- SysML ---\n{}", emit_model(model));
        let more = problems.len().saturating_sub(SHOWN);
        let mut message = format!("{name}: {} problem(s)\n", problems.len());
        message += &listed(&problems[..problems.len() - more]);
        if more > 0 {
            let _ = writeln!(message, "... and {more} more");
        }
        let written = report.parent().map(std::fs::create_dir_all);
        match written.and(Some(std::fs::write(&report, text))) {
            Some(Ok(())) => {
                let _ = writeln!(message, "full report: {}", report.display());
            }
            _ => message += &all,
        }
        panic!("{message}");
    }
}

fn listed(problems: &[Problem]) -> String {
    let mut out = String::new();
    for (i, p) in problems.iter().enumerate() {
        let _ = writeln!(out, "{}. {}\n   fix: {}", i + 1, p.what, p.fix);
    }
    out
}

/// In the directory that cargo builds in: the test program is `<target>/<profile>/deps/<name>`.
fn report_file(name: &str) -> PathBuf {
    let program = std::env::current_exe().ok();
    let target = program.as_deref().and_then(|p| p.ancestors().nth(3));
    let target = target.map_or_else(std::env::temp_dir, PathBuf::from);
    target.join("sysml-checks").join(name)
}

/// What fails the strict audit of a model.
pub fn audit_problems(name: &str, model: &Model, library: &[(&str, &str)]) -> Vec<Problem> {
    let owned = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
    let mut units = vec![(format!("{name}.sysml"), emit_model(model))];
    units.extend(library.iter().map(owned));
    let official = discover_omg_stdlib();
    let audit = audit_units_with_lib(&units, model, None, official.as_deref(), true);
    if !audit.stdlib_loaded {
        return vec![Problem {
            what: "the official SysML library was not found, so nothing was checked against it"
                .into(),
            fix: "set SYSML_LIBRARY_DIR to the directory `sysml.library`".into(),
        }];
    }
    if audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0 {
        return Vec::new();
    }
    let of = |f: &AuditFinding| Problem {
        what: format!("[{}] {}: {}", f.rule, f.element, f.message),
        fix: audit_fix(f),
    };
    let errors = audit.findings.iter().filter(|f| f.is_error());
    let mut out: Vec<_> = errors.map(of).collect();
    if out.is_empty() {
        out = audit.findings.iter().map(of).collect();
    }
    if out.is_empty() {
        out.push(Problem {
            what: "the audit failed without a finding".into(),
            fix: "run `rsysdsl audit --strict` on the SysML text".into(),
        });
    }
    out
}

/// The errors and warnings of lint that `allowed` does not name, and what it names without need.
/// Only a warning can be allowed.
pub fn lint_problems(report: &LintReport, allowed: &[Allowed<'_>]) -> Vec<Problem> {
    let is_allowed =
        |f: &LintFinding| f.severity == Severity::Warning && allowed.iter().any(|a| names(a, f));
    let failing = report
        .findings
        .iter()
        .filter(|f| f.severity != Severity::Info);
    let mut out: Vec<Problem> = failing
        .filter(|f| !is_allowed(f))
        .map(|f| Problem {
            what: format!("[{}] {}: {}", f.code, f.element, f.message),
            fix: f.suggestion.clone(),
        })
        .collect();
    out.extend(unused_allowances(report, allowed));
    out
}

/// What `allowed` names and the model does not have.
pub fn unused_allowances(report: &LintReport, allowed: &[Allowed<'_>]) -> Vec<Problem> {
    let warnings = || {
        report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
    };
    let unused = allowed.iter().filter(|a| !warnings().any(|f| names(a, f)));
    unused
        .map(|Allowed { rule, element, .. }| Problem {
            what: format!("`sysml_checks!` allows the warning {rule} of `{element}`, which the model does not have"),
            fix: format!("remove `allow(\"{rule}\", \"{element}\", ..)` from the line `sysml_checks!`"),
        })
        .collect()
}

fn names(allowed: &Allowed<'_>, finding: &LintFinding) -> bool {
    allowed.rule == finding.code && allowed.element == finding.element
}

/// The gaps that do not say why they are open.
pub fn gap_problems(model: &Model) -> Vec<Problem> {
    let gaps = collect_tbd_ledger(model).into_iter();
    gaps.filter(|t| t.reason.trim().is_empty())
        .map(|t| Problem {
            what: format!("`{}` is open (TBD) without a reason", t.element),
            fix: "write in the TBD why the value is missing".into(),
        })
        .collect()
}

/// What fails the audit of one product of a product line, taken alone.
pub fn product_problems(model: &Model, library: &[(&str, &str)]) -> Vec<Problem> {
    let mut out = Vec::new();
    for product in &product_matrix(model).products {
        let name = product.as_str();
        match product_slice(model, name) {
            Ok(slice) => {
                out.extend(
                    audit_problems(name, &slice, library)
                        .into_iter()
                        .map(|p| Problem {
                            what: format!("product `{name}`: {}", p.what),
                            ..p
                        }),
                )
            }
            Err(why) => out.push(Problem {
                what: format!("product `{name}`: {why}"),
                fix: "correct the product's core, features and modules".into(),
            }),
        }
    }
    out
}
