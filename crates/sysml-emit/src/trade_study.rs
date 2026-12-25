//! `trade-study` (Pareto frontier over the C3 design space) and `what-if` (Tornado sensitivity)
//! on the same engine as `refute` ([`crate::design_space`]): points are variation choices x
//! `--range` grid values, metrics are the context roots' budget totals (C1.6 rollup, D7
//! aggregates) and the margins of the model's bound requirement constraints (C2 evaluator).
//! No metric is looked up by attribute name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, Package, PackageMember};

use crate::budget::{analyze_budgets, BudgetLimits, UntrackedAttr};
use crate::design_space::{
    set_attribute, DesignPoint, PointEval, RangeAxis, RangeSpec, SpaceOptions, TotalLimits,
    UnboundAttr, VariationAxis,
};
use crate::emit_cli::is_sysml_std_package;
use crate::refute::{evaluate_space, ActiveConstraint as AC};
pub use crate::refute::{ActiveConstraint, UnevaluatedConstraint};
use crate::roles::{attr_key, AttrValue, RoleIndex};
use sysml_ir::Verdict;

/// Margin of one constraint at a point (`>= 0` passes), in the constraint's unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Margin {
    pub constraint_id: String,
    pub margin: Option<f64>,
    pub unit: String,
    pub verdict: Verdict,
}

/// One evaluated design point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradePoint {
    pub id: String,
    /// Variation -> chosen variant type.
    pub choices: BTreeMap<String, String>,
    /// Range path -> value (attribute unit).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ranges: BTreeMap<String, f64>,
    /// Totals of the context roots (`null` = not summable).
    pub mass_kg: Option<f64>,
    pub rated_power_w: Option<f64>,
    pub waste_heat_w: Option<f64>,
    pub unit_cost_usd: Option<f64>,
    pub margins: Vec<Margin>,
    pub feasible: bool,
    pub pareto_optimal: bool,
    pub failed_checks: Vec<String>,
    /// Constraints that are unknown here (the point is then not feasible).
    pub unknown_checks: Vec<String>,
}

/// Complete trade-study report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeStudyReport {
    /// `pass`: some design point keeps every constraint. `not_applicable`: no variants, no ranges.
    pub status: Verdict,
    pub variation_count: usize,
    pub total_combinations: usize,
    pub feasible_count: usize,
    pub pareto_count: usize,
    pub variations: Vec<VariationAxis>,
    pub ranges: Vec<RangeAxis>,
    pub contexts: Vec<String>,
    /// Pareto objectives actually used (`min mass_kg`, `max margin TOOL-001@...`).
    pub objectives: Vec<String>,
    pub constraints: Vec<ActiveConstraint>,
    pub unevaluated: Vec<UnevaluatedConstraint>,
    pub unbound: Vec<UnboundAttr>,
    pub unbound_requirements: Vec<String>,
    /// Attributes of mass or power dimension without a budget role (not in the totals).
    pub untracked: Vec<UntrackedAttr>,
    pub points: Vec<TradePoint>,
}

/// Everything `trade-study` / `what-if` take.
#[derive(Debug, Clone, Default)]
pub struct TradeOptions {
    pub limits: BudgetLimits,
    pub ranges: Vec<RangeSpec>,
    pub contexts: Vec<String>,
    /// Grid points per range (default 9 when 0).
    pub grid: usize,
}

impl TradeOptions {
    fn space(&self) -> SpaceOptions {
        SpaceOptions {
            ranges: self.ranges.clone(),
            contexts: self.contexts.clone(),
            grid: if self.grid == 0 { 9 } else { self.grid },
            limits: TotalLimits {
                max_mass_kg: self.limits.max_mass_kg,
                max_power_w: self.limits.max_power_w,
                max_cost_usd: self.limits.max_cost_usd,
            },
        }
    }
}

