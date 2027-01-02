//! `refute`: requirement contradiction & feasibility prover over the C3 design space.
//!
//! The space ([`crate::design_space`]) is the model's variation usages (discrete) and `--range`
//! attributes (continuous); the constraints are the model's own bound `require constraint`s
//! (D6, evaluated by the C2 evaluator) plus CLI limits on the context totals. Verdicts are
//! three-valued: a point is a witness only when every constraint passes; the set is refuted
//! only when every point has a constraint that definitely fails; otherwise it is `unknown`.
//! When refuted it computes:
//! 1. a **minimal unsatisfiable core** (deletion-minimal: dropping any member leaves a point
//!    with no failing constraint of the core),
//! 2. the **minimum relaxation** of each core constraint (all other core constraints passing),
//!    expressed on the constraint's limit attribute when it has one.
//!
//! Continuous ranges are sampled on a grid (`--grid`, endpoints included); wherever two
//! adjacent grid points along one range differ in feasibility, the boundary is located by
//! bisection to a relative tolerance of [`BOUNDARY_REL_TOL`] of the range width. A feasible
//! region narrower than one grid step can be missed: such results say "on the grid".

use serde::{Deserialize, Serialize};
use sysml_ir::Model;

use crate::design_space::{
    with_satisfiers, DesignPoint, DesignSpace, PointEval, RangeAxis, RangeSpec, SpaceConstraint,
    SpaceOptions, TotalLimits, UnboundAttr, VariationAxis,
};
use crate::numbers::rounded;
use sysml_ir::Verdict;

/// Bisection stops when the bracket is narrower than this fraction of the range width.
const BOUNDARY_REL_TOL: f64 = 1e-6;
/// At most this many boundary searches per run (each one is ~20 evaluations).
const MAX_BOUNDARY_SEARCHES: usize = 200;

/// Candidate bounds from the CLI.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RefuteLimits {
    /// Limit on the total mass of the context roots.
    pub max_mass_kg: Option<f64>,
    /// Limit on the total power of the context roots.
    pub max_power_w: Option<f64>,
    /// Limit on the total cost of the context roots.
    pub max_cost_usd: Option<f64>,
}

/// Everything `refute` takes.
#[derive(Debug, Clone, Default)]
pub struct RefuteOptions {
    pub limits: RefuteLimits,
    pub ranges: Vec<RangeSpec>,
    pub contexts: Vec<String>,
    /// Grid points per range (default 9 when 0).
    pub grid: usize,
}

/// One constraint of the problem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveConstraint {
    pub id: String,
    pub constraint: String,
    /// Unit of margins / limits (`""` when dimensionless or unknown).
    pub unit: String,
    /// Requirement attribute holding the limit, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
}

impl ActiveConstraint {
    pub(crate) fn of(c: &SpaceConstraint) -> Self {
        ActiveConstraint {
            id: c.id.clone(),
            constraint: c.constraint.clone(),
            unit: c.unit.clone(),
            limit_attribute: c.limit_attribute.clone(),
            limit: c.limit_value,
        }
    }
}

/// A constraint or CLI flag that takes no part in the decision (listed, never dropped silently).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnevaluatedConstraint {
    pub id: String,
    pub constraint: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelaxationSuggestion {
    pub constraint_id: String,
    pub constraint: String,
    /// The limit to move (requirement attribute or CLI limit); `None` when the constraint has
    /// no literal limit operand (then only `delta` on its margin is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_limit: Option<f64>,
    /// `more than` or `less than` if the constraint is `<` or `>`: the limit has to go beyond
    /// `required_limit`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub beyond: String,
    /// Smallest violation to forgive (>= 0), in `unit`.
    pub delta: f64,
    pub unit: String,
    /// The point that becomes feasible.
    pub witness_variant: String,
    /// The constraints that this point does not keep even so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub still_broken: Vec<String>,
}

