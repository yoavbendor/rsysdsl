//! Drafts: values and parts the modeller has not decided yet (DESIGN 2026-12-18, §6).
//!
//! A draft is used by the simulation like any value, and reported as a warning, never an
//! error: a model can be simulated while it is being written. [`crate::draft!`] also makes the
//! compiler warn at the place the draft is written. [`Network::to_spec_denying_drafts`] is the
//! release gate that refuses a model with drafts.

use super::Network;

/// A value or part that is a placeholder until the modeller fills it in.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// Model path of the drafted value (`cam.eth.linkSpeed`).
    pub path: String,
    /// The value assumed, as text.
    pub value: String,
    /// Why, or what the modeller should decide.
    pub note: String,
}

impl Draft {
    /// The warning text: `draft: <path> = <value> assumed (<note>); fill in`.
    pub fn warning(&self) -> String {
        if self.note.is_empty() {
            format!("draft: {} = {} assumed; fill in", self.path, self.value)
        } else {
            format!(
                "draft: {} = {} assumed ({}); fill in",
                self.path, self.value, self.note
            )
        }
    }
}

impl Network {
    /// Record a draft value at `path`; returns `value` so it can be used in place.
    pub fn draft<T: std::fmt::Debug>(&mut self, path: &str, value: T, note: &str) -> T {
        self.drafts.push(Draft {
            path: path.into(),
            value: format!("{value:?}"),
            note: note.into(),
        });
        value
    }

    /// Lower the model, refusing it while it holds drafts (a release gate).
    pub fn to_spec_denying_drafts(&self) -> Result<crate::spec::NetSpec, String> {
        let spec = self.to_spec()?;
        let drafts: Vec<&String> = spec
            .warnings
            .iter()
            .filter(|w| w.starts_with("draft: "))
            .collect();
        if drafts.is_empty() {
            Ok(spec)
        } else {
            Err(format!(
                "{} draft(s) left:\n  {}",
                drafts.len(),
                drafts
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("\n  ")
            ))
        }
    }
}

/// `draft!(net, "cam.eth.linkSpeed", 1.0e9, "assumed 1 Gbit/s")`: records a draft in `net`,
/// evaluates to the value, and makes the compiler warn at this line (through a deprecated
/// item), so drafts show up in every build until they are filled in.
#[macro_export]
macro_rules! draft {
    ($net:expr, $path:literal, $value:expr, $note:literal) => {{
        #[deprecated(note = "draft: a placeholder value; fill it in (the net-check and simulator warnings name its path)")]
        #[allow(non_camel_case_types)]
        struct draft_value;
        #[allow(clippy::let_unit_value)]
        let _ = draft_value;
        $net.draft($path, $value, $note)
    }};
}