/// Backwards-compatible entry point (variations only, CLI limits).
pub fn run_trade_study(model: &Model, limits: &BudgetLimits) -> TradeStudyReport {
    run_trade_study_with(
        model,
        &TradeOptions {
            limits: limits.clone(),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| TradeStudyReport {
        status: Verdict::NotApplicable,
        variation_count: 0,
        total_combinations: 0,
        feasible_count: 0,
        pareto_count: 0,
        variations: Vec::new(),
        ranges: Vec::new(),
        contexts: Vec::new(),
        objectives: Vec::new(),
        constraints: Vec::new(),
        unevaluated: vec![UnevaluatedConstraint {
            id: "SPACE".into(),
            constraint: String::new(),
            reason: e,
        }],
        unbound: Vec::new(),
        unbound_requirements: Vec::new(),
        untracked: Vec::new(),
        points: Vec::new(),
    })
}

/// Expand the design space, evaluate every point and mark the Pareto frontier: minimise the
/// context totals (mass, power, cost) and maximise every comparison constraint's margin,
/// among feasible points (an objective is used only when every feasible point has it).
pub fn run_trade_study_with(
    model: &Model,
    opts: &TradeOptions,
) -> Result<TradeStudyReport, String> {
    sysml_ir::scope::analyze(model, |model| trade_study(model, opts))
}

fn trade_study(model: &Model, opts: &TradeOptions) -> Result<TradeStudyReport, String> {
    let ev = evaluate_space(model, &opts.space())?;
    let space = &ev.space;
    let base = analyze_budgets(model, &BudgetLimits::default());
    let mut untracked = base.mass.untracked.clone();
    untracked.extend(base.power.untracked.iter().cloned());

    let mut points: Vec<TradePoint> = ev
        .points
        .iter()
        .zip(&ev.evals)
        .map(|(p, e)| trade_point(space, &ev.active, p, e))
        .collect();

    // Objectives: (label, getter, minimise?)
    type Get = Box<dyn Fn(&TradePoint) -> Option<f64>>;
    let mut objectives: Vec<(String, Get, bool)> = vec![
        (
            "min mass_kg".into(),
            Box::new(|p: &TradePoint| p.mass_kg),
            true,
        ),
        (
            "min rated_power_w".into(),
            Box::new(|p: &TradePoint| p.rated_power_w),
            true,
        ),
        (
            "min unit_cost_usd".into(),
            Box::new(|p: &TradePoint| p.unit_cost_usd),
            true,
        ),
    ];
    for (k, &i) in ev.active.iter().enumerate() {
        let id = space.constraints[i].id.clone();
        objectives.push((
            format!("max margin {id}"),
            Box::new(move |p: &TradePoint| p.margins.get(k).and_then(|m| m.margin)),
            false,
        ));
    }
    let feasible: Vec<usize> = (0..points.len()).filter(|&i| points[i].feasible).collect();
    objectives.retain(|(_, g, _)| {
        !feasible.is_empty() && feasible.iter().all(|&i| g(&points[i]).is_some())
    });
    // Constant objectives decide nothing; leave them out of the list.
    objectives.retain(|(_, g, _)| {
        let vals: Vec<f64> = feasible.iter().filter_map(|&i| g(&points[i])).collect();
        vals.iter().any(|v| (v - vals[0]).abs() > 1e-9)
    });
    let dominates = |a: &TradePoint, b: &TradePoint| {
        let mut strictly = false;
        for (_, g, min) in &objectives {
            let (x, y) = (g(a).unwrap_or(0.0), g(b).unwrap_or(0.0));
            let (x, y) = if *min { (x, y) } else { (-x, -y) };
            if x > y + 1e-9 {
                return false;
            }
            if x < y - 1e-9 {
                strictly = true;
            }
        }
        strictly
    };
    let flags: Vec<bool> = feasible
        .iter()
        .map(|&i| {
            !feasible
                .iter()
                .any(|&j| j != i && dominates(&points[j], &points[i]))
        })
        .collect();
    for (k, &i) in feasible.iter().enumerate() {
        points[i].pareto_optimal = flags[k];
    }

    let constraints: Vec<ActiveConstraint> = ev
        .active
        .iter()
        .map(|&i| AC::of(&space.constraints[i]))
        .collect();
    Ok(TradeStudyReport {
        status: match space.has_space() {
            true => some_point_fits(&points),
            false => Verdict::NotApplicable,
        },
        variation_count: space.variations.len(),
        total_combinations: points.len(),
        feasible_count: points.iter().filter(|p| p.feasible).count(),
        pareto_count: points.iter().filter(|p| p.pareto_optimal).count(),
        variations: space.variations.clone(),
        ranges: space.ranges.clone(),
        contexts: space.contexts.clone(),
        objectives: objectives.into_iter().map(|(l, _, _)| l).collect(),
        constraints,
        unevaluated: ev.unevaluated.clone(),
        unbound: ev.unbound.clone(),
        unbound_requirements: space.unbound_requirements.clone(),
        untracked,
        points,
    })
}

fn trade_point(
    space: &crate::design_space::DesignSpace<'_>,
    active: &[usize],
    p: &DesignPoint,
    e: &PointEval,
) -> TradePoint {
    let mut failed = Vec::new();
    let mut unknown = Vec::new();
    let margins = active
        .iter()
        .map(|&i| {
            let c = &space.constraints[i];
            let o = &e.outcomes[i];
            match o.verdict {
                Verdict::Fail => failed.push(match o.margin {
                    Some(m) => format!(
                        "{} `{}` short by {} {}",
                        c.id,
                        c.constraint,
                        round6(-m),
                        c.unit
                    ),
                    None => format!("{} `{}`", c.id, c.constraint),
                }),
                Verdict::Unknown => unknown.push(format!("{}: {}", c.id, o.reasons.join("; "))),
                _ => {}
            }
            Margin {
                constraint_id: c.id.clone(),
                margin: o.margin.map(round6),
                unit: c.unit.clone(),
                verdict: o.verdict,
            }
        })
        .collect();
    TradePoint {
        id: space.point_id(p),
        choices: space.choices(p),
        ranges: space
            .ranges
            .iter()
            .zip(&p.values)
            .map(|(a, v)| (a.path.clone(), *v))
            .collect(),
        mass_kg: e.totals.mass_kg,
        rated_power_w: e.totals.power_w,
        waste_heat_w: e.totals.waste_heat_w,
        unit_cost_usd: e.totals.cost,
        margins,
        feasible: failed.is_empty() && unknown.is_empty(),
        pareto_optimal: false,
        failed_checks: failed,
        unknown_checks: unknown,
    }
}

/// One ranked Tornado sensitivity entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensitivityDriver {
    pub element: String,
    pub attribute: String,
    pub base_value: f64,
    /// `±delta_pct` for a perturbed attribute; `0` for a `--range` (low/high are its bounds).
    pub delta_pct: f64,
    pub affected_metric: String,
    pub low_total: f64,
    pub high_total: f64,
    pub swing: f64,
}

