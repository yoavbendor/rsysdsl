//! C3 — the design space `refute`, `trade-study` and `what-if` explore, evaluated with the C2
//! expression evaluator over the C1.6 usage tree.
//!
//! * **Discrete axes:** every user `#[sysml::variation]` that types a (non-`ref`) part usage.
//!   One choice per variation definition applies at every usage of it, so a variation used `n`
//!   times counts `n` times, and the chosen variant's own children come along (the usage is
//!   re-typed to the variant before the tree is walked).
//! * **Continuous axes:** `--range <Def.attr>=<lo>..<hi>` (or `<Def.part.attr>`) on any numeric
//!   attribute that has a literal value; an optional `[unit]` on the bounds is converted into that
//!   of the attribute. The range applies
//!   to the owning definition (every instance of it).
//! * **Constraints:** every `require constraint` of a requirement that a part satisfies **with
//!   bindings** (D6), or that reads a value of its subject (`drone.mass`), split into its
//!   top-level `and` atoms, evaluated at every instance of the
//!   satisfying definition reached from the top-level context parts, with the bound attributes
//!   taken from the design (a feature path in the satisfying part, or a budget rollup total of
//!   its subtree). Unbound evidence attributes stay unknown and are reported as `unbound`;
//!   `assume` constraints that are false make the requirement not applicable at that instance.
//!   CLI limits (`--max-mass-kg`, ...) are constraints on the rollup totals of the context roots.
//!
//! Verdicts are three-valued (`pass | fail | unknown`, plus `error` for modelling bugs, which are
//! listed and never decide anything); `unknown` never counts as satisfied.

use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::names::last;

use serde::{Deserialize, Serialize};
use sysml_core::units::convert;
use sysml_ir::{
    AttributeUsage, BudgetRole, Model, Package, PackageMember, PartDef, PartUsage, RequirementDef,
    SatisfyStmt, Verdict,
};

use crate::budget::subtree_totals;
use crate::expr_eval::{Evaluator, PartScope, RequirementScope, Value};
use crate::numbers::rounded;
use crate::roles::{attr_key, AttrValue, RoleIndex};
use sysml_ir::expr::{render, BinOp, Expr};
use sysml_ir::is_sysml_std_package;

// ---------------------------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------------------------

/// One `--range <path>=<lo>..<hi>` request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeSpec {
    /// `Def.attr` or `Def.part.attr` (SysML names).
    pub path: String,
    pub lo: f64,
    pub hi: f64,
    /// The unit of the bounds (`1.5[kg]..2.5[kg]`), if they have one.
    pub unit: Option<String>,
}

/// `value` in the unit `to`: a bound may be written in another unit than the attribute.
fn in_unit(value: f64, from: &str, to: &str) -> Result<f64, String> {
    let (from, to) = (from.trim(), to.trim());
    convert(value, from, to).ok_or_else(|| {
        let to = if to.is_empty() { "no unit" } else { to };
        format!("no factor converts the bound in `{from}` to `{to}`")
    })
}

impl std::str::FromStr for RangeSpec {
    type Err = String;

    /// `Def.attr=lo..hi`, bounds optionally with a unit: `CordlessDrill.mass=1.5[kg]..2.5[kg]`.
    fn from_str(s: &str) -> Result<Self, String> {
        let (path, rest) = s
            .split_once('=')
            .ok_or_else(|| format!("--range `{s}`: expected `<Def.attr>=<lo>..<hi>`"))?;
        let (lo, hi) = rest
            .split_once("..")
            .ok_or_else(|| format!("--range `{s}`: expected `<lo>..<hi>`"))?;
        let num = |t: &str| -> Result<(f64, Option<String>), String> {
            let t = t.trim();
            let (n, u) = match t.find('[') {
                Some(i) => {
                    let u = t[i + 1..]
                        .strip_suffix(']')
                        .ok_or_else(|| format!("--range `{s}`: unclosed `[unit]`"))?;
                    (&t[..i], Some(u.trim().to_string()))
                }
                None => (t, None),
            };
            let v: f64 = n
                .trim()
                .parse()
                .map_err(|_| format!("--range `{s}`: `{}` is not a number", n.trim()))?;
            if !v.is_finite() {
                return Err(format!("--range `{s}`: bounds must be finite"));
            }
            Ok((v, u))
        };
        let (lo, ul) = num(lo)?;
        let (hi, uh) = num(hi)?;
        let hi = match (&uh, &ul) {
            (Some(from), Some(to)) => {
                in_unit(hi, from, to).map_err(|e| format!("--range `{s}`: {e}"))?
            }
            _ => hi,
        };
        if hi < lo {
            return Err(format!(
                "--range `{s}`: lower bound is above the upper bound"
            ));
        }
        let path = path.trim().to_string();
        if !path.contains('.') {
            return Err(format!(
                "--range `{s}`: the path must be `<Def>.<attribute>`"
            ));
        }
        Ok(RangeSpec {
            path,
            lo,
            hi,
            unit: ul.or(uh),
        })
    }
}

/// Bounds given on the CLI (`--max-mass-kg`, `--max-power-w`, `--max-cost-usd`): each is a
/// constraint on the rollup total of every context root.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TotalLimits {
    pub max_mass_kg: Option<f64>,
    pub max_power_w: Option<f64>,
    pub max_cost_usd: Option<f64>,
}

/// What to explore.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpaceOptions {
    pub ranges: Vec<RangeSpec>,
    /// Context roots for totals and CLI limits (part definition names). Empty = the roots whose
    /// subtree contains a variation usage or a ranged definition, else every root.
    pub contexts: Vec<String>,
    /// Grid points per continuous range (endpoints included; at least 2).
    pub grid: usize,
    pub limits: TotalLimits,
}

impl Default for SpaceOptions {
    fn default() -> Self {
        SpaceOptions {
            ranges: Vec::new(),
            contexts: Vec::new(),
            grid: 9,
            limits: TotalLimits::default(),
        }
    }
}

