//! Live Trade Study summary computed from `sysml_analyze::trade_study` for models with variations.

use std::collections::BTreeMap;

use serde::Serialize;
use sysml_analyze::trade_study::{run_trade_study_with, TradeOptions};
use sysml_ir::{Model, Package, PackageMember, Verdict};

/// Compact margin entry shown inside a Trade Study table row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradeMarginSummary {
    pub id: String,
    pub margin: Option<f64>,
    pub unit: String,
    pub status: &'static str,
}

/// One evaluated design alternative for the playground Trade Study panel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradePointSummary {
    pub id: String,
    pub choices: BTreeMap<String, String>,
    pub mass_kg: Option<f64>,
    pub rated_power_w: Option<f64>,
    pub feasible: bool,
    pub pareto_optimal: bool,
    pub failed_checks: Vec<String>,
    pub margins: Vec<TradeMarginSummary>,
}

/// Compact Trade Study payload returned alongside `margins` when a model defines variations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradeStudySummary {
    pub variations: Vec<String>,
    pub feasible_count: usize,
    pub pareto_count: usize,
    pub points: Vec<TradePointSummary>,
}

fn has_variation(packages: &[Package]) -> bool {
    packages.iter().any(|pkg| {
        pkg.members.iter().any(|m| match m {
            PackageMember::PartDef(p) => p.is_variation && !p.variants.is_empty(),
            PackageMember::Package(sub) => has_variation(std::slice::from_ref(sub)),
            _ => false,
        })
    })
}

/// Evaluate all variation combinations when the model declares at least one `variation`.
/// Returns `None` immediately when no variations exist so non-variant models incur zero overhead.
pub fn evaluate_trade_study(model: &Model) -> Option<TradeStudySummary> {
    if !has_variation(&model.packages) {
        return None;
    }
    let report = run_trade_study_with(model, &TradeOptions::default()).ok()?;
    if report.points.is_empty() {
        return None;
    }
    let variations = report
        .variations
        .iter()
        .map(|v| v.variation.clone())
        .collect();
    let points = report
        .points
        .into_iter()
        .map(|p| {
            let margins = p
                .margins
                .into_iter()
                .map(|m| TradeMarginSummary {
                    id: m
                        .constraint_id
                        .split('@')
                        .next()
                        .unwrap_or(&m.constraint_id)
                        .to_string(),
                    margin: m.margin.filter(|v| v.is_finite()),
                    unit: m.unit,
                    status: match m.verdict {
                        Verdict::Pass => "pass",
                        Verdict::Fail => "fail",
                        _ => "unknown",
                    },
                })
                .collect();
            TradePointSummary {
                id: p.id,
                choices: p.choices,
                mass_kg: p.mass_kg.filter(|v| v.is_finite()),
                rated_power_w: p.rated_power_w.filter(|v| v.is_finite()),
                feasible: p.feasible,
                pareto_optimal: p.pareto_optimal,
                failed_checks: p.failed_checks,
                margins,
            }
        })
        .collect();
    Some(TradeStudySummary {
        variations,
        feasible_count: report.feasible_count,
        pareto_count: report.pareto_count,
        points,
    })
}