/// Complete `what-if` Tornado sensitivity report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhatIfReport {
    pub delta_pct: f64,
    /// The design point the sweep runs at (first variant of each variation).
    pub design_point: String,
    pub parameters_evaluated: usize,
    /// Metrics: context totals (`mass_kg`, `power_w`, `waste_heat_w`, `cost`) and the margin
    /// of every bound constraint (`margin <id>`).
    pub top_drivers: Vec<SensitivityDriver>,
}

/// Backwards-compatible entry point: ±`delta_pct` on every literal attribute.
pub fn run_what_if(model: &Model, delta_pct: f64, limits: &BudgetLimits) -> WhatIfReport {
    run_what_if_with(
        model,
        delta_pct,
        &TradeOptions {
            limits: limits.clone(),
            ..Default::default()
        },
    )
    .unwrap_or_else(|_| WhatIfReport {
        delta_pct,
        design_point: String::new(),
        parameters_evaluated: 0,
        top_drivers: Vec::new(),
    })
}

fn metrics(
    space: &crate::design_space::DesignSpace<'_>,
    e: &PointEval,
) -> Vec<(String, Option<f64>)> {
    let mut out = vec![
        ("mass_kg".to_string(), e.totals.mass_kg),
        ("power_w".to_string(), e.totals.power_w),
        ("waste_heat_w".to_string(), e.totals.waste_heat_w),
        ("cost".to_string(), e.totals.cost),
    ];
    for (c, o) in space.constraints.iter().zip(&e.outcomes) {
        if o.verdict != Verdict::Error {
            out.push((format!("margin {}", c.id), o.margin));
        }
    }
    out
}