/// Upper bound on evaluated design points (discrete combinations x range grid).
const MAX_POINTS: usize = 20_000;

// ---------------------------------------------------------------------------------------------
// The space
// ---------------------------------------------------------------------------------------------

/// A discrete axis: one variation definition and its variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariationAxis {
    pub variation: String,
    /// Usage paths typed by the variation (`Owner.usage`).
    pub usages: Vec<String>,
    /// (variant label, variant type).
    pub variants: Vec<(String, String)>,
}

/// A continuous axis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeAxis {
    pub path: String,
    /// Definition whose attribute is overridden.
    pub owner: String,
    pub attribute: String,
    pub unit: Option<String>,
    pub lo: f64,
    pub hi: f64,
    /// The model's own value.
    pub base: f64,
}

/// Where a constraint comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ConstraintSource {
    /// An atom of a bound requirement's `require constraint`.
    Requirement {
        /// Requirement definition name.
        requirement: String,
        /// `<id> (<name>)`, as the audit names it.
        #[serde(skip)]
        label: String,
        /// Definition owning the `satisfy` (instances are its specializations too).
        satisfied_by: String,
        /// Index into `require_constraints`.
        index: usize,
        /// Index into the definition's `satisfies`: two parts in it may satisfy one requirement.
        #[serde(skip)]
        satisfy: usize,
    },
    /// A CLI limit on a rollup total of the context roots.
    Total { role: BudgetRole, limit: f64 },
}

/// One constraint of the space, decided at every design point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpaceConstraint {
    /// `<requirement id>@<satisfying def>` (`#n` when a requirement has several atoms), or
    /// `CLI-MAX-MASS` / `CLI-MAX-POWER` / `CLI-MAX-COST`.
    pub id: String,
    /// The atom as SysML text (`actualRuntimeS >= minRuntimeS`, `total mass <= 2.2 [kg]`).
    pub constraint: String,
    pub source: ConstraintSource,
    /// Unit of the margin (the compared quantity's unit, `""` when dimensionless/unknown).
    pub unit: String,
    /// The requirement attribute holding the limit (an unbound, non-evidence literal operand),
    /// when there is one: relaxations are expressed on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_attribute: Option<String>,
    /// The limit's value (requirement default or CLI limit), in `unit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_value: Option<f64>,
    /// +1 when raising the limit relaxes the constraint (`x <= L`, `L >= x`), -1 otherwise.
    #[serde(skip)]
    pub limit_sign: f64,
    #[serde(skip)]
    atom: Option<Expr>,
}

impl SpaceConstraint {
    /// `<` or `>`: the limit itself does not keep it.
    pub(crate) fn is_strict(&self) -> bool {
        matches!(&self.atom, Some(Expr::Bin(BinOp::Lt | BinOp::Gt, ..)))
    }

    /// The requirement as the audit names it; empty for a CLI limit.
    pub(crate) fn requirement_label(&self) -> &str {
        match &self.source {
            ConstraintSource::Requirement { label, .. } => label,
            ConstraintSource::Total { .. } => "",
        }
    }
}

/// A constraint that no design point meets.
pub(crate) struct NeverMet<'s> {
    pub constraint: &'s SpaceConstraint,
    /// The part that satisfies the requirement.
    pub satisfied_by: &'s str,
    /// The margin (negative) of the point that comes closest.
    pub margin: Option<f64>,
    /// Why it cannot be evaluated at some point.
    pub not_evaluated: Option<String>,
    /// There is more than one point.
    pub choices: bool,
}

impl NeverMet<'_> {
    /// Takes in one more point; false if that one meets the constraint or leaves it open.
    fn is_missed_again(&mut self, outcome: &Outcome) -> bool {
        match outcome.verdict {
            Verdict::Fail => {
                let closest = self.margin.iter().copied().chain(outcome.margin);
                self.margin = closest.reduce(f64::max);
            }
            Verdict::Error => self.not_evaluated = Some(outcome.reasons.join("; ")),
            _ => return false,
        }
        true
    }
}

/// A requirement attribute that a bound constraint reads but nothing supplies.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnboundAttr {
    pub requirement: String,
    pub attribute: String,
    pub satisfied_by: String,
    pub reason: String,
}

/// A constraint that cannot be evaluated (modelling bug): listed, never deciding anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnevaluatedConstraint {
    pub id: String,
    pub constraint: String,
    pub reason: String,
}

/// The explored design space.
pub struct DesignSpace<'m> {
    model: &'m Model,
    pub variations: Vec<VariationAxis>,
    pub ranges: Vec<RangeAxis>,
    pub contexts: Vec<String>,
    pub constraints: Vec<SpaceConstraint>,
    /// Satisfied requirements without any binding (not part of the space).
    pub unbound_requirements: Vec<String>,
    pub grid: usize,
}

/// One design point: a variant per variation and a value per range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignPoint {
    /// Variant index per variation axis.
    pub variants: Vec<usize>,
    /// Value per range axis (in the attribute's unit).
    pub values: Vec<f64>,
}

/// Rollup totals of the context roots at one point (`None` = not summable: unresolved,
/// untracked or overlapping values in the subtree).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PointTotals {
    pub mass_kg: Option<f64>,
    pub power_w: Option<f64>,
    pub waste_heat_w: Option<f64>,
    pub cost: Option<f64>,
}

/// Outcome of one constraint at one point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub verdict: Verdict,
    /// Signed slack in the constraint's unit (>= 0 passes) of the worst instance, for
    /// comparison atoms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// Evaluation of one point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PointEval {
    pub totals: PointTotals,
    pub outcomes: Vec<Outcome>,
    /// Unbound attributes met at this point.
    pub unbound: Vec<UnboundAttr>,
}

