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