/// Tornado sensitivity at the base design point. With `--range`s each range is a parameter
/// (low / high = its bounds); otherwise every numeric literal attribute of the model's concrete
/// part definitions is perturbed by ±`delta_pct` and kept when it moves a context total or a
/// bound constraint's margin.
pub fn run_what_if_with(
    model: &Model,
    delta_pct: f64,
    opts: &TradeOptions,
) -> Result<WhatIfReport, String> {
    sysml_ir::scope::analyze(model, |model| what_if(model, delta_pct, opts))
}

fn what_if(model: &Model, delta_pct: f64, opts: &TradeOptions) -> Result<WhatIfReport, String> {
    let space = crate::design_space::DesignSpace::new(model, &opts.space())?;
    let base = space.base_point();
    let mut drivers = Vec::new();
    let mut evaluated = 0usize;
    let push = |element: &str,
                attribute: &str,
                base_value: f64,
                d: f64,
                lo: &PointEval,
                hi: &PointEval,
                drivers: &mut Vec<SensitivityDriver>| {
        for ((name, l), (_, h)) in metrics(&space, lo).into_iter().zip(metrics(&space, hi)) {
            let (Some(l), Some(h)) = (l, h) else { continue };
            let swing = (h - l).abs();
            if swing > 1e-9 {
                drivers.push(SensitivityDriver {
                    element: element.to_string(),
                    attribute: attribute.to_string(),
                    base_value: round6(base_value),
                    delta_pct: d,
                    affected_metric: name,
                    low_total: round6(l),
                    high_total: round6(h),
                    swing: round6(swing),
                });
            }
        }
    };
    if !space.ranges.is_empty() {
        for (r, a) in space.ranges.iter().enumerate() {
            evaluated += 1;
            let mut lo = base.clone();
            lo.values[r] = a.lo;
            let mut hi = base.clone();
            hi.values[r] = a.hi;
            let (el, eh) = (space.evaluate(&lo), space.evaluate(&hi));
            push(&a.owner, &a.attribute, a.base, 0.0, &el, &eh, &mut drivers);
        }
    } else {
        let m0 = space.instantiate(&base);
        let params = literal_parameters(&m0);
        for (def, key, unit, v) in params {
            if v == 0.0 {
                continue;
            }
            evaluated += 1;
            let mut lo = m0.clone();
            set_attribute(
                &mut lo,
                &def,
                &key,
                v * (1.0 - delta_pct / 100.0),
                unit.as_deref(),
            );
            let mut hi = m0.clone();
            set_attribute(
                &mut hi,
                &def,
                &key,
                v * (1.0 + delta_pct / 100.0),
                unit.as_deref(),
            );
            let (el, eh) = (space.evaluate_model(&lo), space.evaluate_model(&hi));
            push(&def, &key, v, delta_pct, &el, &eh, &mut drivers);
        }
    }
    drivers.sort_by(|a, b| b.swing.total_cmp(&a.swing));
    drivers.truncate(15);
    Ok(WhatIfReport {
        delta_pct,
        design_point: space.point_id(&base),
        parameters_evaluated: evaluated,
        top_drivers: drivers,
    })
}

/// (definition, attribute key, unit, value) of every own numeric literal attribute of the
/// model's concrete user part definitions.
fn literal_parameters(model: &Model) -> Vec<(String, String, Option<String>, f64)> {
    let idx = RoleIndex::new(model);
    let mut out = Vec::new();
    fn walk<'a>(pkg: &'a Package, out: &mut Vec<&'a sysml_ir::PartDef>) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, out),
                PackageMember::PartDef(p) if !p.is_abstract && !p.is_variation => out.push(p),
                _ => {}
            }
        }
    }
    let mut defs = Vec::new();
    for pkg in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk(pkg, &mut defs);
    }
    for d in defs {
        let eff = idx.effective_attributes(d);
        for a in &d.attributes {
            let Some(key) = attr_key(a) else { continue };
            if a.is_evidence {
                continue;
            }
            if let Some(e) = eff.iter().find(|e| e.key == key) {
                if let AttrValue::Number(v) = e.value {
                    out.push((d.name.clone(), key, e.unit.clone(), v));
                }
            }
        }
    }
    out
}

