//! The words of every report: how a check ended ([`Verdict`]), how bad a finding is ([`Severity`]).

use serde::{Deserialize, Serialize};
use std::fmt;

/// How a check ended. Only `Pass` is good news: "nothing to check" and "cannot tell" never pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    /// It cannot be decided: a value is missing or cannot be used, or a search had to stop early.
    Unknown,
    /// There is nothing to check: no limit, no requirement, no variants.
    NotApplicable,
    /// The check itself is wrong, e.g. a formula that cannot be evaluated.
    Error,
}

impl Verdict {
    /// Pass or fail.
    pub fn of(ok: bool) -> Self {
        match ok {
            true => Self::Pass,
            false => Self::Fail,
        }
    }

    /// The verdict of several checks together: the worst one. Checks with nothing to check do not
    /// count; if there are no others, the whole has nothing to check either.
    pub fn all(verdicts: impl IntoIterator<Item = Self>) -> Self {
        let worst = |v: &Self| match v {
            Self::NotApplicable => 0,
            Self::Pass => 1,
            Self::Unknown => 2,
            Self::Fail => 3,
            Self::Error => 4,
        };
        let all = verdicts.into_iter().max_by_key(worst);
        all.unwrap_or(Self::NotApplicable)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not_applicable",
            Self::Error => "error",
        }
    }
}

/// How bad a finding is, the worst first.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The model is wrong.
    #[default]
    Error,
    /// It can go wrong, or something is missing.
    Warning,
    /// Worth knowing.
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Verdict::{self, *};

    #[test]
    fn several_checks_together_pass_only_when_something_passed_and_nothing_else_happened() {
        assert_eq!(Verdict::all([]), NotApplicable);
        assert_eq!(Verdict::all([NotApplicable, NotApplicable]), NotApplicable);
        assert_eq!(Verdict::all([NotApplicable, Pass]), Pass);
        assert_eq!(Verdict::all([Pass, Unknown, Pass]), Unknown);
        assert_eq!(Verdict::all([Unknown, Fail, Pass]), Fail);
        assert_eq!(Verdict::all([Fail, Error]), Error);
    }
}