impl RelaxationSuggestion {
    /// As a line of the report.
    fn line(&self) -> String {
        let unit = &self.unit;
        let change = match (self.current_limit, self.required_limit) {
            (Some(now), Some(then)) => {
                let limit = self.limit_attribute.as_deref().unwrap_or("limit");
                let (now, then) = (format!("{now} {unit}"), format!("{then} {unit}"));
                let (now, then) = (now.trim_end(), then.trim_end());
                let beyond = Some(&self.beyond).filter(|b| !b.is_empty());
                let beyond = beyond.map(|b| format!("{b} ")).unwrap_or_default();
                format!("(`{limit}`) from `{now}` to **{beyond}`{then}`**")
            }
            _ => {
                let by = format!("{} {unit}", self.delta);
                format!("(`{}`) by `{}`", self.constraint, by.trim_end())
            }
        };
        let (id, point) = (&self.constraint_id, &self.witness_variant);
        match self.still_broken.join("`, `") {
            none if none.is_empty() => {
                format!("- Relax **`{id}`** {change} -> feasible via **`{point}`**\n")
            }
            broken => format!(
                "- Relax **`{id}`** {change} -> not enough alone: **`{point}`** still breaks `{broken}`\n"
            ),
        }
    }
}

/// A located feasibility boundary along one range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeasibilityBoundary {
    /// The point (variants and the other ranges' grid values) the search ran at.
    pub at: String,
    pub range: String,
    pub value: f64,
    pub unit: String,
    /// `below` / `above`: on which side of `value` the point is feasible.
    pub feasible_side: String,
    /// Width of the final bisection bracket.
    pub tolerance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefuteReport {
    /// `pass`: some design point keeps every constraint. `fail`: refuted, every point breaks one;
    /// see the core. `unknown`: no point keeps all, but some point breaks none: values that are
    /// missing decide. `not_applicable`: no variants and no `--range`, or no bound constraint.
    pub status: Verdict,
    /// Design points evaluated (grid points; bisection steps not included).
    pub total_variants_searched: usize,
    pub variations: Vec<VariationAxis>,
    pub ranges: Vec<RangeAxis>,
    /// Context roots whose totals the CLI limits constrain.
    pub contexts: Vec<String>,
    pub witness_variants: Vec<String>,
    pub active_constraints: Vec<ActiveConstraint>,
    /// Constraints that cannot be evaluated (modelling errors) and deprecated CLI bounds.
    pub unevaluated: Vec<UnevaluatedConstraint>,
    /// Requirement attributes a bound constraint reads that nothing supplies.
    pub unbound: Vec<UnboundAttr>,
    /// Satisfied requirements without any binding (not part of the problem).
    pub unbound_requirements: Vec<String>,
    /// Points that fail nothing but have unknown constraints (when `unknown`).
    pub undecided: Vec<String>,
    pub minimal_unsat_core: Vec<ActiveConstraint>,
    pub relaxations: Vec<RelaxationSuggestion>,
    pub boundaries: Vec<FeasibilityBoundary>,
    /// How continuous ranges were searched (absent without ranges).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

/// Backwards-compatible entry point: CLI limits only, default grid.
pub fn refute_requirements(model: &Model, limits: &RefuteLimits) -> RefuteReport {
    refute_with(
        model,
        &RefuteOptions {
            limits: limits.clone(),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| {
        empty_report(vec![UnevaluatedConstraint {
            id: "SPACE".into(),
            constraint: String::new(),
            reason: e,
        }])
    })
}

fn empty_report(unevaluated: Vec<UnevaluatedConstraint>) -> RefuteReport {
    RefuteReport {
        status: Verdict::NotApplicable,
        total_variants_searched: 0,
        variations: Vec::new(),
        ranges: Vec::new(),
        contexts: Vec::new(),
        witness_variants: Vec::new(),
        active_constraints: Vec::new(),
        unevaluated,
        unbound: Vec::new(),
        unbound_requirements: Vec::new(),
        undecided: Vec::new(),
        minimal_unsat_core: Vec::new(),
        relaxations: Vec::new(),
        boundaries: Vec::new(),
        resolution: None,
    }
}

/// Evaluated space shared by `refute` and `trade-study`.
pub(crate) struct Evaluated<'m> {
    pub space: DesignSpace<'m>,
    pub points: Vec<DesignPoint>,
    pub evals: Vec<PointEval>,
    /// Constraints that decide (no `error` at any point).
    pub active: Vec<usize>,
    pub unevaluated: Vec<UnevaluatedConstraint>,
    pub unbound: Vec<UnboundAttr>,
}

pub(crate) fn evaluate_space<'m>(
    model: &'m Model,
    opts: &SpaceOptions,
) -> Result<Evaluated<'m>, String> {
    let space = DesignSpace::new(model, opts)?;
    let points = if space.has_space() {
        space.grid_points()
    } else {
        Vec::new()
    };
    let evals: Vec<PointEval> = points.iter().map(|p| space.evaluate(p)).collect();
    let mut active = Vec::new();
    let mut unevaluated = Vec::new();
    for (i, c) in space.constraints.iter().enumerate() {
        let err = evals.iter().find_map(|e| {
            (e.outcomes[i].verdict == Verdict::Error).then(|| e.outcomes[i].reasons.join("; "))
        });
        match err {
            Some(reason) => unevaluated.push(UnevaluatedConstraint {
                id: c.id.clone(),
                constraint: c.constraint.clone(),
                reason,
            }),
            None => active.push(i),
        }
    }
    let mut unbound: Vec<UnboundAttr> = evals
        .iter()
        .flat_map(|e| e.unbound.iter().cloned())
        .collect();
    unbound.sort();
    unbound.dedup_by_key(|u| {
        let of = (&u.requirement, &u.attribute, &u.satisfied_by);
        (of.0.clone(), of.1.clone(), of.2.clone())
    });
    Ok(Evaluated {
        space,
        points,
        evals,
        active,
        unevaluated,
        unbound,
    })
}