/// Does any design point keep every constraint?
fn some_point_fits(points: &[TradePoint]) -> Verdict {
    let undecided = |p: &TradePoint| p.failed_checks.is_empty() && !p.unknown_checks.is_empty();
    match points.iter().any(|p| p.feasible) {
        true => Verdict::Pass,
        false if points.iter().any(undecided) => Verdict::Unknown,
        false => Verdict::Fail,
    }
}

/// Render [`TradeStudyReport`] as Markdown.
pub fn render_trade_study_markdown(r: &TradeStudyReport) -> String {
    let mut out = String::new();
    out.push_str("# Product-Line Trade Study & Pareto Frontier\n\n");
    if r.status == Verdict::NotApplicable {
        out.push_str("- **Status:** NOT APPLICABLE (no variation usage and no `--range`)\n");
    }
    out.push_str(&format!(
        "- **Variations:** {} | **Points:** {} | **Feasible:** {} | **Pareto-Optimal:** {}\n",
        r.variation_count, r.total_combinations, r.feasible_count, r.pareto_count
    ));
    if !r.contexts.is_empty() {
        out.push_str(&format!("- **Totals of:** {}\n", r.contexts.join(", ")));
    }
    if !r.objectives.is_empty() {
        out.push_str(&format!("- **Objectives:** {}\n", r.objectives.join(", ")));
    }
    for c in &r.constraints {
        out.push_str(&format!(
            "- **Constraint `{}`:** `{}`\n",
            c.id, c.constraint
        ));
    }
    for u in &r.unevaluated {
        out.push_str(&format!(
            "- **Not evaluated `{}`:** `{}` ({})\n",
            u.id, u.constraint, u.reason
        ));
    }
    for u in &r.unbound {
        out.push_str(&format!(
            "- **Unbound:** `{}.{}` (satisfied by `{}`)\n",
            u.requirement, u.attribute, u.satisfied_by
        ));
    }
    for u in &r.unbound_requirements {
        out.push_str(&format!("- **No binding:** {u}\n"));
    }
    for u in &r.untracked {
        out.push_str(&format!(
            "- **Untracked (no budget role):** `{}.{}` [{}]\n",
            u.element, u.attribute, u.unit
        ));
    }
    out.push('\n');
    let f = |v: Option<f64>, unit: &str| {
        v.map(|x| format!("{} {unit}", round6(x)).trim_end().to_string())
            .unwrap_or_else(|| "—".into())
    };
    for p in &r.points {
        let tag = if p.pareto_optimal {
            "PARETO"
        } else if p.feasible {
            "FEASIBLE"
        } else if p.failed_checks.is_empty() {
            "UNKNOWN"
        } else {
            "INFEASIBLE"
        };
        let margins = p
            .margins
            .iter()
            .filter_map(|m| {
                m.margin.map(|v| {
                    format!("{} {:+} {}", m.constraint_id, round6(v), m.unit)
                        .trim_end()
                        .to_string()
                })
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut extra = String::new();
        if !p.failed_checks.is_empty() {
            extra.push_str(&format!(" — fails: {}", p.failed_checks.join(", ")));
        }
        if !p.unknown_checks.is_empty() {
            extra.push_str(&format!(" — unknown: {}", p.unknown_checks.join(", ")));
        }
        out.push_str(&format!(
            "- **`[{}]` {}**: mass {}, power {}, cost {}; margins: {}{}\n",
            tag,
            p.id,
            f(p.mass_kg, "kg"),
            f(p.rated_power_w, "W"),
            f(p.unit_cost_usd, ""),
            if margins.is_empty() {
                "—".into()
            } else {
                margins
            },
            extra
        ));
    }
    out
}

/// Render [`WhatIfReport`] as Markdown.
pub fn render_what_if_markdown(r: &WhatIfReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# What-If Tornado Sensitivity (±{:.1}% Perturbation)\n\n",
        r.delta_pct
    ));
    if !r.design_point.is_empty() {
        out.push_str(&format!("- **Design point:** {}\n", r.design_point));
    }
    out.push_str(&format!(
        "- **Parameters Evaluated:** {} | **Top Drivers Shown:** {}\n\n",
        r.parameters_evaluated,
        r.top_drivers.len()
    ));
    for d in &r.top_drivers {
        out.push_str(&format!(
            "- **`{}.{}`** (base {}): moves `{}` from {} to {} (**swing {}**)\n",
            d.element,
            d.attribute,
            d.base_value,
            d.affected_metric,
            d.low_total,
            d.high_total,
            d.swing
        ));
    }
    out
}

