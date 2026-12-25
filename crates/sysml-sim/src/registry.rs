//! Named scenario registry used by `rsysdsl verify`.

use serde::Serialize;
use sysml_ir::{Verdict, VerificationReport, VerificationVerdict};

use crate::RunResult;

/// What running a registered scenario produces: the requirement report and the raw run.
#[derive(Debug, Clone)]
pub struct ScenarioOutcome {
    pub report: VerificationReport,
    pub run: RunResult,
}

/// A scenario that runner crates expose to the CLI.
#[derive(Debug, Clone, Serialize)]
pub struct RegisteredScenario {
    /// Unique scenario name (`--scenario <name>`).
    pub name: &'static str,
    /// Short alternative names (`nominal`, `fault`, ...).
    pub aliases: &'static [&'static str],
    /// Key of this scenario's report in the combined `--scenario all` output.
    pub key: &'static str,
    /// Model the scenario exercises.
    pub model: &'static str,
    pub description: &'static str,
    /// `true` if every requirement is expected to pass; `false` for fault-injection
    /// scenarios that must expose at least one failure.
    pub expect_pass: bool,
    /// Requirement IDs (and/or names) verified by this scenario's monitors.
    pub requirement_ids: &'static [&'static str],
    #[serde(skip)]
    pub run: fn() -> ScenarioOutcome,
}

impl RegisteredScenario {
    /// Whether an outcome matches this scenario's expectation.
    pub fn meets_expectation(&self, outcome: &ScenarioOutcome) -> bool {
        outcome.report.all_passed == self.expect_pass
    }

    /// `true` when this scenario's declared `requirement_ids` match `query` (case-insensitive),
    /// or when `requirement_ids` is empty (fallback: must run to inspect verdicts).
    pub fn may_cover_req(&self, query: &str) -> bool {
        self.requirement_ids.is_empty()
            || self
                .requirement_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(query))
    }
}

/// Ordered collection of registered scenarios.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    entries: Vec<RegisteredScenario>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add scenarios. Panics on a duplicate name or alias (a programming error).
    pub fn extend(&mut self, scenarios: impl IntoIterator<Item = RegisteredScenario>) {
        for s in scenarios {
            for n in std::iter::once(s.name).chain(s.aliases.iter().copied()) {
                assert!(self.find(n).is_none(), "duplicate scenario name '{n}'");
            }
            self.entries.push(s);
        }
    }

    /// Look up by name or alias.
    pub fn find(&self, name: &str) -> Option<&RegisteredScenario> {
        self.entries
            .iter()
            .find(|s| s.name == name || s.aliases.contains(&name))
    }

    pub fn iter(&self) -> impl Iterator<Item = &RegisteredScenario> {
        self.entries.iter()
    }
}

/// What the scenarios that are expected to pass say about the requirements, one verdict per
/// requirement. (A scenario with a fault on purpose tests its monitor, not the model.) A
/// requirement passes if it passed wherever it was checked: `scenario` lists where, and `evidence`
/// has what each of them measured.
pub fn evidence(scenarios: &[RegisteredScenario]) -> VerificationReport {
    let model = scenarios.first().map_or("", |s| s.model);
    let mut merged: Vec<VerificationVerdict> = Vec::new();
    for s in scenarios.iter().filter(|s| s.expect_pass) {
        for v in (s.run)().report.verdicts {
            let measured = serde_json::json!({ v.scenario.as_str(): v.evidence });
            match merged.iter_mut().find(|m| m.req_id == v.req_id) {
                None => merged.push(VerificationVerdict {
                    evidence: measured,
                    ..v
                }),
                Some(m) => {
                    if v.status == Verdict::Fail {
                        (m.status, m.message) = (v.status, v.message);
                    }
                    m.scenario += &format!(", {}", v.scenario);
                    if let (Some(all), Some(new)) =
                        (m.evidence.as_object_mut(), measured.as_object())
                    {
                        all.extend(new.clone());
                    }
                }
            }
        }
    }
    VerificationReport::from_verdicts(model, merged)
}