/// Decide feasibility of `model`'s bound requirements (+ CLI limits) over its design space.
pub fn refute_with(model: &Model, opts: &RefuteOptions) -> Result<RefuteReport, String> {
    sysml_ir::scope::analyze(model, |model| refute(model, opts))
}

fn refute(model: &Model, opts: &RefuteOptions) -> Result<RefuteReport, String> {
    let sopts = SpaceOptions {
        ranges: opts.ranges.clone(),
        contexts: opts.contexts.clone(),
        grid: if opts.grid == 0 { 9 } else { opts.grid },
        limits: TotalLimits {
            max_mass_kg: opts.limits.max_mass_kg,
            max_power_w: opts.limits.max_power_w,
            max_cost_usd: opts.limits.max_cost_usd,
        },
    };
    let (definitions, sopts) = with_satisfiers(model, sopts)?;
    let ev = evaluate_space(definitions.as_ref().unwrap_or(model), &sopts)?;
    let space = &ev.space;
    let active_constraints: Vec<ActiveConstraint> = ev
        .active
        .iter()
        .map(|&i| ActiveConstraint::of(&space.constraints[i]))
        .collect();
    let mut report = RefuteReport {
        status: Verdict::NotApplicable,
        total_variants_searched: ev.points.len(),
        variations: space.variations.clone(),
        ranges: space.ranges.clone(),
        contexts: space.contexts.clone(),
        witness_variants: Vec::new(),
        active_constraints,
        unevaluated: ev.unevaluated.clone(),
        unbound: ev.unbound.clone(),
        unbound_requirements: space.unbound_requirements.clone(),
        undecided: Vec::new(),
        minimal_unsat_core: Vec::new(),
        relaxations: Vec::new(),
        boundaries: Vec::new(),
        resolution: (!space.ranges.is_empty()).then(|| {
            format!(
                "{} grid points per range (endpoints included); boundaries bisected to {:e} of the range width; a feasible region narrower than one grid step can be missed",
                space.grid, BOUNDARY_REL_TOL
            )
        }),
    };
    if !space.has_space() || ev.active.is_empty() {
        return Ok(report);
    }

    let active = &ev.active;
    report.witness_variants = ev
        .points
        .iter()
        .zip(&ev.evals)
        .filter(|(_, e)| e.feasible(active))
        .map(|(p, _)| space.point_id(p))
        .collect();
    report.boundaries = boundaries(space, &ev.points, &ev.evals, active);

    if !report.witness_variants.is_empty() {
        report.status = Verdict::Pass;
        return Ok(report);
    }
    let all_refuted = ev.evals.iter().all(|e| e.refuted_by(active));
    if !all_refuted {
        report.status = Verdict::Unknown;
        report.undecided = ev
            .points
            .iter()
            .zip(&ev.evals)
            .filter(|(_, e)| !e.refuted_by(active))
            .map(|(p, e)| {
                let why: Vec<String> = active
                    .iter()
                    .filter(|&&i| e.outcomes[i].verdict == Verdict::Unknown)
                    .map(|&i| {
                        format!(
                            "{}: {}",
                            space.constraints[i].id,
                            e.outcomes[i].reasons.join("; ")
                        )
                    })
                    .collect();
                format!("{} ({})", space.point_id(p), why.join(" | "))
            })
            .collect();
        return Ok(report);
    }

    // Deletion-minimal core: every point keeps a definite failure inside the core.
    let mut core: Vec<usize> = active.clone();
    let mut k = 0;
    while k < core.len() {
        let mut trial = core.clone();
        trial.remove(k);
        if !trial.is_empty() && ev.evals.iter().all(|e| e.refuted_by(&trial)) {
            core = trial;
        } else {
            k += 1;
        }
    }
    report.status = Verdict::Fail;
    report.minimal_unsat_core = core
        .iter()
        .map(|&i| ActiveConstraint::of(&space.constraints[i]))
        .collect();

    let relaxed = core.iter().filter_map(|&c| relaxation(&ev, &core, c));
    report.relaxations = relaxed.collect();
    Ok(report)
}

