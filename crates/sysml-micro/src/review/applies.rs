//! When a requirement applies: two that never do at once cannot contradict each other.

use super::compare::{excludes, implies};
use super::limits::{conditions, Demand, Statements};
use super::reqs::Requirements;
use super::{warning, Finding};

/// The conditions of each requirement.
pub(crate) struct Applies<'a>(Vec<Statements<'a>>);

impl<'a> Applies<'a> {
    pub fn of(reqs: &Requirements<'a>) -> Self {
        Self(reqs.all.iter().map(|r| conditions(reqs, r)).collect())
    }

    pub fn is_always(&self, at: usize) -> bool {
        self.0[at].list.is_empty() && self.0[at].is_all
    }

    /// Whether all its conditions can be told as limits.
    pub fn is_told(&self, at: usize) -> bool {
        self.0[at].is_all
    }

    /// What has to be so for requirement `at` to apply.
    pub fn demands(&self, at: usize) -> impl Iterator<Item = &Demand> {
        self.0[at].list.iter().map(|s| &s.demand)
    }

    /// Whether both can apply at once, as far as can be told.
    pub fn are_together(&self, a: usize, b: usize) -> bool {
        !self
            .demands(a)
            .any(|x| self.demands(b).any(|y| excludes(x, y)))
    }

    /// Whether `a` applies whenever `b` does.
    pub fn covers(&self, a: usize, b: usize) -> bool {
        let is_given = |x: &Demand| self.demands(b).any(|y| implies(y, x));
        self.0[a].is_all && self.demands(a).all(is_given)
    }

    /// " when `isRaining`": the conditions of both, as they are written.
    pub fn when(&self, a: usize, b: usize) -> String {
        let mut texts: Vec<_> = [a, b]
            .iter()
            .flat_map(|at| self.0[*at].list.iter().map(|s| format!("`{}`", s.text)))
            .collect();
        texts.sort();
        texts.dedup();
        match texts.is_empty() {
            true => String::new(),
            false => format!(" when {}", texts.join(" and ")),
        }
    }

    /// Requirements whose conditions exclude each other.
    pub fn never(&self, reqs: &Requirements) -> Vec<Finding> {
        let never = (0..self.0.len()).filter(|at| !self.are_together(*at, *at));
        never
            .map(|at| {
                let when = self.when(at, at);
                let problem = format!("it asks for nothing: it applies only{when}, which is never");
                let fix = "correct one of the conditions, or write two requirements";
                warning(reqs, at, "req_never_applies", problem, fix)
            })
            .collect()
    }
}
