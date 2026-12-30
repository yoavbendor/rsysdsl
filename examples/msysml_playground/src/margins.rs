//! Live requirement verdicts and numeric margins computed from `sysml_analyze::design_space`.

use serde::Serialize;
use sysml_analyze::design_space::{ConstraintSource, DesignSpace, SpaceOptions};
use sysml_ir::{Model, Verdict};

/// Margin percentage below which a passing requirement is highlighted as thin (amber).
const THIN_MARGIN_PCT: f64 = 10.0;

/// One evaluated quantitative requirement constraint for the playground status strip.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RequirementMargin {
    /// Short requirement ID (`"PWR-01"`, `"SAF-04"`, ...).
    pub id: String,
    /// Requirement definition name for `.msysml` symbol jumping (`"PWR_Budget"`, ...).
    pub req_name: String,
    /// Owning definition that satisfies the requirement.
    pub satisfied_by: String,
    /// Human-readable constraint text from `DesignSpace`.
    pub constraint: String,
    /// Measured value in `unit`, when recoverable from `limit` and `margin`.
    pub value: Option<f64>,
    /// Limit value in `unit`, when the constraint compares against a literal attribute.
    pub limit: Option<f64>,
    /// Signed slack in `unit` (`>= 0` passes).
    pub margin: Option<f64>,
    /// Signed slack as a percentage of `|limit|`, when `limit != 0`.
    pub margin_pct: Option<f64>,
    /// Unit symbol (empty when dimensionless).
    pub unit: String,
    /// One of `"pass"`, `"thin"`, `"fail"`, or `"unknown"`.
    pub status: &'static str,
    /// Why the status is `"unknown"`, or what fails.
    pub reasons: Vec<String>,
}

/// Evaluate all bound requirements at the model's default values.
/// The list is empty if the model has no bound requirements; an error says why nothing could be calculated.
pub fn evaluate_margins(model: &Model) -> Result<Vec<RequirementMargin>, String> {
    let space = DesignSpace::new(model, &SpaceOptions::default())?;
    let eval = space.evaluate(&space.base_point());
    let mut out = Vec::with_capacity(space.constraints.len());

    for (c, outcome) in space.constraints.iter().zip(eval.outcomes.iter()) {
        let (req_name, satisfied_by) = match &c.source {
            ConstraintSource::Requirement {
                requirement,
                satisfied_by,
                ..
            } => (requirement.clone(), satisfied_by.clone()),
            ConstraintSource::Total { .. } => continue,
        };
        let short_id = c.id.split('@').next().unwrap_or(&c.id).to_string();
        let limit = c.limit_value.filter(|v| v.is_finite());
        let margin = outcome.margin.filter(|v| v.is_finite());
        // DesignSpace sets limit_sign = +1 for `<=` (margin = limit - value) and -1 for `>=` (margin = value - limit).
        let value = match (limit, margin) {
            (Some(l), Some(m)) if c.limit_sign != 0.0 => Some(l - c.limit_sign * m),
            _ => None,
        };
        let margin_pct = match (limit, margin) {
            (Some(l), Some(m)) if l.abs() > 0.0 => Some((m / l.abs()) * 100.0),
            _ => None,
        };
        let status = match outcome.verdict {
            Verdict::Fail => "fail",
            Verdict::Pass => match margin_pct {
                Some(pct) if pct < THIN_MARGIN_PCT => "thin",
                _ => "pass",
            },
            _ => "unknown",
        };
        out.push(RequirementMargin {
            id: short_id,
            req_name,
            satisfied_by,
            constraint: c.constraint.clone(),
            value,
            limit,
            margin,
            margin_pct,
            unit: c.unit.clone(),
            status,
            reasons: outcome.reasons.clone(),
        });
    }
    Ok(out)
}