/// The least that the limit of the constraint `c` has to give so that a point keeps everything. If
/// no point keeps all the others, the one that keeps those of the core, and what it still breaks.
fn relaxation(ev: &Evaluated<'_>, core: &[usize], c: usize) -> Option<RelaxationSuggestion> {
    let best_with = |kept: &[usize]| {
        let others: Vec<usize> = kept.iter().copied().filter(|&o| o != c).collect();
        let points = ev.evals.iter().enumerate();
        let points = points.filter(|(_, e)| e.feasible(&others));
        let needs = points.filter_map(|(i, e)| Some(((-e.outcomes[c].margin?).max(0.0), i)));
        needs.min_by(|a, b| a.0.total_cmp(&b.0))
    };
    let (need, point) = best_with(&ev.active).or_else(|| best_with(core))?;
    let broken = |&&i: &&usize| i != c && ev.evals[point].outcomes[i].verdict != Verdict::Pass;
    let still = ev.active.iter().filter(broken);
    let sc = &ev.space.constraints[c];
    let required = sc.limit_value.map(|l| l + sc.limit_sign * need);
    Some(RelaxationSuggestion {
        constraint_id: sc.id.clone(),
        constraint: sc.constraint.clone(),
        limit_attribute: sc.limit_attribute.clone(),
        current_limit: sc.limit_value.map(rounded),
        required_limit: required.map(rounded),
        beyond: match sc.is_strict() {
            false => "",
            true if sc.limit_sign > 0.0 => "more than",
            true => "less than",
        }
        .to_string(),
        delta: rounded(need),
        unit: sc.unit.clone(),
        witness_variant: ev.space.point_id(&ev.points[point]),
        still_broken: still.map(|&i| ev.space.constraints[i].id.clone()).collect(),
    })
}