impl PointEval {
    /// Every constraint passes (or is not applicable).
    pub fn feasible(&self, active: &[usize]) -> bool {
        active
            .iter()
            .all(|&i| self.outcomes[i].verdict == Verdict::Pass)
    }

    /// Some constraint definitely fails.
    pub fn refuted_by(&self, active: &[usize]) -> bool {
        active
            .iter()
            .any(|&i| self.outcomes[i].verdict == Verdict::Fail)
    }
}

/// User part definitions, simple name -> def.
fn user_part_defs(model: &Model) -> Vec<&PartDef> {
    fn walk<'a>(pkg: &'a Package, out: &mut Vec<&'a PartDef>) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, out),
                PackageMember::PartDef(p) => out.push(p),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for pkg in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk(pkg, &mut out);
    }
    out
}

fn requirement_index(model: &Model) -> BTreeMap<String, &RequirementDef> {
    fn walk<'a>(pkg: &'a Package, out: &mut BTreeMap<String, &'a RequirementDef>) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, out),
                PackageMember::RequirementDef(r) => {
                    out.entry(r.name.clone()).or_insert(r);
                    if let Some(s) = &r.short_name {
                        out.entry(s.clone()).or_insert(r);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    for p in &model.packages {
        walk(p, &mut out);
    }
    out
}

/// Visit every part usage of the user packages (nested ones included).
fn for_each_usage_mut(model: &mut Model, f: &mut dyn FnMut(&mut PartUsage)) {
    fn usage(u: &mut PartUsage, f: &mut dyn FnMut(&mut PartUsage)) {
        f(u);
        for n in &mut u.nested_parts {
            usage(n, f);
        }
    }
    fn walk(pkg: &mut Package, f: &mut dyn FnMut(&mut PartUsage)) {
        for m in &mut pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, f),
                PackageMember::PartDef(p) => {
                    for u in &mut p.parts {
                        usage(u, f);
                    }
                }
                PackageMember::PartUsage(u) => usage(u, f),
                _ => {}
            }
        }
    }
    for pkg in model
        .packages
        .iter_mut()
        .filter(|p| !is_sysml_std_package(p))
    {
        walk(pkg, f);
    }
}

fn for_each_usage<'a>(model: &'a Model, f: &mut dyn FnMut(&str, &'a PartUsage)) {
    fn usage<'a>(owner: &str, u: &'a PartUsage, f: &mut dyn FnMut(&str, &'a PartUsage)) {
        f(owner, u);
        let me = crate::roles::part_key(u).unwrap_or_default();
        for n in &u.nested_parts {
            usage(&format!("{owner}.{me}"), n, f);
        }
    }
    fn walk<'a>(pkg: &'a Package, f: &mut dyn FnMut(&str, &'a PartUsage)) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, f),
                PackageMember::PartDef(p) => {
                    for u in &p.parts {
                        usage(&p.name, u, f);
                    }
                }
                PackageMember::PartUsage(u) => usage(&pkg.name, u, f),
                _ => {}
            }
        }
    }
    for pkg in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk(pkg, f);
    }
}

/// Split a boolean expression at its top-level `and`s.
fn atoms(e: &Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::Bin(BinOp::And, l, r) => {
            atoms(l, out);
            atoms(r, out);
        }
        other => out.push(other.clone()),
    }
}

/// Strip redundant outer parentheses of a rendered atom.
fn clean(text: String) -> String {
    let t = text.trim();
    if t.starts_with('(') && t.ends_with(')') {
        let inner = &t[1..t.len() - 1];
        // only when the outer pair encloses everything
        let mut depth = 0i32;
        for c in inner.chars() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth < 0 {
                        return t.to_string();
                    }
                }
                _ => {}
            }
        }
        if depth == 0 {
            return inner.to_string();
        }
    }
    t.to_string()
}

fn role_unit(role: BudgetRole) -> &'static str {
    match role {
        BudgetRole::Mass => "kg",
        BudgetRole::Power | BudgetRole::WasteHeat => "W",
        _ => "",
    }
}