fn round6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{
        AttributeUsage, BudgetRole, PartDef, PartUsage, RequirementBinding, RequirementDef,
        SatisfyStmt, VariantPart,
    };

    fn attr(name: &str, val: &str, unit: &str) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.into()),
            value: (!val.is_empty()).then(|| val.into()),
            unit: (!unit.is_empty()).then(|| unit.into()),
            ..Default::default()
        }
    }

    fn role(name: &str, val: &str, unit: &str, r: BudgetRole) -> AttributeUsage {
        AttributeUsage {
            budget_role: Some(r),
            ..attr(name, val, unit)
        }
    }

    fn def(name: &str, attributes: Vec<AttributeUsage>) -> PackageMember {
        PackageMember::PartDef(PartDef {
            name: name.into(),
            attributes,
            ..Default::default()
        })
    }

    fn variation(name: &str, v: &[(&str, &str)]) -> PackageMember {
        PackageMember::PartDef(PartDef {
            name: name.into(),
            is_variation: true,
            variants: v
                .iter()
                .map(|(n, t)| VariantPart {
                    name: (*n).into(),
                    type_name: (*t).into(),
                    doc: None,
                })
                .collect(),
            ..Default::default()
        })
    }

    /// 2 batteries x 2 tools in a `Kit`; runtime requirement bound to the kit's runtime.
    fn kit() -> Model {
        let usage = |n: &str, t: &str| PartUsage {
            name: Some(n.into()),
            type_names: vec![t.into()],
            ..Default::default()
        };
        Model::new(vec![Package {
            name: "ToolTrade".into(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    name: "RuntimeReq".into(),
                    short_name: Some("TOOL-001".into()),
                    attributes: vec![
                        attr("minRuntimeS", "300.0", "s"),
                        AttributeUsage {
                            is_evidence: true,
                            ..attr("actualRuntimeS", "", "s")
                        },
                    ],
                    require_constraints: vec!["actualRuntimeS >= minRuntimeS".into()],
                    ..Default::default()
                }),
                def(
                    "Batt2Ah",
                    vec![
                        attr("energyCapacity", "129600.0", "J"),
                        role("mass", "0.40", "kg", BudgetRole::Mass),
                    ],
                ),
                def(
                    "Batt5Ah",
                    vec![
                        attr("energyCapacity", "324000.0", "J"),
                        role("mass", "0.68", "kg", BudgetRole::Mass),
                    ],
                ),
                variation(
                    "BatteryVar",
                    &[("Compact2Ah", "Batt2Ah"), ("Pro5Ah", "Batt5Ah")],
                ),
                def(
                    "Drill",
                    vec![
                        role("ratedPower", "550.0", "W", BudgetRole::Power),
                        role("mass", "1.95", "kg", BudgetRole::Mass),
                    ],
                ),
                def(
                    "Impact",
                    vec![
                        role("ratedPower", "650.0", "W", BudgetRole::Power),
                        role("mass", "1.75", "kg", BudgetRole::Mass),
                    ],
                ),
                variation("ToolVar", &[("Drill", "Drill"), ("Impact", "Impact")]),
                PackageMember::PartDef(PartDef {
                    name: "Kit".into(),
                    attributes: vec![AttributeUsage {
                        budget_role: Some(BudgetRole::None),
                        ..attr("runtime", "battery.energyCapacity / tool.ratedPower", "s")
                    }],
                    parts: vec![usage("battery", "BatteryVar"), usage("tool", "ToolVar")],
                    satisfies: vec![SatisfyStmt {
                        is_typed: true,
                        requirement: "RuntimeReq".into(),
                        bindings: vec![RequirementBinding {
                            attribute: "actualRuntimeS".into(),
                            value: Some("runtime".into()),
                            total: None,
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }])
    }

    #[test]
    fn trade_study_evaluates_bound_constraints_and_pareto_over_totals_and_margins() {
        let rep = run_trade_study(&kit(), &BudgetLimits::default());
        assert_eq!(rep.status, Verdict::Pass);
        assert_eq!(rep.variation_count, 2);
        assert_eq!(rep.total_combinations, 4);
        // 324000/550 = 589 s, 324000/650 = 498 s pass; the 2 Ah pack fails both tools.
        let feasible: Vec<&str> = rep
            .points
            .iter()
            .filter(|p| p.feasible)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(feasible, ["Pro5Ah + Drill", "Pro5Ah + Impact"]);
        // Drill: more margin, Impact: lighter -> both on the frontier.
        assert_eq!(rep.pareto_count, 2);
        assert!(
            rep.objectives.contains(&"min mass_kg".to_string()),
            "{:?}",
            rep.objectives
        );
        let drill = rep
            .points
            .iter()
            .find(|p| p.id == "Pro5Ah + Drill")
            .unwrap();
        assert_eq!(drill.mass_kg, Some(2.63));
        assert!((drill.margins[0].margin.unwrap() - (324000.0 / 550.0 - 300.0)).abs() < 1e-4);
        let bad = rep
            .points
            .iter()
            .find(|p| p.id == "Compact2Ah + Impact")
            .unwrap();
        assert!(!bad.feasible && bad.failed_checks[0].starts_with("TOOL-001@Kit"));

        // A CLI mass limit is a constraint on the kit's total: only the impact kit remains.
        let rep = run_trade_study(
            &kit(),
            &BudgetLimits {
                max_mass_kg: Some(2.5),
                ..Default::default()
            },
        );
        let feasible: Vec<&str> = rep
            .points
            .iter()
            .filter(|p| p.feasible)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(feasible, ["Pro5Ah + Impact"]);
    }

    #[test]
    fn what_if_ranks_parameters_by_their_effect_on_totals_and_margins() {
        let wi = run_what_if(&kit(), 10.0, &BudgetLimits::default());
        assert_eq!(wi.design_point, "Compact2Ah + Drill");
        assert!(wi.parameters_evaluated >= 6);
        // The drill rating moves the power total most (2 x 55 W) ...
        let top = &wi.top_drivers[0];
        assert_eq!(
            (top.element.as_str(), top.attribute.as_str()),
            ("Drill", "ratedPower")
        );
        assert_eq!(top.affected_metric, "power_w");
        assert!((top.swing - 110.0).abs() < 1e-9, "{top:?}");
        // ... and the pack energy the runtime margin: 2 x 12960 J / 550 W = 47.1 s.
        let e = wi
            .top_drivers
            .iter()
            .find(|d| d.element == "Batt2Ah" && d.attribute == "energyCapacity")
            .unwrap();
        assert_eq!(e.affected_metric, "margin TOOL-001@Kit");
        assert!((e.swing - 2.0 * 12960.0 / 550.0).abs() < 1e-3, "{e:?}");
        // Attributes of the variant not chosen at the base point move nothing.
        assert!(wi
            .top_drivers
            .iter()
            .all(|d| d.element != "Batt5Ah" && d.element != "Impact"));

        // With a range the parameter is the range itself.
        let wi = run_what_if_with(
            &kit(),
            10.0,
            &TradeOptions {
                ranges: vec!["Drill.ratedPower=400..800".parse().unwrap()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(wi.parameters_evaluated, 1);
        assert!(wi
            .top_drivers
            .iter()
            .any(|d| d.affected_metric == "power_w" && (d.swing - 400.0).abs() < 1e-9));
    }

    #[test]
    fn no_variations_is_not_applicable() {
        let model = Model::new(vec![Package {
            name: "Flat".into(),
            members: vec![def("Heater", vec![attr("ratedPowerW", "2000.0", "W")])],
            ..Default::default()
        }]);
        let r = run_trade_study(&model, &BudgetLimits::default());
        assert_eq!(r.status, Verdict::NotApplicable);
        assert!(r.points.is_empty());
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["status"], "not_applicable");
        assert!(json["untracked"].is_array());
    }
}