/// Locate feasibility changes along each range by bisection between adjacent grid points.
pub(crate) fn boundaries(
    space: &DesignSpace<'_>,
    points: &[DesignPoint],
    evals: &[PointEval],
    active: &[usize],
) -> Vec<FeasibilityBoundary> {
    let mut out = Vec::new();
    if space.ranges.is_empty() {
        return out;
    }
    let feasible: Vec<bool> = evals.iter().map(|e| e.feasible(active)).collect();
    let mut searches = 0;
    for r in 0..space.ranges.len() {
        let axis = &space.ranges[r];
        let width = (axis.hi - axis.lo).abs();
        // The last range changes at every point, the one before after each grid of it.
        let step = space.grid.pow((space.ranges.len() - 1 - r) as u32);
        let tol = (width * BOUNDARY_REL_TOL).max(f64::MIN_POSITIVE);
        for (i, p) in points.iter().enumerate() {
            // The next grid point along range r, with everything else equal.
            if i / step % space.grid == space.grid - 1 {
                continue;
            }
            let (j, next) = (i + step, points[i + step].values[r]);
            if feasible[i] == feasible[j] {
                continue;
            }
            if searches >= MAX_BOUNDARY_SEARCHES {
                return out;
            }
            searches += 1;
            let (mut lo, mut hi) = (p.values[r], next);
            let lo_feasible = feasible[i];
            while hi - lo > tol {
                let mid = 0.5 * (lo + hi);
                let mut q = p.clone();
                q.values[r] = mid;
                if space.evaluate(&q).feasible(active) == lo_feasible {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let mut at = p.clone();
            at.values[r] = f64::NAN;
            let label = space
                .point_id(&at)
                .replace(&format!("{}=NaN", axis.path), &format!("{}=*", axis.path));
            out.push(FeasibilityBoundary {
                at: label,
                range: axis.path.clone(),
                value: rounded(0.5 * (lo + hi)),
                unit: axis.unit.clone().unwrap_or_default(),
                feasible_side: if lo_feasible { "below" } else { "above" }.to_string(),
                tolerance: hi - lo,
            });
        }
    }
    out
}

/// Render [`RefuteReport`] as Markdown.
pub fn render_refute_markdown(r: &RefuteReport) -> String {
    let mut out = String::new();
    out.push_str("# Requirement Feasibility & Refutation Report\n\n");
    out.push_str(&format!(
        "- **Status:** {} ({} design points searched)\n",
        match r.status {
            Verdict::Pass => "FEASIBLE (SAT)",
            Verdict::Fail => "REFUTED (UNSAT — No Feasible Design)",
            Verdict::Unknown | Verdict::Error => "UNKNOWN (no point passes every constraint, some fail none: unknown operands decide)",
            Verdict::NotApplicable =>
                "NOT APPLICABLE (no design space or no bound constraint)",
        },
        r.total_variants_searched
    ));
    for v in &r.variations {
        out.push_str(&format!(
            "- **Variation `{}`** at {}: {}\n",
            v.variation,
            v.usages.join(", "),
            v.variants
                .iter()
                .map(|(l, t)| format!("{l} ({t})"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for a in &r.ranges {
        out.push_str(&format!(
            "- **Range `{}`:** {} .. {}{} (model value {})\n",
            a.path,
            a.lo,
            a.hi,
            a.unit.iter().map(|u| format!(" {u}")).collect::<String>(),
            a.base
        ));
    }
    if let Some(res) = &r.resolution {
        out.push_str(&format!("- **Resolution:** {res}\n"));
    }
    for c in &r.active_constraints {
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
            "- **Unbound:** `{}.{}` (satisfied by `{}`): {}\n",
            u.requirement, u.attribute, u.satisfied_by, u.reason
        ));
    }
    for u in &r.unbound_requirements {
        out.push_str(&format!("- **No binding (not in the problem):** {u}\n"));
    }
    match r.status {
        Verdict::Pass => out.push_str(&format!(
            "- **Feasible witnesses:** {}\n",
            r.witness_variants.join(", ")
        )),
        Verdict::Unknown | Verdict::Error => {
            for u in &r.undecided {
                out.push_str(&format!("- **Undecided:** {u}\n"));
            }
        }
        Verdict::NotApplicable => {}
        Verdict::Fail => {
            out.push_str("\n## Minimal Unsatisfiable Core (Conflicting Requirements)\n\n");
            for c in &r.minimal_unsat_core {
                out.push_str(&format!("- **`{}`**: `{}`\n", c.id, c.constraint));
            }
            out.push_str("\n## Minimum Relaxations to Restore Feasibility\n\n");
            for rx in &r.relaxations {
                out.push_str(&rx.line());
            }
        }
    }
    if !r.boundaries.is_empty() {
        out.push_str("\n## Feasibility Boundaries\n\n");
        for b in &r.boundaries {
            out.push_str(&format!(
                "- `{}` = **{}** (feasible {}; ±{:.1e}) at `{}`\n",
                b.range,
                format!("{} {}", b.value, b.unit).trim_end(),
                b.feasible_side,
                b.tolerance,
                b.at
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_model::{attr, role, usage};
    use sysml_ir::{
        AttributeUsage, BudgetRole, Package, PackageMember, PartDef, RequirementBinding,
        RequirementDef, SatisfyStmt, VariantPart,
    };

    /// Battery x tool product line; `Config` binds TOOL-001's measured runtime to
    /// `battery.energyCapacity / tool.ratedPower`.
    fn tool_line(extra_req_attr: bool) -> Model {
        let mut req_attrs = vec![
            attr("minRuntimeS", "300.0", "s"),
            AttributeUsage {
                is_evidence: true,
                ..attr("actualRuntimeS", "", "s")
            },
        ];
        let mut constraints = vec!["actualRuntimeS >= minRuntimeS".into()];
        if extra_req_attr {
            req_attrs.push(AttributeUsage {
                is_evidence: true,
                ..attr("measuredTempK", "", "K")
            });
            req_attrs.push(attr("maxTempK", "330.0", "K"));
            constraints.push("measuredTempK <= maxTempK".into());
        }
        let members = vec![
            PackageMember::RequirementDef(RequirementDef {
                name: "RuntimeReq".into(),
                short_name: Some("TOOL-001".into()),
                attributes: req_attrs,
                require_constraints: constraints,
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Batt2Ah".into(),
                attributes: vec![
                    attr("energyCapacity", "129600.0", "J"),
                    role("mass", "0.40", "kg", BudgetRole::Mass),
                ],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Batt5Ah".into(),
                attributes: vec![
                    attr("energyCapacity", "324000.0", "J"),
                    role("mass", "0.68", "kg", BudgetRole::Mass),
                ],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "BatteryVar".into(),
                is_variation: true,
                variants: vec![
                    VariantPart {
                        name: "Compact2Ah".into(),
                        type_name: "Batt2Ah".into(),
                        doc: None,
                    },
                    VariantPart {
                        name: "Pro5Ah".into(),
                        type_name: "Batt5Ah".into(),
                        doc: None,
                    },
                ],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Drill".into(),
                attributes: vec![
                    role("ratedPower", "550.0", "W", BudgetRole::Power),
                    role("mass", "1.95", "kg", BudgetRole::Mass),
                ],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "ToolVar".into(),
                is_variation: true,
                variants: vec![VariantPart {
                    name: "Drill".into(),
                    type_name: "Drill".into(),
                    doc: None,
                }],
                ..Default::default()
            }),
            PackageMember::PartDef(PartDef {
                name: "Config".into(),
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
        ];
        Model::new(vec![Package {
            name: "RefuteDemo".into(),
            members,
            ..Default::default()
        }])
    }

    #[test]
    fn refutes_mass_against_bound_runtime_with_core_and_relaxations() {
        let model = tool_line(false);
        // runtime >= 300 s needs Pro5Ah (2.63 kg); mass <= 2.40 kg needs Compact2Ah (235.6 s).
        let rep = refute_requirements(
            &model,
            &RefuteLimits {
                max_mass_kg: Some(2.40),
                ..Default::default()
            },
        );
        assert_eq!(rep.status, Verdict::Fail, "{rep:#?}");
        assert_eq!(rep.total_variants_searched, 2);
        let core: Vec<&str> = rep
            .minimal_unsat_core
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(core, ["TOOL-001@Config", "CLI-MAX-MASS"]);
        let mass = rep
            .relaxations
            .iter()
            .find(|r| r.constraint_id == "CLI-MAX-MASS")
            .unwrap();
        assert_eq!(mass.required_limit, Some(2.63));
        assert_eq!(mass.witness_variant, "Pro5Ah + Drill");
        let rt = rep
            .relaxations
            .iter()
            .find(|r| r.constraint_id == "TOOL-001@Config")
            .unwrap();
        assert_eq!(rt.limit_attribute.as_deref(), Some("minRuntimeS"));
        assert_eq!(rt.current_limit, Some(300.0));
        assert!(
            (rt.required_limit.unwrap() - 129600.0 / 550.0).abs() < 1e-6,
            "{rt:?}"
        );
        assert_eq!(rt.witness_variant, "Compact2Ah + Drill");
        // Relaxing the mass limit makes it feasible.
        let ok = refute_requirements(
            &model,
            &RefuteLimits {
                max_mass_kg: Some(2.70),
                ..Default::default()
            },
        );
        assert_eq!(ok.status, Verdict::Pass);
        assert_eq!(ok.witness_variants, ["Pro5Ah + Drill"]);
    }

    #[test]
    fn continuous_range_boundary_is_bisected() {
        let model = tool_line(false);
        let rep = refute_with(
            &model,
            &RefuteOptions {
                ranges: vec!["Batt5Ah.energyCapacity=100000..400000".parse().unwrap()],
                grid: 4,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(rep.status, Verdict::Pass);
        assert_eq!(rep.total_variants_searched, 8);
        // 300 s x 550 W = 165000 J: feasible above.
        let b = rep
            .boundaries
            .iter()
            .find(|b| b.at.starts_with("Pro5Ah + Drill"))
            .expect("boundary on the Pro5Ah line");
        assert!(
            (b.value - 165000.0).abs() <= 300000.0 * BOUNDARY_REL_TOL,
            "{b:?}"
        );
        assert_eq!(b.feasible_side, "above");
        assert!(b.tolerance <= 300000.0 * BOUNDARY_REL_TOL);
        assert!(rep.resolution.is_some());
        // The 2 Ah line never changes: no boundary there.
        assert!(rep
            .boundaries
            .iter()
            .all(|b| !b.at.starts_with("Compact2Ah")));
    }

    #[test]
    fn unbound_evidence_is_unknown_never_satisfied() {
        let rep = refute_requirements(&tool_line(true), &RefuteLimits::default());
        // Pro5Ah passes the runtime atom but the temperature atom has no value anywhere.
        assert_eq!(rep.status, Verdict::Unknown, "{rep:#?}");
        assert!(rep.witness_variants.is_empty());
        assert_eq!(rep.undecided.len(), 1, "{:?}", rep.undecided);
        assert!(rep.unbound.iter().any(|u| u.attribute == "measuredTempK"));
    }

    /// P3 regression: no design space -> `not_applicable`, never `feasible: false`.
    #[test]
    fn no_design_space_is_not_applicable_not_infeasible() {
        let model = Model::new(vec![Package {
            name: "WaterHeater".into(),
            members: vec![PackageMember::PartDef(PartDef {
                name: "Heater".into(),
                attributes: vec![attr("ratedPowerW", "2000.0", "W")],
                ..Default::default()
            })],
            ..Default::default()
        }]);
        for limits in [
            RefuteLimits::default(),
            RefuteLimits {
                max_power_w: Some(100.0),
                ..Default::default()
            },
        ] {
            let rep = refute_requirements(&model, &limits);
            assert_eq!(rep.status, Verdict::NotApplicable);
            let json = serde_json::to_value(&rep).unwrap();
            assert_eq!(json["status"], "not_applicable");
        }
    }
}