impl<'m> DesignSpace<'m> {
    /// Build the space of `model` (errors: bad `--range` / `--context`, too many points).
    pub fn new(model: &'m Model, opts: &SpaceOptions) -> Result<Self, String> {
        let idx = RoleIndex::new(model);
        let defs = user_part_defs(model);

        // Discrete axes: variations used as the type of an owned part usage.
        let mut variations: Vec<VariationAxis> = Vec::new();
        let var_defs: Vec<&PartDef> = defs
            .iter()
            .copied()
            .filter(|p| p.is_variation && !p.variants.is_empty())
            .collect();
        for_each_usage(model, &mut |owner, u| {
            if u.is_ref {
                return;
            }
            let Some(t) = u.type_names.first() else {
                return;
            };
            let Some(v) = var_defs.iter().find(|v| v.name == last(t)) else {
                return;
            };
            let path = format!("{owner}.{}", crate::roles::part_key(u).unwrap_or_default());
            match variations.iter_mut().find(|a| a.variation == v.name) {
                Some(a) => a.usages.push(path),
                None => variations.push(VariationAxis {
                    variation: v.name.clone(),
                    usages: vec![path],
                    variants: v
                        .variants
                        .iter()
                        .map(|x| (x.name.clone(), last(&x.type_name).to_string()))
                        .collect(),
                }),
            }
        });
        // Declaration order of the variation definitions.
        variations.sort_by_key(|a| var_defs.iter().position(|v| v.name == a.variation));

        // Continuous axes.
        let ranges = opts.ranges.iter().map(|r| resolve_range(&idx, r));
        let ranges = ranges.collect::<Result<Vec<_>, _>>()?;

        // Roots and contexts.
        let roots = root_defs(model);
        let contexts: Vec<String> = if !opts.contexts.is_empty() {
            for c in &opts.contexts {
                if idx.get(c).is_none() {
                    return Err(format!(
                        "--context `{c}` is not a part definition of the model"
                    ));
                }
            }
            opts.contexts.clone()
        } else {
            // Roots holding a variation usage; else roots reaching a ranged definition; else all.
            let pick = |names: BTreeSet<String>| -> Vec<String> {
                roots
                    .iter()
                    .filter(|r| {
                        reachable_types(&idx, r, true)
                            .iter()
                            .any(|t| names.contains(t))
                    })
                    .cloned()
                    .collect()
            };
            let by_var = pick(variations.iter().map(|v| v.variation.clone()).collect());
            let by_range = pick(ranges.iter().map(|r: &RangeAxis| r.owner.clone()).collect());
            if !by_var.is_empty() {
                by_var
            } else if !by_range.is_empty() {
                by_range
            } else {
                roots.clone()
            }
        };

        // Constraints.
        let reqs = requirement_index(model);
        let mut constraints = Vec::new();
        let mut unbound_requirements = Vec::new();
        for d in &defs {
            for (satisfy, s) in d.satisfies.iter().enumerate() {
                let Some(req) = reqs.get(last(&s.requirement)).copied() else {
                    continue;
                };
                let rid = req.short_name.clone().unwrap_or_else(|| req.name.clone());
                if s.bindings.is_empty() && req.reads_of_subject().is_empty() {
                    let label = format!("{rid} ({}) satisfied by {}", req.name, d.name);
                    if !unbound_requirements.contains(&label) {
                        unbound_requirements.push(label);
                    }
                    continue;
                }
                let scope = RequirementScope::new(model, req);
                let bound: BTreeSet<&str> =
                    s.bindings.iter().map(|b| b.attribute.as_str()).collect();
                let mut list = Vec::new();
                for (i, c) in req.require_constraints.iter().enumerate() {
                    match c.tree() {
                        Ok(e) => {
                            let mut a = Vec::new();
                            atoms(e, &mut a);
                            for atom in a {
                                list.push((i, Some(atom), c.clone()));
                            }
                        }
                        Err(_) => list.push((i, None, c.clone())),
                    }
                }
                let (n, by) = (list.len(), path_in(d, s));
                for (k, (i, atom, raw)) in list.into_iter().enumerate() {
                    let id = if n > 1 {
                        format!("{rid}@{by}#{}", k + 1)
                    } else {
                        format!("{rid}@{by}")
                    };
                    let (text, unit, limit_attribute, limit_sign) = match &atom {
                        Some(a) => {
                            let (unit, lim, sign) = comparison_meta(a, &scope, &bound);
                            (clean(render(a)), unit, lim, sign)
                        }
                        None => (raw.to_string(), String::new(), None, 1.0),
                    };
                    let limit_value = limit_attribute.as_deref().and_then(|n| scope.literal_of(n));
                    constraints.push(SpaceConstraint {
                        id,
                        constraint: text,
                        source: ConstraintSource::Requirement {
                            requirement: req.name.clone(),
                            label: format!("{rid} ({})", req.name),
                            satisfied_by: d.name.clone(),
                            index: i,
                            satisfy,
                        },
                        unit,
                        limit_attribute,
                        limit_value,
                        limit_sign,
                        atom,
                    });
                }
            }
        }
        let lim = &opts.limits;
        for (id, flag, role, v) in [
            (
                "CLI-MAX-MASS",
                "--max-mass-kg",
                BudgetRole::Mass,
                lim.max_mass_kg,
            ),
            (
                "CLI-MAX-POWER",
                "--max-power-w",
                BudgetRole::Power,
                lim.max_power_w,
            ),
            (
                "CLI-MAX-COST",
                "--max-cost-usd",
                BudgetRole::Cost,
                lim.max_cost_usd,
            ),
        ] {
            if let Some(limit) = v {
                let unit = role_unit(role);
                constraints.push(SpaceConstraint {
                    id: id.to_string(),
                    constraint: format!(
                        "total {} of {} <= {limit}{}",
                        role.as_str(),
                        contexts.join(" + "),
                        if unit.is_empty() {
                            String::new()
                        } else {
                            format!(" [{unit}]")
                        }
                    ),
                    source: ConstraintSource::Total { role, limit },
                    unit: unit.to_string(),
                    limit_attribute: Some(flag.to_string()),
                    limit_value: Some(limit),
                    limit_sign: 1.0,
                    atom: None,
                });
            }
        }

        let grid = opts.grid.max(2);
        let space = DesignSpace {
            model,
            variations,
            ranges,
            contexts,
            constraints,
            unbound_requirements,
            grid,
        };
        let n = space.point_count();
        if n > MAX_POINTS {
            return Err(format!(
                "the design space has {n} points (> {MAX_POINTS}): reduce the variants, the ranges or --grid"
            ));
        }
        Ok(space)
    }

