//! What the audit says about the `require constraint`s of a model: those that are not met and
//! those that cannot be evaluated.
//!
//! A part that supplies the values of a requirement (`satisfy ... { attribute :>> mass = Lamp::weight; }`)
//! is judged by those values. A requirement that no part supplies is judged by its own.
//!
//! Owner decisions: a strict audit fails on a constraint that cannot be evaluated (C3.0b) and on one
//! that the design does not meet (2026-12-25). On a requirement's own values it never fails: they
//! only show that the requirement agrees with itself.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, Severity, Verdict};

use crate::design_space::{DesignSpace, NeverMet, SpaceOptions};
use crate::expr_eval::ConstraintOutcome;
use crate::finding::{gate_severity, AuditFinding};
use crate::satisfied_parts;

/// One requirement's constraints, evaluated on its own values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementEvaluation {
    /// `"<id> (<name>)"`, as in the other requirement lists.
    pub requirement: String,
    /// The kind of part whose values it reads: `Drone`, if it says `drone.mass <= 42.0 [kg]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    pub verdict: Verdict,
    pub constraints: Vec<ConstraintOutcome>,
}

/// The findings of `evaluations`, then those of the values that parts supply. A design space that
/// is too large to list is left to `refute`, which says so.
pub(crate) fn findings(
    model: &Model,
    evaluations: &[RequirementEvaluation],
    strict: bool,
) -> Vec<AuditFinding> {
    let definitions = satisfied_parts::as_definitions(model);
    let model = definitions.as_ref().map_or(model, |d| &d.model);
    let space = DesignSpace::new(model, &SpaceOptions::default()).ok();
    // With a copy of a requirement, the requirement itself is supplied.
    let copied = |name| definitions.as_ref()?.copies.get(name);
    let supplied = space.iter().flat_map(|s| s.requirements());
    let supplied = supplied.map(|(name, label)| copied(name).map_or(label, String::as_str));
    let supplied: BTreeSet<&str> = supplied.collect();
    let mut findings = Vec::new();
    for e in evaluations {
        let is_supplied = supplied.contains(e.requirement.as_str());
        let of_constraint = |c| of_own_values(e, c, is_supplied, strict);
        findings.extend(e.constraints.iter().filter_map(of_constraint));
    }
    // What cannot be evaluated on the requirement's own values is reported already.
    let is_broken = |label: &str| {
        let broken = |e: &&RequirementEvaluation| e.verdict == Verdict::Error;
        evaluations
            .iter()
            .filter(broken)
            .any(|e| e.requirement == label)
    };
    let by_design = space.iter().flat_map(|s| s.never_met());
    let by_design = by_design.filter(|f| !is_broken(f.constraint.requirement_label()));
    findings.extend(by_design.map(|f| of_design(f, strict)));
    findings
}

fn of_own_values(
    e: &RequirementEvaluation,
    c: &ConstraintOutcome,
    is_supplied: bool,
    strict: bool,
) -> Option<AuditFinding> {
    let text = &c.constraint;
    let (rule, severity, message) = match c.verdict {
        Verdict::Error => (
            "requirement-evaluation-error",
            gate_severity(strict),
            format!(
                "constraint `{text}` cannot be evaluated: {}",
                c.reasons.join("; ")
            ),
        ),
        Verdict::Fail if !is_supplied => match &e.about {
            Some(part) => (
                "requirement-fails",
                gate_severity(strict),
                format!("`{part}` does not meet `{text}`"),
            ),
            None => (
                "requirement-fails",
                Severity::Warning,
                format!("the requirement's own values do not meet `{text}`"),
            ),
        },
        _ => return None,
    };
    Some(finding(rule, severity, &e.requirement, message))
}

fn of_design(failure: NeverMet<'_>, strict: bool) -> AuditFinding {
    let severity = gate_severity(strict);
    let c = failure.constraint;
    let (part, text) = (failure.satisfied_by, &c.constraint);
    if let Some(reason) = &failure.not_evaluated {
        let message = format!("`{text}` cannot be evaluated for `{part}`: {reason}");
        let rule = "requirement-not-judged";
        return finding(rule, severity, c.requirement_label(), message);
    }
    let missed = failure.margin.map(|m| {
        let missed = crate::numbers::rounded(m.abs());
        format!(": misses by {missed} {}", c.unit)
    });
    let missed = missed.as_deref().unwrap_or_default().trim_end();
    let message = match failure.choices {
        false => format!("`{part}` does not meet `{text}`{missed}"),
        true => format!("no variant of `{part}` meets `{text}`{missed} at best"),
    };
    let rule = "requirement-fails";
    finding(rule, severity, c.requirement_label(), message)
}

fn finding(rule: &str, severity: Severity, requirement: &str, message: String) -> AuditFinding {
    AuditFinding {
        rule: rule.to_string(),
        severity,
        element: requirement.to_string(),
        message,
    }
}
