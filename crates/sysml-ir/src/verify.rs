//! Executable verification report and state-transition error types.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::Verdict;

/// Traceable verification result linked directly to a SysML requirement ID.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationVerdict {
    pub req_id: String,
    pub req_name: String,
    pub status: Verdict,
    pub scenario: String,
    pub satisfied_by: String,
    pub evidence: serde_json::Value,
    pub message: String,
}

/// Complete JSON-serializable verification report across one or more scenarios.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub model: String,
    pub passed: usize,
    pub failed: usize,
    /// There are verdicts, and each is a pass.
    pub all_passed: bool,
    pub verdicts: Vec<VerificationVerdict>,
}

impl VerificationReport {
    pub fn from_verdicts(model: impl Into<String>, verdicts: Vec<VerificationVerdict>) -> Self {
        let count = |status| verdicts.iter().filter(|v| v.status == status).count();
        let (passed, failed) = (count(Verdict::Pass), count(Verdict::Fail));
        Self {
            model: model.into(),
            passed,
            failed,
            all_passed: Verdict::all(verdicts.iter().map(|v| v.status)).is_pass(),
            verdicts,
        }
    }
}

/// Error returned when an executable `#[sysml::state]` state machine receives
/// an illegal trigger in its current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionError {
    pub state_machine: String,
    pub from: String,
    pub trigger: String,
    pub allowed_triggers: Vec<String>,
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "illegal transition in {} from '{}' on trigger '{}' (allowed: {:?})",
            self.state_machine, self.from, self.trigger, self.allowed_triggers
        )
    }
}

impl std::error::Error for TransitionError {}