    pub fn model(&self) -> &'m Model {
        self.model
    }

    /// `true` when there is something to choose (a used variation or a range).
    pub fn has_space(&self) -> bool {
        !self.variations.is_empty() || !self.ranges.is_empty()
    }

    /// Number of grid points.
    pub fn point_count(&self) -> usize {
        let d: usize = self
            .variations
            .iter()
            .map(|v| v.variants.len().max(1))
            .fold(1, usize::saturating_mul);
        d.saturating_mul(self.grid.saturating_pow(self.ranges.len() as u32))
    }

    /// Every discrete combination (variant indices).
    fn combinations(&self) -> Vec<Vec<usize>> {
        let mut combos: Vec<Vec<usize>> = vec![Vec::new()];
        for v in &self.variations {
            let mut next = Vec::new();
            for c in &combos {
                for i in 0..v.variants.len() {
                    let mut row = c.clone();
                    row.push(i);
                    next.push(row);
                }
            }
            combos = next;
        }
        combos
    }

    /// Grid values of range axis `r`.
    fn grid_values(&self, r: usize) -> Vec<f64> {
        let a = &self.ranges[r];
        let g = self.grid;
        (0..g)
            .map(|i| a.lo + (a.hi - a.lo) * i as f64 / (g - 1) as f64)
            .collect()
    }

    /// Every grid point.
    pub fn grid_points(&self) -> Vec<DesignPoint> {
        let mut values: Vec<Vec<f64>> = vec![Vec::new()];
        for r in 0..self.ranges.len() {
            let mut next = Vec::new();
            for v in &values {
                for x in self.grid_values(r) {
                    let mut row = v.clone();
                    row.push(x);
                    next.push(row);
                }
            }
            values = next;
        }
        let mut out = Vec::new();
        for c in self.combinations() {
            for v in &values {
                out.push(DesignPoint {
                    variants: c.clone(),
                    values: v.clone(),
                });
            }
        }
        out
    }

    /// The requirements that some part supplies with values.
    pub(crate) fn requirements(&self) -> impl Iterator<Item = &str> {
        self.constraints.iter().map(|c| c.requirement_label())
    }

    /// The requirements' constraints that no point meets.
    pub(crate) fn never_met(&self) -> Vec<NeverMet<'_>> {
        let mut open = Vec::new();
        for (i, constraint) in self.constraints.iter().enumerate() {
            if let ConstraintSource::Requirement { satisfied_by, .. } = &constraint.source {
                let failure = NeverMet {
                    constraint,
                    satisfied_by,
                    margin: None,
                    not_evaluated: None,
                    choices: self.point_count() > 1,
                };
                open.push((i, failure));
            }
        }
        for point in self.grid_points() {
            if open.is_empty() {
                break;
            }
            let outcomes = self.evaluate(&point).outcomes;
            open.retain_mut(|(i, failure)| failure.is_missed_again(&outcomes[*i]));
        }
        open.into_iter().map(|(_, failure)| failure).collect()
    }

    /// The base point: the first variant of every variation, the model's own range values.
    pub fn base_point(&self) -> DesignPoint {
        DesignPoint {
            variants: vec![0; self.variations.len()],
            values: self.ranges.iter().map(|r| r.base).collect(),
        }
    }

    /// Human-readable id of a point (`Pro5Ah + Drill`, `... | CordlessDrill.mass=1.9`).
    pub fn point_id(&self, p: &DesignPoint) -> String {
        let mut id = self
            .variations
            .iter()
            .zip(&p.variants)
            .map(|(v, &i)| v.variants[i].0.clone())
            .collect::<Vec<_>>()
            .join(" + ");
        if !self.ranges.is_empty() {
            let r = self
                .ranges
                .iter()
                .zip(&p.values)
                .map(|(a, v)| format!("{}={}", a.path, rounded(*v)))
                .collect::<Vec<_>>()
                .join(", ");
            id = if id.is_empty() {
                r
            } else {
                format!("{id} | {r}")
            };
        }
        id
    }

    /// Variation -> chosen variant type at a point.
    pub fn choices(&self, p: &DesignPoint) -> BTreeMap<String, String> {
        self.variations
            .iter()
            .zip(&p.variants)
            .map(|(v, &i)| (v.variation.clone(), v.variants[i].1.clone()))
            .collect()
    }

    /// The model at point `p`: variation usages re-typed to the chosen variants and ranged
    /// attributes set (the analysis model of every evaluation).
    pub fn instantiate(&self, p: &DesignPoint) -> Model {
        let mut m = self.model.clone();
        let choice: BTreeMap<String, String> = self.choices(p);
        for_each_usage_mut(&mut m, &mut |u| {
            if u.is_ref {
                return;
            }
            if let Some(t) = u.type_names.first() {
                if let Some(ty) = choice.get(last(t)) {
                    u.type_names = vec![ty.clone()];
                }
            }
        });
        for (a, &v) in self.ranges.iter().zip(&p.values) {
            set_attribute(&mut m, &a.owner, &a.attribute, v, a.unit.as_deref());
        }
        m
    }

    /// Evaluate every constraint (and the context totals) at `p`.
    pub fn evaluate(&self, p: &DesignPoint) -> PointEval {
        let m = self.instantiate(p);
        self.evaluate_model(&m)
    }

    /// Evaluate on an already instantiated model (what-if perturbs it further).
    pub fn evaluate_model(&self, m: &Model) -> PointEval {
        let idx = RoleIndex::new(m);
        let ev = Evaluator::new(m);
        let reqs = requirement_index(m);

        // Totals of the context roots.
        let mut sums = [Some(0.0f64); 4];
        for c in &self.contexts {
            let Some(def) = idx.get(c) else {
                sums = [None; 4];
                continue;
            };
            let t = subtree_totals(&idx, def);
            for (sum, (total, open)) in sums.iter_mut().zip(t.totals.iter().zip(&t.open)) {
                *sum = sum.filter(|_| open.is_empty()).map(|s| s + total);
            }
        }
        let totals = PointTotals {
            mass_kg: sums[0].map(rounded),
            power_w: sums[1].map(rounded),
            waste_heat_w: sums[2].map(rounded),
            cost: sums[3].map(rounded),
        };

        // Instances: every definition reached from a root (lineage included for satisfies).
        let reached = reachable_from_roots(&idx, m);
        let mut unbound = Vec::new();
        let outcomes = self
            .constraints
            .iter()
            .map(|c| match &c.source {
                ConstraintSource::Total { role, limit } => {
                    let t = match role {
                        BudgetRole::Mass => totals.mass_kg,
                        BudgetRole::Power => totals.power_w,
                        _ => totals.cost,
                    };
                    match t {
                        Some(v) => Outcome {
                            verdict: if v <= limit + 1e-9 {
                                Verdict::Pass
                            } else {
                                Verdict::Fail
                            },
                            margin: Some(limit - v),
                            reasons: Vec::new(),
                        },
                        None => Outcome {
                            verdict: Verdict::Unknown,
                            margin: None,
                            reasons: vec![format!(
                                "total {} of {} is not summable (see `rsysdsl budget`)",
                                role.as_str(),
                                self.contexts.join(" + ")
                            )],
                        },
                    }
                }
                ConstraintSource::Requirement {
                    requirement,
                    satisfied_by,
                    satisfy,
                    ..
                } => {
                    let Some(req) = reqs.get(requirement.as_str()).copied() else {
                        return Outcome {
                            verdict: Verdict::Error,
                            margin: None,
                            reasons: vec![format!("requirement `{requirement}` not found")],
                        };
                    };
                    // Instances: reached definitions whose lineage contains the satisfier.
                    let instances: Vec<&PartDef> = reached
                        .iter()
                        .filter_map(|n| idx.get(n))
                        .filter(|d| idx.lineage(d).iter().any(|a| &a.name == satisfied_by))
                        .collect();
                    if instances.is_empty() {
                        return Outcome {
                            verdict: Verdict::Pass,
                            margin: None,
                            reasons: vec![format!(
                                "not applicable: no instance of `{satisfied_by}` at this point"
                            )],
                        };
                    }
                    let mut per: Vec<Outcome> = Vec::new();
                    for inst in instances {
                        let o = self.eval_at(
                            m,
                            c,
                            req,
                            (satisfied_by, *satisfy),
                            inst,
                            &idx,
                            &ev,
                            &mut unbound,
                        );
                        per.push(o);
                    }
                    combine_instances(per)
                }
            })
            .collect();
        unbound.sort();
        unbound.dedup();
        PointEval {
            totals,
            outcomes,
            unbound,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_at(
        &self,
        m: &Model,
        c: &SpaceConstraint,
        req: &RequirementDef,
        (satisfied_by, satisfy): (&str, usize),
        inst: &PartDef,
        idx: &RoleIndex<'_>,
        ev: &Evaluator<'_>,
        unbound: &mut Vec<UnboundAttr>,
    ) -> Outcome {
        let Some(atom) = &c.atom else {
            return Outcome {
                verdict: Verdict::Error,
                margin: None,
                reasons: vec![format!("`{}` does not parse", c.constraint)],
            };
        };
        // The satisfy statement (with its bindings) from the satisfier's definition.
        let satisfier = idx.get(satisfied_by);
        let Some(sat) = satisfier.and_then(|d| d.satisfies.get(satisfy)) else {
            return Outcome {
                verdict: Verdict::Error,
                margin: None,
                reasons: vec![format!(
                    "satisfy of `{}` not found on `{satisfied_by}`",
                    req.name
                )],
            };
        };
        let part = PartScope::new(idx, inst);
        let mut scope = scope_at(m, req, sat, idx, inst);
        for b in &sat.bindings {
            let v = match (&b.value, b.total) {
                (_, Some(role)) => {
                    let t = subtree_totals(idx, inst);
                    let d = match role {
                        BudgetRole::Mass => 0,
                        BudgetRole::Power => 1,
                        BudgetRole::WasteHeat => 2,
                        _ => 3,
                    };
                    let unit = role_unit(role);
                    let unit = (!unit.is_empty()).then_some(unit);
                    if t.open[d].is_empty() {
                        Value::number(t.totals[d], unit)
                    } else {
                        Value::unknown_number(
                            unit,
                            format!(
                                "budget({}) of `{}` is not summable: {}",
                                role.as_str(),
                                inst.name,
                                t.open[d].join("; ")
                            ),
                        )
                    }
                }
                (Some(expr), None) => match ev.value_of(expr, &part) {
                    Ok(v) => v,
                    Err(e) => {
                        return Outcome {
                            verdict: Verdict::Error,
                            margin: None,
                            reasons: vec![format!(
                                "binding `{} = {expr}` at `{}`: {e}",
                                b.attribute, inst.name
                            )],
                        }
                    }
                },
                (None, None) => continue,
            };
            scope.set_value(&b.attribute, v);
        }
        // Assumptions: false -> not applicable here; unknown -> unknown.
        for a in &req.assume_constraints {
            match ev.value_of(a, &scope) {
                Ok(v) => match v.truth() {
                    Some(true) => {}
                    Some(false) => {
                        return Outcome {
                            verdict: Verdict::Pass,
                            margin: None,
                            reasons: vec![format!(
                                "not applicable at `{}`: assume `{a}` is false",
                                inst.name
                            )],
                        }
                    }
                    None => {
                        return Outcome {
                            verdict: Verdict::Unknown,
                            margin: None,
                            reasons: v.reasons(),
                        }
                    }
                },
                Err(e) => {
                    return Outcome {
                        verdict: Verdict::Error,
                        margin: None,
                        reasons: vec![format!("assume `{a}`: {e}")],
                    }
                }
            }
        }
        let rid = req.short_name.clone().unwrap_or_else(|| req.name.clone());
        let bound: BTreeSet<&str> = sat.bindings.iter().map(|b| b.attribute.as_str()).collect();
        match ev.eval(atom, &scope) {
            Ok(v) => {
                let margin = margin_of(atom, &bound, &scope, ev);
                match v.truth() {
                    Some(t) => Outcome {
                        verdict: if t { Verdict::Pass } else { Verdict::Fail },
                        margin,
                        reasons: Vec::new(),
                    },
                    None => {
                        let reasons = v.reasons();
                        // Unknown operands that are unbound requirement attributes.
                        let mut refs = Vec::new();
                        collect_refs(atom, &mut refs);
                        for r in refs {
                            if bound.contains(r.as_str()) {
                                continue;
                            }
                            if reasons.iter().any(|x| x.starts_with(&format!("`{r}`"))) {
                                unbound.push(UnboundAttr {
                                    requirement: rid.clone(),
                                    attribute: r.clone(),
                                    satisfied_by: satisfied_by.to_string(),
                                    reason: reasons
                                        .iter()
                                        .find(|x| x.starts_with(&format!("`{r}`")))
                                        .cloned()
                                        .unwrap_or_default(),
                                });
                            }
                        }
                        Outcome {
                            verdict: Verdict::Unknown,
                            margin: None,
                            reasons,
                        }
                    }
                }
            }
            Err(e) => Outcome {
                verdict: Verdict::Error,
                margin: None,
                reasons: vec![format!("at `{}`: {e}", inst.name)],
            },
        }
    }
}

fn collect_refs(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Ref(p) if p.len() == 1 => out.push(p[0].clone()),
        Expr::Bin(_, l, r) => {
            collect_refs(l, out);
            collect_refs(r, out);
        }
        Expr::Neg(x) | Expr::Not(x) | Expr::WithUnit(x, _) => collect_refs(x, out),
        Expr::If(a, b, c) => {
            collect_refs(a, out);
            collect_refs(b, out);
            collect_refs(c, out);
        }
        Expr::Call(_, args) => args.iter().for_each(|a| collect_refs(a, out)),
        _ => {}
    }
}

