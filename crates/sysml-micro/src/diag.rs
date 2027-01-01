//! Structured diagnostics for `sysml-micro` parsing, static checks, and transactional patches.

use serde::{Deserialize, Serialize};
use sysml_ir::Severity;

/// One structured diagnostic with a rule code, offending element, problem text, and `fix:` hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDiagnostic {
    pub code: String,
    pub severity: Severity,
    pub element: String,
    pub problem: String,
    pub fix: String,
    /// The line in the `.msysml` text that was checked, counted from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// Start column (1-indexed character offset, inclusive) in `line`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_start: Option<usize>,
    /// End column (1-indexed character offset, exclusive) in `line`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_end: Option<usize>,
}

impl MicroDiagnostic {
    pub(crate) fn error(
        code: impl Into<String>,
        element: impl Into<String>,
        problem: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            element: element.into(),
            problem: problem.into(),
            fix: fix.into(),
            line: None,
            col_start: None,
            col_end: None,
        }
    }

    pub(crate) fn info(
        code: impl Into<String>,
        element: impl Into<String>,
        problem: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            severity: Severity::Info,
            ..Self::warning(code, element, problem, fix)
        }
    }

    pub(crate) fn warning(
        code: impl Into<String>,
        element: impl Into<String>,
        problem: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Warning,
            element: element.into(),
            problem: problem.into(),
            fix: fix.into(),
            line: None,
            col_start: None,
            col_end: None,
        }
    }
}

/// Timing breakdown (in microseconds) of one `sysml-micro` check or patch cycle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroTimings {
    pub parse_us: u64,
    pub lower_us: u64,
    pub check_us: u64,
    pub lint_us: u64,
    pub stdlib_audit_us: u64,
    pub total_us: u64,
}

/// Result of checking a `.msysml` script or applying a transactional patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroReport {
    pub ok: bool,
    pub rolled_back: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub diagnostics: Vec<MicroDiagnostic>,
    pub timings: MicroTimings,
    pub stdlib_audited: bool,
    pub product_count: usize,
}

impl MicroReport {
    pub(crate) fn from_diagnostics(
        diagnostics: Vec<MicroDiagnostic>,
        timings: MicroTimings,
        stdlib_audited: bool,
        product_count: usize,
        rolled_back: bool,
    ) -> Self {
        sysml_ir::codes::assert_registered(diagnostics.iter().map(|d| d.code.as_str()));
        let error_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warning_count = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count();
        Self {
            ok: error_count == 0,
            rolled_back,
            error_count,
            warning_count,
            diagnostics,
            timings,
            stdlib_audited,
            product_count,
        }
    }
}
