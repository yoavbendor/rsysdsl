//! What a rule has to say about one element.

use serde::{Deserialize, Serialize};
use sysml_ir::Severity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintFinding {
    pub code: String,
    pub severity: Severity,
    pub package: String,
    pub element: String,
    pub message: String,
    pub suggestion: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditFinding {
    pub rule: String,
    pub severity: Severity,
    pub element: String,
    pub message: String,
}

impl AuditFinding {
    pub(crate) fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// A readiness gap fails a strict audit only.
pub(crate) fn gate_severity(strict: bool) -> Severity {
    match strict {
        true => Severity::Error,
        false => Severity::Warning,
    }
}