/// Worst instance decides: any fail -> fail (smallest margin), else any error -> error, else
/// any unknown -> unknown, else pass (smallest margin).
fn combine_instances(per: Vec<Outcome>) -> Outcome {
    let pick = |v: Verdict| per.iter().filter(move |o| o.verdict == v);
    let min_margin = |it: &mut dyn Iterator<Item = &Outcome>| {
        it.filter_map(|o| o.margin)
            .fold(None, |a: Option<f64>, m| Some(a.map_or(m, |a| a.min(m))))
    };
    for v in [Verdict::Fail, Verdict::Error, Verdict::Unknown] {
        if pick(v).next().is_some() {
            let mut reasons: Vec<String> = Vec::new();
            for o in pick(v) {
                for r in &o.reasons {
                    if !reasons.contains(r) {
                        reasons.push(r.clone());
                    }
                }
            }
            return Outcome {
                verdict: v,
                margin: if v == Verdict::Fail {
                    min_margin(&mut pick(v))
                } else {
                    None
                },
                reasons,
            };
        }
    }
    let margin = min_margin(&mut per.iter());
    Outcome {
        verdict: Verdict::Pass,
        margin,
        reasons: Vec::new(),
    }
}

/// Signed slack of a comparison atom (`l <= r` -> `r - l`) in the unit of the limit, when both
/// sides are known numbers.
fn margin_of(
    atom: &Expr,
    bound: &BTreeSet<&str>,
    scope: &RequirementScope<'_>,
    ev: &Evaluator<'_>,
) -> Option<f64> {
    let Expr::Bin(op, l, r) = atom else {
        return None;
    };
    let (more, less) = match op {
        BinOp::Le | BinOp::Lt => (r, l),
        BinOp::Ge | BinOp::Gt => (l, r),
        _ => return None,
    };
    let slack = Expr::Bin(BinOp::Sub, more.clone(), less.clone());
    let Value::Num(slack) = ev.eval(&slack, scope).ok()? else {
        return None;
    };
    slack.value_in(&comparison_meta(atom, scope, bound).0)
}

