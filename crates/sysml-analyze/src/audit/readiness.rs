//! How far a model is: which phase it has reached, and what is in the way of the next.

use super::*;

/// What the audit already found.
pub(super) struct Gaps<'a> {
    pub(super) orphans: &'a [String],
    pub(super) hollow: &'a [String],
    pub(super) has_twice: bool,
    pub(super) tbd_ledger: &'a [TbdEntry],
}

pub(super) fn readiness(
    model: &Model,
    index: &ReqIndex<'_>,
    gaps: &Gaps<'_>,
    unverified_at_release: Vec<String>,
) -> ReadinessSummary {
    let (uncoupled_requirements, prose_only_leaf_requirements) = loose_requirements(model, index);
    let lint = crate::lint::lint_model("", model);
    let of_rule = |rule: &str| -> Vec<String> {
        let found = lint.findings.iter().filter(|f| f.code == rule);
        let name = |f: &crate::finding::LintFinding| match f.package.is_empty() {
            true => f.element.clone(),
            false => format!("{}::{}", f.package, f.element),
        };
        found.map(name).collect()
    };
    let mut out = ReadinessSummary {
        achieved_phase: TbdPhase::Release,
        uncoupled_requirements,
        prose_only_leaf_requirements,
        tautological_requirements: of_rule("tautological_requirement"),
        missing_safe_states: of_rule("missing_safe_state"),
        unverified_at_release,
        zero_requirements: index.defs.is_empty() && index.has_non_lib_part,
        blockers_for_next_phase: Vec::new(),
    };
    let steps = [
        (TbdPhase::Concept, out.before_preliminary(gaps)),
        (TbdPhase::Preliminary, out.before_detailed(gaps)),
        (TbdPhase::Detailed, out.before_release(gaps)),
    ];
    if let Some((phase, blockers)) = steps.into_iter().find(|(_, b)| !b.is_empty()) {
        out.achieved_phase = phase;
        out.blockers_for_next_phase = blockers;
    }
    out
}

/// Requirements that a part only claims to satisfy, and those that are nothing but text.
fn loose_requirements(model: &Model, index: &ReqIndex<'_>) -> (Vec<String>, Vec<String>) {
    let (mut uncoupled, mut only_text) = (Vec::new(), Vec::new());
    let defs = index.defs.iter();
    for e in defs.filter(|e| !e.def.is_abstract && e.def.tbd.is_empty()) {
        let reach = crate::blast_radius::compute_blast_radius("", model, &e.qname);
        if !reach.found {
            continue;
        }
        if index.satisfied.contains(&e.qname) && !reach.design_coupled {
            uncoupled.push(label(e));
        }
        let has_logic = e.def.doc.as_deref().unwrap_or("").contains("Logic:");
        let has_rule = has_logic || !e.def.require_constraints.is_empty();
        if !has_rule && reach.refined_by_downstream.is_empty() {
            only_text.push(label(e));
        }
    }
    (uncoupled, only_text)
}

/// `2 orphan requirement(s): A, B`
fn named(what: &str, list: &[String]) -> Option<String> {
    (!list.is_empty()).then(|| format!("{} {what}: {}", list.len(), list.join(", ")))
}

fn overdue(ledger: &[TbdEntry], phase: TbdPhase, name: &str) -> Option<String> {
    let count = overdue_at(ledger, phase).len();
    (count > 0).then(|| format!("{count} TBD(s) due by `{name}`"))
}

impl ReadinessSummary {
    fn before_preliminary(&self, gaps: &Gaps<'_>) -> Vec<String> {
        let none = "model defines parts but zero requirements";
        let twice = "duplicate requirement ID(s) across model";
        let blockers = [
            self.zero_requirements.then(|| none.to_string()),
            named("orphan requirement(s)", gaps.orphans),
            gaps.has_twice.then(|| twice.to_string()),
            overdue(gaps.tbd_ledger, TbdPhase::Preliminary, "preliminary"),
            named(
                "uncoupled requirement(s) (no bind/verify)",
                &self.uncoupled_requirements,
            ),
            named(
                "prose-only leaf requirement(s)",
                &self.prose_only_leaf_requirements,
            ),
        ];
        blockers.into_iter().flatten().collect()
    }

    fn before_detailed(&self, gaps: &Gaps<'_>) -> Vec<String> {
        let blockers = [
            overdue(gaps.tbd_ledger, TbdPhase::Detailed, "detailed"),
            named(
                "tautological requirement(s)",
                &self.tautological_requirements,
            ),
            named("hollow requirement(s)", gaps.hollow),
            named("missing safe state(s)", &self.missing_safe_states),
        ];
        blockers.into_iter().flatten().collect()
    }

    fn before_release(&self, gaps: &Gaps<'_>) -> Vec<String> {
        let open = gaps.tbd_ledger.len();
        let blockers = [
            (open > 0).then(|| format!("{open} open TBD(s) remain")),
            named(
                "unverified constrained requirement(s)",
                &self.unverified_at_release,
            ),
        ];
        blockers.into_iter().flatten().collect()
    }
}