/// What the names of `req` mean for the part that `sat` in `inst` is about.
fn scope_at<'s>(
    m: &'s Model,
    req: &'s RequirementDef,
    sat: &'s SatisfyStmt,
    idx: &'s RoleIndex<'s>,
    inst: &'s PartDef,
) -> RequirementScope<'s> {
    let scope = RequirementScope::new(m, req).about(satisfier(sat, idx, inst));
    scope.with_actors(idx, req)
}

/// The part that `sat` is about: `inst`, or what `by battery.cell` names in it.
fn satisfier<'i, 'a>(
    sat: &SatisfyStmt,
    idx: &'i RoleIndex<'a>,
    inst: &'a PartDef,
) -> Option<PartScope<'i, 'a>> {
    let path = sat.by.as_deref().filter(|by| *by != "self");
    let mut path = path.iter().flat_map(|by| by.split('.'));
    path.try_fold(PartScope::new(idx, inst), |p, name| p.part(name))
}

/// Unit and limit attribute of a comparison atom: the unit of the limit, if it has one. The limit is a side that is a plain reference
/// to an unbound, non-evidence requirement attribute with a literal value.
fn comparison_meta(
    atom: &Expr,
    scope: &RequirementScope<'_>,
    bound: &BTreeSet<&str>,
) -> (String, Option<String>, f64) {
    let Expr::Bin(op, l, r) = atom else {
        return (String::new(), None, 1.0);
    };
    if !matches!(op, BinOp::Le | BinOp::Lt | BinOp::Ge | BinOp::Gt) {
        return (String::new(), None, 1.0);
    }
    let name = |e: &Expr| match e {
        Expr::Ref(p) if p.len() == 1 => Some(p[0].clone()),
        _ => None,
    };
    let is_limit = |e: &Expr| {
        let n = name(e)?;
        (!bound.contains(n.as_str()) && !scope.is_evidence(&n) && scope.literal_of(&n).is_some())
            .then_some(n)
    };
    let written = |e: &Expr| match e {
        Expr::WithUnit(_, unit) => Some(unit.clone()),
        _ => None,
    };
    let unit = [is_limit(r), is_limit(l), name(l), name(r)]
        .into_iter()
        .flatten()
        .find_map(|n| scope.unit_of(&n))
        .or_else(|| written(r).or_else(|| written(l)))
        .unwrap_or_default();
    let upper = matches!(op, BinOp::Le | BinOp::Lt);
    // `x <= L` / `L >= x`: raising L relaxes; `L <= x` / `x >= L`: lowering L relaxes.
    match (is_limit(r), is_limit(l)) {
        (Some(n), _) => (unit, Some(n), if upper { 1.0 } else { -1.0 }),
        (None, Some(n)) => (unit, Some(n), if upper { -1.0 } else { 1.0 }),
        _ => (unit, None, 1.0),
    }
}

/// `Pack`, or `Pack.left` if the requirement is satisfied by more than one part in it.
fn path_in(owner: &PartDef, s: &SatisfyStmt) -> String {
    let same = |o: &&SatisfyStmt| last(&o.requirement) == last(&s.requirement);
    match &s.by {
        Some(by) if owner.satisfies.iter().filter(same).count() > 1 => {
            format!("{}.{by}", owner.name)
        }
        _ => owner.name.clone(),
    }
}

/// `opts` and `model` with a definition for each part usage that satisfies something. The totals
/// are still those of the parts that were the roots before.
pub(crate) fn with_satisfiers(
    model: &Model,
    opts: SpaceOptions,
) -> Result<(Option<Model>, SpaceOptions), String> {
    let definitions = crate::satisfied_parts::as_definitions(model);
    let contexts = match &definitions {
        Some(_) => DesignSpace::new(model, &opts)?.contexts,
        None => opts.contexts,
    };
    Ok((definitions, SpaceOptions { contexts, ..opts }))
}

/// Resolve `--range Def.attr` / `Def.part.attr` against the model.
fn resolve_range(idx: &RoleIndex<'_>, r: &RangeSpec) -> Result<RangeAxis, String> {
    let segs: Vec<&str> = r.path.split('.').map(str::trim).collect();
    let (first, rest) = segs.split_first().ok_or("empty --range path")?;
    let mut def = idx
        .get(first)
        .ok_or_else(|| format!("--range `{}`: `{first}` is not a part definition", r.path))?;
    let (attr, parts) = rest
        .split_last()
        .ok_or_else(|| format!("--range `{}`: missing attribute", r.path))?;
    for p in parts {
        let part = idx
            .effective_parts(def)
            .into_iter()
            .find(|e| e.key == *p)
            .ok_or_else(|| format!("--range `{}`: `{}` has no part `{p}`", r.path, def.name))?;
        def = part
            .type_name
            .as_deref()
            .and_then(|t| idx.get(t))
            .ok_or_else(|| {
                format!(
                    "--range `{}`: part `{p}` has no part definition type",
                    r.path
                )
            })?;
        if def.is_variation {
            return Err(format!(
                "--range `{}`: `{p}` is typed by the variation `{}`; range a variant's attribute instead (`<Variant>.{attr}`)",
                r.path, def.name
            ));
        }
    }
    let eff = idx.effective_attributes(def);
    let a = eff.iter().find(|e| e.key == *attr).ok_or_else(|| {
        format!(
            "--range `{}`: `{}` has no attribute `{attr}`",
            r.path, def.name
        )
    })?;
    let base = match a.value {
        AttrValue::Number(v) => v,
        _ => {
            return Err(format!(
                "--range `{}`: `{}.{attr}` has no literal value to vary (tbd, expression or none)",
                r.path, def.name
            ))
        }
    };
    let bound = |v| match &r.unit {
        Some(from) => in_unit(v, from, a.unit.as_deref().unwrap_or_default()).map_err(|e| {
            let owner = &def.name;
            format!("--range `{}`: {e} of `{owner}.{attr}`", r.path)
        }),
        None => Ok(v),
    };
    Ok(RangeAxis {
        path: r.path.clone(),
        owner: def.name.clone(),
        attribute: attr.to_string(),
        unit: a.unit.clone(),
        lo: bound(r.lo)?,
        hi: bound(r.hi)?,
        base,
    })
}

/// Set `owner.attr` to `v` in a model clone: the definition's own declaration when it has one,
/// otherwise a new redefinition.
pub(crate) fn set_attribute(m: &mut Model, owner: &str, attr: &str, v: f64, unit: Option<&str>) {
    fn walk(pkg: &mut Package, owner: &str, attr: &str, v: f64, unit: Option<&str>) -> bool {
        for mem in &mut pkg.members {
            match mem {
                PackageMember::Package(sub) => {
                    if walk(sub, owner, attr, v, unit) {
                        return true;
                    }
                }
                PackageMember::PartDef(p) if p.name == owner => {
                    match p
                        .attributes
                        .iter_mut()
                        .find(|a| attr_key(a).as_deref() == Some(attr))
                    {
                        Some(a) => {
                            a.value = Some(format!("{v:?}").into());
                            a.tbd.retain(|t| t.kind != sysml_ir::TbdKind::Value);
                        }
                        None => p.attributes.push(AttributeUsage {
                            redefines: vec![attr.to_string()],
                            value: Some(format!("{v:?}").into()),
                            unit: unit.map(str::to_string),
                            ..Default::default()
                        }),
                    }
                    return true;
                }
                _ => {}
            }
        }
        false
    }
    for pkg in &mut m.packages {
        if walk(pkg, owner, attr, v, unit) {
            return;
        }
    }
}

/// Top-level context parts (same rule as `budget`, see [`crate::budget`]).
fn root_defs(model: &Model) -> Vec<String> {
    crate::budget::root_names(model)
}

/// Definition names reachable from `root` over owned part usages (variation definitions
/// included when `with_variations`, their variants too).
fn reachable_types(idx: &RoleIndex<'_>, root: &str, with_variations: bool) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(n) = stack.pop() {
        if !seen.insert(n.clone()) {
            continue;
        }
        let Some(def) = idx.get(&n) else { continue };
        if def.is_variation && with_variations {
            for v in &def.variants {
                stack.push(last(&v.type_name).to_string());
            }
        }
        for p in idx.effective_parts(def) {
            if p.is_ref {
                continue;
            }
            if let Some(t) = p.type_name.as_deref() {
                stack.push(last(t).to_string());
            }
        }
    }
    seen
}

/// Concrete definitions reached from every root at an instantiated point.
fn reachable_from_roots(idx: &RoleIndex<'_>, m: &Model) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for r in root_defs(m) {
        out.extend(reachable_types(idx, &r, false));
    }
    out
}
