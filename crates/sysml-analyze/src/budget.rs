//! `budget` — cross-domain static budget rollup, DAG critical-path latency (including LLM
//! "thinking" time), pipeline FPS bottleneck, and top-3 hot-spot attribution over `sysml_ir::Model`.
//!
//! Contributions come only from budget roles (C1 / D1, see [`crate::roles`]): never from
//! attribute names. Attributes whose dimension matches a domain but carry no role are reported
//! as `untracked`, and a limited domain with untracked candidates is `incomplete` (D2), never a
//! silent pass.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use sysml_ir::names::last;

use serde::{Deserialize, Serialize};
use sysml_ir::{
    AttributeUsage, BudgetRole, Model, Package, PackageMember, PartDef, PartUsage, Verdict,
};

use sysml_ir::is_sysml_std_package;

mod chain;
mod timing;
use timing::build_hot_spots;

use crate::roles::{
    concrete_user_parts, instance_count, part_key, AttrValue, DimClass, EffectiveAttr, RoleIndex,
};

/// Optional user-specified budget ceilings for `--strict` pass/fail checks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BudgetLimits {
    pub max_latency_ms: Option<f64>,
    pub min_fps: Option<f64>,
    pub max_power_w: Option<f64>,
    pub max_mass_kg: Option<f64>,
    pub max_cost_usd: Option<f64>,
}

/// One contributor to a budget domain, ranked for hot-spot detection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotSpot {
    pub element: String,
    pub value: f64,
    pub pct_of_total: f64,
}

/// An attribute the rollup could not use (see [`DomainRollup::untracked`] / `unresolved`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UntrackedAttr {
    pub element: String,
    pub attribute: String,
    pub unit: String,
    pub value: Option<f64>,
}

/// Additive rollup for one physical/economic domain (mass, power, waste heat, cost).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DomainRollup {
    pub domain: String,
    pub unit: String,
    pub total: f64,
    pub limit: Option<f64>,
    pub margin: Option<f64>,
    pub status: Verdict,
    /// Number of attribute values summed into `total`.
    pub contributors: usize,
    pub hot_spots: Vec<HotSpot>,
    /// Attributes whose dimension matches this domain but that carry no budget role
    /// (e.g. an untagged `ratedPowerW [W]`): not summed, and they make a limited domain
    /// `incomplete`. Tag them (`budget = "..."`) or opt them out (`budget = "none"`).
    pub untracked: Vec<UntrackedAttr>,
    /// Role-tagged attributes whose value cannot be summed: `tbd_value`, a non-literal
    /// expression, or a unit whose scale is unknown. They make a limited domain `incomplete`.
    pub unresolved: Vec<UntrackedAttr>,
    /// Concrete part definitions of the model with role values in this domain that are never
    /// instantiated from a top-level context part (C1.6): not summed, and they make a limited
    /// domain `incomplete`. `value` is in the domain unit (`null` when it cannot be used).
    pub uninstantiated: Vec<UntrackedAttr>,
    /// Why a limited domain is (or would be) `incomplete`, in words.
    pub reasons: Vec<String>,
}

/// How the additive domains were rolled up (C1.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollupMode {
    /// Over part usages from the top-level context part(s): one count per instance.
    UsageTree,
    /// No top-level context part was found: one count per definition (domains `incomplete`).
    PerDefinition,
}

/// End-to-end DAG critical path & pipeline FPS bottleneck summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingBudget {
    pub critical_path_ms: f64,
    pub critical_path_nodes: Vec<String>,
    pub latency_limit_ms: Option<f64>,
    pub latency_margin_ms: Option<f64>,
    pub pipeline_fps: Option<f64>,
    pub fps_bottleneck_stage: Option<String>,
    pub min_fps_limit: Option<f64>,
    pub stage_hot_spots: Vec<HotSpot>,
    /// Verdict over `--max-latency-ms` / `--min-fps` (same rules as [`DomainRollup::status`]).
    pub status: Verdict,
    /// Time-dimension attributes (`s`) of parts without a role.
    pub untracked: Vec<UntrackedAttr>,
    /// Latency-role attributes whose value cannot be used.
    pub unresolved: Vec<UntrackedAttr>,
}

/// Complete cross-domain budget report produced by [`analyze_budgets`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetReport {
    /// `status == "pass"`: there is a limit, and every one is kept.
    pub ok: bool,
    /// The worst of the domains; `not_applicable` without any limit.
    pub status: Verdict,
    /// `usage_tree` (normal) or `per_definition` (fallback without a top-level context part).
    pub rollup: RollupMode,
    /// The top-level context parts the usage tree starts from (definition names, or names of
    /// package-level part usages).
    pub roots: Vec<String>,
    pub mass: DomainRollup,
    pub power: DomainRollup,
    pub waste_heat: DomainRollup,
    pub cost: DomainRollup,
    pub timing: TimingBudget,
}

#[derive(Default)]
struct DomainAcc {
    /// (element, summed value, instance count)
    items: Vec<(String, f64, usize)>,
    untracked: Vec<UntrackedAttr>,
    unresolved: Vec<UntrackedAttr>,
    uninstantiated: Vec<UntrackedAttr>,
    /// Model-level reasons that make a limited domain `incomplete`.
    reasons: Vec<String>,
}

impl DomainAcc {
    fn push_unique(list: &mut Vec<UntrackedAttr>, e: UntrackedAttr) {
        if !list
            .iter()
            .any(|x| x.element == e.element && x.attribute == e.attribute)
        {
            list.push(e);
        }
    }
}

fn entry(element: &str, a: &EffectiveAttr) -> UntrackedAttr {
    UntrackedAttr {
        element: element.to_string(),
        attribute: a.key.clone(),
        unit: a.unit.clone().unwrap_or_default(),
        value: a.number(),
    }
}

/// The additive domains of the usage-tree rollup (timing is a critical path, not a sum).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dom {
    Mass = 0,
    Power = 1,
    Heat = 2,
    Cost = 3,
}

const DOMS: [Dom; 4] = [Dom::Mass, Dom::Power, Dom::Heat, Dom::Cost];

fn dom_name(d: Dom) -> &'static str {
    match d {
        Dom::Mass => "mass",
        Dom::Power => "power",
        Dom::Heat => "waste_heat",
        Dom::Cost => "cost",
    }
}

fn dom_unit(d: Dom) -> &'static str {
    match d {
        Dom::Mass => "kg",
        Dom::Power | Dom::Heat => "W",
        Dom::Cost => "USD",
    }
}

/// What one instance of a definition contributes by itself (children excluded).
#[derive(Default)]
struct PartItems {
    items: Vec<(Dom, f64)>,
    /// D7: per domain, the part's own value is a `budget_aggregate` (replaces its subtree).
    aggregate: [bool; 4],
    unresolved: Vec<(Dom, UntrackedAttr)>,
    untracked: Vec<(Dom, UntrackedAttr)>,
    /// Latency-role sum in `s` (per definition; the critical path is not multiplied).
    latency: Option<f64>,
    time_unresolved: Vec<UntrackedAttr>,
    time_untracked: Vec<UntrackedAttr>,
}

/// Role contributions of one definition (or usage) from its effective attributes.
fn part_items(name: &str, attrs: &[EffectiveAttr]) -> PartItems {
    let mut out = PartItems::default();
    let (mut power, mut heat, mut efficiency) = (0.0, None, None);
    for a in attrs.iter().filter(|a| !a.is_evidence) {
        let Some(role) = a.role else {
            out.without_role(name, a);
            continue;
        };
        let value = match role {
            BudgetRole::Cost | BudgetRole::Efficiency => a.number(),
            _ => a.base_number(),
        };
        if role == BudgetRole::Efficiency {
            efficiency = value.or(efficiency);
            continue;
        }
        if role == BudgetRole::None || matches!(a.value, AttrValue::Absent) {
            continue;
        }
        let Some(v) = value else {
            match domain(role) {
                Some(d) => out.unresolved.push((d, entry(name, a))),
                None => out.time_unresolved.push(entry(name, a)),
            }
            continue;
        };
        match domain(role) {
            None => *out.latency.get_or_insert(0.0) += v,
            Some(d) => {
                out.aggregate[d as usize] |= a.aggregate;
                match d {
                    Dom::Power => power += v,
                    Dom::Heat => *heat.get_or_insert(0.0) += v,
                    Dom::Mass | Dom::Cost => out.items.push((d, v)),
                }
            }
        }
    }
    let power_is_total = std::mem::take(&mut out.aggregate[Dom::Power as usize]);
    if power > 0.0 {
        out.items.push((Dom::Power, power));
        out.aggregate[Dom::Power as usize] = power_is_total;
    }
    match (heat, efficiency) {
        (Some(heat), _) => out.items.push((Dom::Heat, heat)),
        (None, Some(eta)) if power > 0.0 && (0.0..1.0).contains(&eta) => {
            // Heat that comes from the power of all parts below is the heat of all of them.
            out.items.push((Dom::Heat, power * (1.0 - eta)));
            out.aggregate[Dom::Heat as usize] = power_is_total;
        }
        _ => {}
    }
    out
}

impl PartItems {
    /// Notes an attribute that has the unit of a domain and no role.
    fn without_role(&mut self, name: &str, a: &EffectiveAttr) {
        for d in domains_of_unit(a) {
            self.untracked.push((*d, entry(name, a)));
        }
        if a.dim() == Some(DimClass::Time) && !matches!(a.value, AttrValue::Tbd) {
            self.time_untracked.push(entry(name, a));
        }
    }
}

/// Contributions of one instance subtree, before it is scaled by its multiplicity.
#[derive(Default)]
struct SubTree {
    items: [Vec<(String, f64, usize)>; 4],
    unresolved: [Vec<UntrackedAttr>; 4],
    untracked: [Vec<UntrackedAttr>; 4],
}

impl SubTree {
    /// Reports that nobody knows how many of `u` there are, in each domain that `sub` is in.
    fn unknown_count(&mut self, sub: &SubTree, element: &str, u: &PartUsage) {
        let count = u.multiplicity.as_ref().map(|m| m.render());
        for d in DOMS {
            if sub.items[d as usize].is_empty() {
                continue;
            }
            let e = UntrackedAttr {
                element: element.to_string(),
                attribute: format!("multiplicity {}", count.as_deref().unwrap_or_default()),
                unit: dom_unit(d).to_string(),
                value: None,
            };
            DomainAcc::push_unique(&mut self.unresolved[d as usize], e);
        }
    }

    fn absorb(&mut self, child: SubTree, factor: u64) {
        for d in 0..4 {
            for (path, v, k) in child.items[d].iter().cloned() {
                if factor > 0 {
                    self.items[d].push((path, v * factor as f64, k * factor as usize));
                }
            }
            for e in child.unresolved[d].iter().cloned() {
                DomainAcc::push_unique(&mut self.unresolved[d], e);
            }
            for e in child.untracked[d].iter().cloned() {
                DomainAcc::push_unique(&mut self.untracked[d], e);
            }
        }
    }
}

/// What a part of a package is called: by its type if it has no name.
fn top_name(u: &PartUsage) -> String {
    let of_type = || u.type_names.first().map(|t| last(t).to_string());
    part_key(u).or_else(of_type).unwrap_or_default()
}

static NO_TYPE: LazyLock<PartDef> = LazyLock::new(PartDef::default);

/// Walks the part-usage tree from the top-level context part(s) (C1.6): a definition's role
/// values count once per usage instance, times the usage's fixed multiplicity.
struct UsageWalker<'i, 'a> {
    idx: &'i RoleIndex<'a>,
    reached: BTreeSet<String>,
    /// Structural reasons that make every limited domain `incomplete` (cycles).
    issues: Vec<String>,
    /// D7: per-domain "overlapping aggregate" reasons (a part and a descendant both carry the
    /// same role and the parent value is not marked `budget_aggregate`).
    overlaps: [Vec<String>; 4],
}

impl<'i, 'a> UsageWalker<'i, 'a> {
    /// The sum over the parts at the top of the model, and their names.
    fn model(&mut self, model: &'a Model) -> (SubTree, Vec<String>) {
        let (defs, usages) = find_roots(model);
        let (mut total, mut roots) = (SubTree::default(), Vec::new());
        for def in defs {
            roots.push(def.name.clone());
            let sub = self.usage(def, &[], &[], &def.name, &mut Vec::new());
            total.absorb(sub, 1);
        }
        for u in usages {
            self.top(u, &mut total);
            roots.push(top_name(u));
        }
        (total, roots)
    }

    /// Adds the part `u` of a package to `total`.
    fn top(&mut self, u: &'a PartUsage, total: &mut SubTree) {
        let def = self.def_of(u.type_names.first());
        let name = top_name(u);
        let attrs: Vec<&AttributeUsage> = u.attributes.iter().collect();
        let nested: Vec<&PartUsage> = u.nested_parts.iter().collect();
        let sub = self.usage(def, &attrs, &nested, &name, &mut Vec::new());
        let count = instance_count(u.multiplicity.as_ref());
        if count.is_err() {
            total.unknown_count(&sub, &name, u);
        }
        total.absorb(sub, count.unwrap_or_else(|lower| lower));
    }

    /// The definition `name`. A part without one holds only what it says itself: `NO_TYPE`.
    fn def_of(&self, name: Option<&String>) -> &'a PartDef {
        name.and_then(|t| self.idx.get(t)).unwrap_or(&NO_TYPE)
    }

    fn instance(
        &mut self,
        def: &'a PartDef,
        attr_overlays: &[&'a AttributeUsage],
        extra_parts: &[&'a PartUsage],
        path: &str,
        stack: &mut Vec<String>,
    ) -> SubTree {
        self.reached.insert(def.name.clone());
        let attrs = self.idx.effective_attributes(def);
        let attrs = self.idx.overlay_attributes(attrs, attr_overlays, &def.name);
        let name = Some(def.name.as_str()).filter(|n| !n.is_empty());
        let own = part_items(name.unwrap_or(path), &attrs);
        let own_aggregate = own.aggregate;
        let own_domains: [bool; 4] = DOMS.map(|d| own.items.iter().any(|(x, _)| *x == d));
        let mut sub = SubTree::default();
        // Children are collected apart so an aggregate can replace them (D7).
        let mut kids = SubTree::default();
        for (d, v) in own.items {
            sub.items[d as usize].push((path.to_string(), v, 1));
        }
        for (d, e) in own.unresolved {
            DomainAcc::push_unique(&mut sub.unresolved[d as usize], e);
        }
        for (d, e) in own.untracked {
            DomainAcc::push_unique(&mut sub.untracked[d as usize], e);
        }

        for p in self.idx.parts_with(def, extra_parts) {
            if p.is_ref {
                continue; // a reference is not an owned instance
            }
            let child = self.def_of(p.type_name.as_ref());
            let child_path = format!("{path}.{}", p.key);
            if stack.iter().any(|s| s == &child.name) {
                let lower = match instance_count(p.multiplicity.as_ref()) {
                    Ok(n) | Err(n) => n,
                };
                if lower > 0 {
                    self.issues.push(format!(
                        "composition cycle at `{child_path}` (`{}` contains itself at least once): \
                         instance count is unbounded",
                        child.name
                    ));
                } else {
                    // Optional recursion (`part subcomponents[*] : Self`): zero instances are
                    // required; a recursive definition with role values of its own is open.
                    let own = part_items(&child.name, &self.idx.effective_attributes(child));
                    let mult = p
                        .multiplicity
                        .as_ref()
                        .map(|m| m.render())
                        .unwrap_or_default();
                    for d in DOMS {
                        if own.items.iter().any(|(x, _)| *x == d) {
                            DomainAcc::push_unique(
                                &mut kids.unresolved[d as usize],
                                UntrackedAttr {
                                    element: child_path.clone(),
                                    attribute: format!("multiplicity {mult} (recursive)"),
                                    unit: dom_unit(d).to_string(),
                                    value: None,
                                },
                            );
                        }
                    }
                }
                continue;
            }
            let child_sub = self.usage(child, &p.attributes, &p.nested_parts, &child_path, stack);
            match instance_count(p.multiplicity.as_ref()) {
                Ok(n) => kids.absorb(child_sub, n),
                Err(lower) => {
                    let mult = p
                        .multiplicity
                        .as_ref()
                        .map(|m| m.render())
                        .unwrap_or_default();
                    for d in DOMS {
                        if !child_sub.items[d as usize].is_empty() {
                            DomainAcc::push_unique(
                                &mut kids.unresolved[d as usize],
                                UntrackedAttr {
                                    element: child_path.clone(),
                                    attribute: format!("multiplicity {mult}"),
                                    unit: dom_unit(d).to_string(),
                                    value: None,
                                },
                            );
                        }
                    }
                    // The lower bound keeps `fail` sound; `unresolved` keeps `pass` impossible.
                    kids.absorb(child_sub, lower);
                }
            }
        }
        for d in DOMS {
            let i = d as usize;
            if own_aggregate[i] {
                // The part's own value already is its subtree's total: it replaces them.
                kids.items[i].clear();
                kids.unresolved[i].clear();
                kids.untracked[i].clear();
            } else if own_domains[i] && !kids.items[i].is_empty() {
                let first = kids.items[i][0].0.clone();
                let msg = format!(
                    "overlapping aggregate: `{path}` (`{}`) has its own {} value and so do its parts \
                     (e.g. `{first}`); mark the parent attribute `budget_aggregate` if it is the \
                     subtree total, otherwise remove the double entry",
                    def.name,
                    dom_name(d)
                );
                if !self.overlaps[i].contains(&msg) {
                    self.overlaps[i].push(msg);
                }
            }
        }
        sub.absorb(kids, 1);
        sub
    }

    /// One usage typed by `def`: a variation definition is a choice that `budget` does not
    /// bind (listed as `unresolved`), anything else is walked as an instance.
    fn usage(
        &mut self,
        def: &'a PartDef,
        attr_overlays: &[&'a AttributeUsage],
        extra_parts: &[&'a PartUsage],
        path: &str,
        stack: &mut Vec<String>,
    ) -> SubTree {
        if stack.iter().any(|s| s == &def.name) {
            self.issues.push(format!(
                "composition cycle at `{path}` (`{}` contains itself): instance count is unbounded",
                def.name
            ));
            return SubTree::default();
        }
        let depth = stack.len();
        stack.extend(Some(def.name.clone()).filter(|n| !n.is_empty()));
        let sub = if def.is_variation {
            self.reached.insert(def.name.clone());
            let mut sub = SubTree::default();
            let mut contributes = [false; 4];
            for v in &def.variants {
                if let Some(alt) = self.idx.get(&v.type_name) {
                    let alt_sub = self.usage(alt, &[], &[], &format!("{path}.{}", v.name), stack);
                    for d in DOMS {
                        contributes[d as usize] |= !alt_sub.items[d as usize].is_empty();
                    }
                    for d in 0..4 {
                        for e in alt_sub.untracked[d].iter().cloned() {
                            DomainAcc::push_unique(&mut sub.untracked[d], e);
                        }
                    }
                }
            }
            for d in DOMS {
                if contributes[d as usize] {
                    DomainAcc::push_unique(
                        &mut sub.unresolved[d as usize],
                        UntrackedAttr {
                            element: path.to_string(),
                            attribute: format!("variation {} (variant not bound)", def.name),
                            unit: dom_unit(d).to_string(),
                            value: None,
                        },
                    );
                }
            }
            sub
        } else {
            self.instance(def, attr_overlays, extra_parts, path, stack)
        };
        stack.truncate(depth);
        sub
    }
}

/// Every part definition of the model's own packages (abstract and variation ones included).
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

/// Top-level context parts: concrete part definitions of the model's own packages that are
/// not the type of an owned part usage (nor a variant) anywhere in those packages, plus
/// package-level part usages. Returns (root definitions, package-level usages).
fn find_roots(model: &Model) -> (Vec<&PartDef>, Vec<&PartUsage>) {
    fn collect_usage_types(u: &PartUsage, used: &mut BTreeSet<String>) {
        if !u.is_ref {
            for t in &u.type_names {
                used.insert(last(t).to_string());
            }
        }
        for n in &u.nested_parts {
            collect_usage_types(n, used);
        }
    }
    fn walk<'a>(pkg: &'a Package, used: &mut BTreeSet<String>, usages: &mut Vec<&'a PartUsage>) {
        for m in &pkg.members {
            match m {
                PackageMember::Package(sub) => walk(sub, used, usages),
                PackageMember::PartDef(p) => {
                    for u in &p.parts {
                        collect_usage_types(u, used);
                    }
                    for v in &p.variants {
                        let t = &v.type_name;
                        used.insert(last(t).to_string());
                    }
                }
                PackageMember::PartUsage(u) if !u.is_ref => {
                    collect_usage_types(u, used);
                    usages.push(u);
                }
                _ => {}
            }
        }
    }
    let mut used = BTreeSet::new();
    let mut usages = Vec::new();
    for pkg in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk(pkg, &mut used, &mut usages);
    }
    // A concrete definition that another user definition specializes is a base type, not a
    // context: its values reach the tree through its specializations.
    let specialized: BTreeSet<String> = user_part_defs(model)
        .iter()
        .flat_map(|p| p.specializes.iter())
        .map(|t| last(t).to_string())
        .collect();
    let candidates: Vec<&PartDef> = concrete_user_parts(model)
        .into_iter()
        .filter(|p| !used.contains(&p.name) && !specialized.contains(&p.name))
        .collect();
    // An `individual part def` names one specific instance (e.g. the serial unit `'SN-1042'`
    // of `PumpP40`); it is a root only when there is no other context part.
    let roots = if candidates.iter().any(|p| !p.is_individual) {
        candidates
            .into_iter()
            .filter(|p| !p.is_individual)
            .collect()
    } else {
        candidates
    };
    (roots, usages)
}

/// Rollup totals of one definition's instance subtree (C3: budget totals bound to requirements
/// and the context totals of design points). `open[d]` lists why domain `d` is not summable
/// (unresolved / untracked values, overlapping aggregates, cycles); empty = complete.
pub(crate) struct SubtreeTotals {
    pub totals: [f64; 4],
    pub open: [Vec<String>; 4],
}

pub(crate) fn subtree_totals(idx: &RoleIndex<'_>, name: &str) -> SubtreeTotals {
    let Some(def) = idx.get(name) else {
        return SubtreeTotals {
            totals: [0.0; 4],
            open: DOMS.map(|_| vec![format!("`{name}` is not a part definition")]),
        };
    };
    totals_of(idx, |walker| {
        walker.usage(def, &[], &[], &def.name, &mut Vec::new())
    })
}

/// The totals of the part or the part definition `name` at the top of the model.
pub(crate) fn top_totals(idx: &RoleIndex<'_>, model: &Model, name: &str) -> SubtreeTotals {
    let mut parts = find_roots(model).1;
    parts.retain(|u| top_name(u) == name);
    if parts.is_empty() {
        return subtree_totals(idx, name);
    }
    totals_of(idx, |walker| {
        let mut total = SubTree::default();
        parts.iter().for_each(|u| walker.top(u, &mut total));
        total
    })
}

fn totals_of<'i, 'a>(
    idx: &'i RoleIndex<'a>,
    sum: impl FnOnce(&mut UsageWalker<'i, 'a>) -> SubTree,
) -> SubtreeTotals {
    let mut walker = UsageWalker {
        idx,
        reached: BTreeSet::new(),
        issues: Vec::new(),
        overlaps: Default::default(),
    };
    let sub = sum(&mut walker);
    let mut out = SubtreeTotals {
        totals: [0.0; 4],
        open: Default::default(),
    };
    for d in DOMS {
        let i = d as usize;
        out.totals[i] = sub.items[i].iter().map(|(_, v, _)| *v).sum();
        let open = &mut out.open[i];
        open.extend(
            sub.unresolved[i]
                .iter()
                .map(|e| format!("unresolved `{}.{}`", e.element, e.attribute)),
        );
        open.extend(
            sub.untracked[i]
                .iter()
                .map(|e| format!("untracked `{}.{}` [{}]", e.element, e.attribute, e.unit)),
        );
        open.extend(walker.overlaps[i].iter().cloned());
        open.extend(walker.issues.iter().cloned());
    }
    out
}

/// The parts at the top of the model by name (see [`BudgetReport::roots`]), each with the
/// definitions that it starts from.
pub(crate) fn roots(model: &Model) -> Vec<(String, Vec<String>)> {
    let (defs, usages) = find_roots(model);
    let defs = defs.iter().map(|d| (d.name.clone(), vec![d.name.clone()]));
    let usages = usages.into_iter().map(|u| {
        let mut types = Vec::new();
        types_in(u, &mut types);
        (top_name(u), types)
    });
    defs.chain(usages).collect()
}

/// Adds the types of `u` and of the parts that are written in it.
pub(crate) fn types_in(u: &PartUsage, out: &mut Vec<String>) {
    if !u.is_ref {
        out.extend(u.type_names.first().map(|t| last(t).to_string()));
        u.nested_parts.iter().for_each(|n| types_in(n, out));
    }
}

/// Analyze cross-domain budgets, DAG critical-path latency, pipeline FPS bottleneck, and top-3
/// hot spots on a [`Model`].
///
/// Contributions come only from budget roles (D1): an attribute that is, or redefines, a
/// role-tagged attribute (`#[sysml::attr(budget = "...")]` or a sysml-std role attribute such
/// as `PowerElement::ratedPower`). Attributes of requirement definitions, evidence attributes
/// and `tbd_value` attributes are never contributions nor `untracked` (role-tagged
/// `tbd_value` ones are listed as `unresolved`).
///
/// Mass, power, waste heat and cost roll up over the **usage tree** (C1.6): from the top-level
/// context part(s) (see [`BudgetReport::roots`]), every owned part usage is an instance, so a
/// definition used twice counts twice (times a fixed `[n]` multiplicity). Concrete definitions
/// never reached from a root are listed as `uninstantiated` (not summed). Without any root the
/// rollup falls back to one count per definition and every limited domain is `incomplete`.
pub fn analyze_budgets(model: &Model, limits: &BudgetLimits) -> BudgetReport {
    sysml_ir::scope::analyze(model, |model| budgets(model, limits))
}

fn budgets(model: &Model, limits: &BudgetLimits) -> BudgetReport {
    let idx = RoleIndex::new(model);
    let concrete = concrete_user_parts(model);
    let mut walker = UsageWalker {
        idx: &idx,
        reached: BTreeSet::new(),
        issues: Vec::new(),
        overlaps: Default::default(),
    };
    let (mut total, roots) = walker.model(model);
    let mut accs: [DomainAcc; 4] = Default::default();
    let has_root = !roots.is_empty() || concrete.is_empty();
    let rollup = match has_root {
        true => {
            never_used(&idx, &concrete, &walker.reached, &mut total, &mut accs);
            RollupMode::UsageTree
        }
        false => {
            per_definition(&idx, &concrete, &mut total, &mut accs);
            RollupMode::PerDefinition
        }
    };
    let SubTree {
        items,
        unresolved,
        untracked,
    } = total;
    let sums = items.into_iter().zip(unresolved).zip(untracked);
    let sums = sums.zip(walker.overlaps);
    for (acc, (((items, unresolved), untracked), overlaps)) in accs.iter_mut().zip(sums) {
        acc.reasons.extend(overlaps);
        for issue in &walker.issues {
            if !acc.reasons.contains(issue) {
                acc.reasons.push(issue.clone());
            }
        }
        (acc.items, acc.unresolved, acc.untracked) = (items, unresolved, untracked);
    }
    let [mass, power, heat, cost] = accs;
    let mass = build_rollup("mass", "kg", mass, limits.max_mass_kg);
    let power = build_rollup("power", "W", power, limits.max_power_w);
    let waste_heat = build_rollup("waste_heat", "W", heat, None);
    let cost = build_rollup("cost", "USD", cost, limits.max_cost_usd);
    let timing = timing::timing(&idx, model, limits);

    let domains = [&mass, &power, &waste_heat, &cost].map(|d| d.status);
    let status = Verdict::all(domains.into_iter().chain([timing.status]));
    BudgetReport {
        ok: status.is_pass(),
        status,
        rollup,
        roots,
        mass,
        power,
        waste_heat,
        cost,
        timing,
    }
}

/// Without a part at the top every definition counts once, and the result is not trusted.
fn per_definition(
    idx: &RoleIndex<'_>,
    concrete: &[&PartDef],
    total: &mut SubTree,
    accs: &mut [DomainAcc; 4],
) {
    for p in concrete {
        let own = part_items(&p.name, &idx.effective_attributes(p));
        for (d, v) in own.items {
            total.items[d as usize].push((p.name.clone(), v, 1));
        }
        for (d, e) in own.unresolved {
            DomainAcc::push_unique(&mut total.unresolved[d as usize], e);
        }
        for (d, e) in own.untracked {
            DomainAcc::push_unique(&mut total.untracked[d as usize], e);
        }
    }
    for acc in accs {
        acc.reasons.push(
            "no top-level context part (every concrete part definition is used inside \
             another): counted once per definition, instance counts unknown"
                .to_string(),
        );
    }
}

/// Definitions that nothing at the top uses are reported: not summed, and not left out.
fn never_used(
    idx: &RoleIndex<'_>,
    concrete: &[&PartDef],
    reached: &BTreeSet<String>,
    total: &mut SubTree,
    accs: &mut [DomainAcc; 4],
) {
    // What a used definition specializes is counted in that one.
    let used = reached.iter().filter_map(|n| idx.get(n));
    let used: BTreeSet<&str> = used
        .flat_map(|d| idx.lineage(d))
        .map(|d| d.name.as_str())
        .collect();
    for p in concrete.iter().filter(|p| !used.contains(p.name.as_str())) {
        for a in idx.effective_attributes(p) {
            if a.is_evidence || matches!(a.value, AttrValue::Absent) {
                continue;
            }
            let mut e = entry(&p.name, &a);
            let Some(role) = a.role else {
                for d in domains_of_unit(&a) {
                    DomainAcc::push_unique(&mut total.untracked[*d as usize], e.clone());
                }
                continue;
            };
            let Some(d) = domain(role) else { continue };
            if d != Dom::Cost {
                e.value = a.base_number();
                e.unit = dom_unit(d).to_string();
            }
            accs[d as usize].uninstantiated.push(e);
        }
    }
}

/// The domain that sums up a role.
fn domain(role: BudgetRole) -> Option<Dom> {
    match role {
        BudgetRole::Mass => Some(Dom::Mass),
        BudgetRole::Power => Some(Dom::Power),
        BudgetRole::WasteHeat => Some(Dom::Heat),
        BudgetRole::Cost => Some(Dom::Cost),
        BudgetRole::Latency | BudgetRole::Efficiency | BudgetRole::None => None,
    }
}

/// The domains that an attribute without a role could belong to, by its unit.
fn domains_of_unit(a: &EffectiveAttr) -> &'static [Dom] {
    match a.dim() {
        _ if matches!(a.value, AttrValue::Tbd) => &[],
        Some(DimClass::Mass) => &[Dom::Mass],
        Some(DimClass::Power) => &[Dom::Power, Dom::Heat],
        _ => &[],
    }
}

fn render_attr_list(label: &str, list: &[UntrackedAttr], out: &mut String) {
    if list.is_empty() {
        return;
    }
    let items = list
        .iter()
        .map(|u| {
            let v = u.value.map(|v| format!(" = {v}")).unwrap_or_default();
            let unit = if u.unit.is_empty() {
                String::new()
            } else {
                format!(" [{}]", u.unit)
            };
            format!("`{}.{}`{v}{unit}", u.element, u.attribute)
        })
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!("  - {label}: {items}\n"));
}

/// Render a [`BudgetReport`] as clean Markdown.
pub fn render_budget_markdown(r: &BudgetReport) -> String {
    let mut out = String::new();
    out.push_str("# Cross-Domain System Budget & Critical-Path Report\n\n");
    out.push_str(&format!("- **Overall Status:** {}\n", r.status.label()));
    out.push_str(&format!(
        "- **Rollup:** {} from {}\n",
        match r.rollup {
            RollupMode::UsageTree => "per usage instance",
            RollupMode::PerDefinition => "per definition (no top-level context part)",
        },
        if r.roots.is_empty() {
            "—".to_string()
        } else {
            r.roots
                .iter()
                .map(|x| format!("`{x}`"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    out.push_str(&format!(
        "- **Critical Path Latency:** {:.2} ms ({}){} [{}]\n",
        r.timing.critical_path_ms,
        if r.timing.critical_path_nodes.is_empty() {
            "none".to_string()
        } else {
            r.timing.critical_path_nodes.join(" -> ")
        },
        r.timing
            .latency_margin_ms
            .map(|m| format!(" | margin: {m:+.2} ms"))
            .unwrap_or_default(),
        r.timing.status.label()
    ));
    if let Some(fps) = r.timing.pipeline_fps {
        out.push_str(&format!(
            "- **Pipeline Throughput:** {:.2} FPS (bottleneck: `{}`)\n",
            fps,
            r.timing.fps_bottleneck_stage.as_deref().unwrap_or("—")
        ));
    }
    render_attr_list("untracked (no budget role)", &r.timing.untracked, &mut out);
    render_attr_list(
        "unresolved (role, no usable value)",
        &r.timing.unresolved,
        &mut out,
    );
    for d in [&r.mass, &r.power, &r.waste_heat, &r.cost] {
        let lim = d
            .limit
            .map(|l| {
                format!(
                    " / limit {:.2} {} (margin {:+.2})",
                    l,
                    d.unit,
                    d.margin.unwrap_or(0.0)
                )
            })
            .unwrap_or_default();
        let top = d
            .hot_spots
            .iter()
            .map(|h| format!("`{}` ({:.1}%)", h.element, h.pct_of_total))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "- **{}:** {:.2} {}{} [{}] ({} contributors){}\n",
            d.domain,
            d.total,
            d.unit,
            lim,
            d.status.label(),
            d.contributors,
            if top.is_empty() {
                String::new()
            } else {
                format!(" — hot spots: {top}")
            }
        ));
        render_attr_list("untracked (no budget role)", &d.untracked, &mut out);
        render_attr_list(
            "unresolved (role, no usable value)",
            &d.unresolved,
            &mut out,
        );
        render_attr_list(
            "uninstantiated (not reached from a context part)",
            &d.uninstantiated,
            &mut out,
        );
        if d.limit.is_some() && d.status == Verdict::Unknown {
            for reason in &d.reasons {
                out.push_str(&format!("  - unknown: {reason}\n"));
            }
        }
    }
    out
}

fn build_rollup(domain: &str, unit: &str, mut acc: DomainAcc, limit: Option<f64>) -> DomainRollup {
    // One hot-spot row per element (usage path), instances merged.
    let mut merged: Vec<(String, f64, usize)> = Vec::new();
    for (el, v, k) in acc.items.drain(..) {
        match merged.iter_mut().find(|(e, _, _)| *e == el) {
            Some(m) => {
                m.1 += v;
                m.2 += k;
            }
            None => merged.push((el, v, k)),
        }
    }
    let total: f64 = merged.iter().map(|(_, v, _)| *v).sum();
    let contributors: usize = merged.iter().map(|(_, _, k)| *k).sum();
    let mut reasons = std::mem::take(&mut acc.reasons);
    if !acc.untracked.is_empty() {
        reasons.push(format!(
            "{} attribute(s) of this dimension have no budget role (untracked)",
            acc.untracked.len()
        ));
    }
    if !acc.unresolved.is_empty() {
        reasons.push(format!(
            "{} role value(s) cannot be summed (unresolved)",
            acc.unresolved.len()
        ));
    }
    if !acc.uninstantiated.is_empty() {
        reasons.push(format!(
            "{} role value(s) belong to definitions never instantiated from a top-level context part (uninstantiated)",
            acc.uninstantiated.len()
        ));
    }
    if merged.is_empty() {
        reasons.push("no contributors".to_string());
    }
    let status = match limit {
        None => Verdict::NotApplicable,
        // An overlap double-counts, so an excess proves nothing: incomplete, not fail (D7).
        Some(_)
            if reasons
                .iter()
                .any(|r| r.starts_with("overlapping aggregate")) =>
        {
            Verdict::Unknown
        }
        Some(l) if total > l + 1e-9 => Verdict::Fail,
        Some(_) if !reasons.is_empty() => Verdict::Unknown,
        Some(_) => Verdict::Pass,
    };
    let items: Vec<(String, f64)> = merged.into_iter().map(|(e, v, _)| (e, v)).collect();
    DomainRollup {
        domain: domain.to_string(),
        unit: unit.to_string(),
        total: round2(total),
        limit,
        margin: limit.map(|l| round2(l - total)),
        status,
        contributors,
        hot_spots: build_hot_spots(&items, total),
        untracked: acc.untracked,
        unresolved: acc.unresolved,
        uninstantiated: acc.uninstantiated,
        reasons,
    }
}

fn round2(v: f64) -> f64 {
    let r = (v * 100.0).round() / 100.0;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_model::{def, usage};
    use sysml_ir::{
        AttributeUsage, ConnectionKind, ConnectionUsage, Package, PackageMember, PartUsage,
    };

    fn attr(name: &str, val: &str, unit: Option<&str>, role: Option<BudgetRole>) -> AttributeUsage {
        AttributeUsage {
            name: Some(name.into()),
            value: Some(val.into()),
            unit: unit.map(String::from),
            budget_role: role,
            ..Default::default()
        }
    }

    /// D7: a parent role value and a descendant's of the same role overlap (incomplete, never
    /// a false fail); `budget_aggregate` on the parent replaces the subtree's contributions.
    #[test]
    fn aggregate_role_replaces_subtree_and_overlap_is_incomplete() {
        let build = |aggregate: bool| {
            let mut tool_mass = attr("mass", "2.0", Some("kg"), Some(BudgetRole::Mass));
            tool_mass.budget_aggregate = aggregate;
            Model::new(vec![Package {
                name: "Agg".into(),
                members: vec![
                    def(
                        "Motor",
                        vec![attr("mass", "0.5", Some("kg"), Some(BudgetRole::Mass))],
                    ),
                    PackageMember::PartDef(PartDef {
                        name: "Tool".into(),
                        attributes: vec![tool_mass],
                        parts: vec![PartUsage {
                            name: Some("motor".into()),
                            type_names: vec!["Motor".into()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    PackageMember::PartDef(PartDef {
                        name: "Bench".into(),
                        parts: vec![PartUsage {
                            name: Some("tools".into()),
                            type_names: vec!["Tool".into()],
                            multiplicity: Some(sysml_ir::Multiplicity {
                                lower: None,
                                upper: "2".into(),
                            }),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                ],
                ..Default::default()
            }])
        };
        let limits = BudgetLimits {
            max_mass_kg: Some(4.5),
            ..Default::default()
        };
        // Overlap: 2 x (2.0 + 0.5) = 5.0 > 4.5, but the excess is a double count -> incomplete.
        let r = analyze_budgets(&build(false), &limits);
        assert_eq!(r.mass.total, 5.0);
        assert_eq!(r.mass.status, Verdict::Unknown, "{:?}", r.mass.reasons);
        assert!(r
            .mass
            .reasons
            .iter()
            .any(|x| x.starts_with("overlapping aggregate")));
        assert!(!r.ok);
        // Aggregate: the tool mass replaces the motor's -> 2 x 2.0 = 4.0, pass.
        let r = analyze_budgets(&build(true), &limits);
        assert_eq!(r.mass.total, 4.0);
        assert_eq!(r.mass.status, Verdict::Pass, "{:?}", r.mass.reasons);
        assert!(r.ok);
    }

    #[test]
    fn edge_ai_robot_critical_path_fps_and_hot_spots_from_roles() {
        let mut pkg = Package {
            name: "EdgeAiRobot".into(),
            ..Default::default()
        };
        pkg.members.push(def(
            "Camera",
            vec![
                attr(
                    "frameLatency",
                    "0.016",
                    Some("s"),
                    Some(BudgetRole::Latency),
                ),
                attr("ratedPower", "3.0", Some("W"), Some(BudgetRole::Power)),
                attr("mass", "0.05", Some("kg"), Some(BudgetRole::Mass)),
                attr("unitCost", "45.0", None, Some(BudgetRole::Cost)),
            ],
        ));
        pkg.members.push(def(
            "EdgeLlmAccelerator",
            vec![
                // LLM thinking time = time-to-first-token + decode time (40 tokens / 80 tok/s),
                // each a latency-role attribute: 120 ms + 500 ms = 620 ms.
                attr("ttft", "0.120", Some("s"), Some(BudgetRole::Latency)),
                attr("decodeTime", "0.5", Some("s"), Some(BudgetRole::Latency)),
                attr("ratedPower", "25.0", Some("W"), Some(BudgetRole::Power)),
                attr("eta", "0.75", None, Some(BudgetRole::Efficiency)),
                attr("mass", "80", Some("g"), Some(BudgetRole::Mass)),
                attr("unitCost", "149.0", None, Some(BudgetRole::Cost)),
            ],
        ));
        pkg.members.push(def(
            "MotorCtrl",
            vec![
                attr("loopLatency", "0.005", Some("s"), Some(BudgetRole::Latency)),
                attr("ratedPower", "12.0", Some("W"), Some(BudgetRole::Power)),
                attr("mass", "0.12", Some("kg"), Some(BudgetRole::Mass)),
                attr("unitCost", "35.0", None, Some(BudgetRole::Cost)),
            ],
        ));
        pkg.members.push(PackageMember::PartDef(PartDef {
            name: "SmartRobot".into(),
            parts: vec![
                PartUsage {
                    name: Some("cam".into()),
                    type_names: vec!["Camera".into()],
                    ..Default::default()
                },
                PartUsage {
                    name: Some("llm".into()),
                    type_names: vec!["EdgeLlmAccelerator".into()],
                    ..Default::default()
                },
                PartUsage {
                    name: Some("ctrl".into()),
                    type_names: vec!["MotorCtrl".into()],
                    ..Default::default()
                },
            ],
            connections: vec![
                ConnectionUsage {
                    kind: ConnectionKind::Connection,
                    from: Some("cam.out".into()),
                    to: Some("llm.in".into()),
                    ..Default::default()
                },
                ConnectionUsage {
                    kind: ConnectionKind::Connection,
                    from: Some("llm.out".into()),
                    to: Some("ctrl.in".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }));

        let model = Model::new(vec![pkg]);
        let limits = BudgetLimits {
            max_latency_ms: Some(500.0), // 641 ms > 500 ms -> FAIL!
            min_fps: Some(2.0),          // 1.61 FPS < 2.0 -> FAIL!
            max_power_w: Some(50.0),     // 40 W <= 50 W -> PASS
            max_mass_kg: Some(0.50),     // 0.25 kg <= 0.50 -> PASS
            max_cost_usd: Some(250.0),   // 229 <= 250 -> PASS
        };

        let report = analyze_budgets(&model, &limits);
        assert!(!report.ok);
        assert!((report.timing.critical_path_ms - 641.0).abs() < 1e-6);
        assert_eq!(
            report.timing.critical_path_nodes,
            vec!["cam", "llm", "ctrl"]
        );
        assert_eq!(report.timing.status, Verdict::Fail);
        assert_eq!(report.timing.fps_bottleneck_stage.as_deref(), Some("llm"));
        assert_eq!(report.timing.stage_hot_spots[0].element, "llm");
        assert_eq!(report.power.status, Verdict::Pass);
        assert!(report.power.status.is_pass() && (report.power.total - 40.0).abs() < 1e-6);
        assert!(report.mass.status.is_pass() && (report.mass.total - 0.25).abs() < 1e-6);
        assert!(report.cost.status.is_pass() && (report.cost.total - 229.0).abs() < 1e-6);
        assert!((report.waste_heat.total - 6.25).abs() < 1e-6);
    }

    /// A3: a domain with no limit and no contributors is `not_applicable`, not `pass`. When every
    /// domain is, the overall `ok` is false and the markdown says NOT APPLICABLE.
    #[test]
    fn domain_without_contributors_or_limit_is_not_applicable_not_pass() {
        let model = Model::new(vec![Package {
            name: "Bare".into(),
            members: vec![def("Frame", vec![attr("label", "1.0", None, None)])],
            ..Default::default()
        }]);
        let r = analyze_budgets(&model, &BudgetLimits::default());
        assert_eq!(r.mass.status, Verdict::NotApplicable);
        assert_eq!(r.mass.status.as_str(), "not_applicable");
        assert_eq!(r.power.status, Verdict::NotApplicable);
        assert_eq!(r.cost.status, Verdict::NotApplicable);
        assert!(!r.ok, "every domain not applicable must not be ok");
        assert_eq!(r.status, Verdict::NotApplicable);
        assert!(render_budget_markdown(&r).contains("**Overall Status:** NOT APPLICABLE"));
    }

    /// Power has a figure but no limit: nothing was checked, so nothing passes. With a limit on it,
    /// the domains without one do not count.
    #[test]
    fn a_figure_without_a_limit_is_no_pass() {
        let watts = attr("ratedPowerW", "2000.0", Some("W"), Some(BudgetRole::Power));
        let model = Model::new(vec![Package {
            name: "Heater".into(),
            members: vec![def("Element", vec![watts])],
            ..Default::default()
        }]);
        let r = analyze_budgets(&model, &BudgetLimits::default());
        assert_eq!((r.power.total, r.ok), (2000.0, false));
        assert_eq!(r.power.status, Verdict::NotApplicable);
        assert_eq!(r.status, Verdict::NotApplicable);

        let r = analyze_budgets(&model, &power_limit(2500.0));
        assert_eq!(
            (r.power.status, r.status, r.ok),
            (Verdict::Pass, Verdict::Pass, true)
        );
        assert_eq!(r.mass.status, Verdict::NotApplicable);
        assert!(render_budget_markdown(&r).contains("**Overall Status:** PASS"));
    }

    /// A3: a limit with zero contributors stays incomplete, never not applicable.
    #[test]
    fn limited_domain_without_contributors_stays_incomplete() {
        let model = Model::new(vec![Package {
            name: "Bare".into(),
            members: vec![def("Frame", vec![attr("label", "1.0", None, None)])],
            ..Default::default()
        }]);
        let r = analyze_budgets(
            &model,
            &BudgetLimits {
                max_mass_kg: Some(5.0),
                ..Default::default()
            },
        );
        assert_eq!(r.mass.status, Verdict::Unknown);
        assert!(!r.ok);
        assert_ne!(r.status, Verdict::NotApplicable);
    }

    /// P2 regression: a 2000 W element named `ratedPowerW` without a role used to be
    /// invisible (total 0 W, `pass: true`). It is now `untracked` and the limited power domain
    /// is `incomplete`, so `ok` is false.
    #[test]
    fn untagged_watts_are_untracked_and_never_a_silent_pass() {
        let pkg = Package {
            name: "WaterHeater".into(),
            members: vec![def(
                "HeatingElement",
                vec![
                    attr("ratedPowerW", "2000.0", Some("W"), None),
                    attr("supplyVoltage", "230.0", Some("V"), None),
                ],
            )],
            ..Default::default()
        };
        let model = Model::new(vec![pkg]);
        let r = analyze_budgets(
            &model,
            &BudgetLimits {
                max_power_w: Some(100.0),
                ..Default::default()
            },
        );
        assert!(!r.ok);
        assert_eq!(r.power.status, Verdict::Unknown);
        assert_eq!(r.power.contributors, 0);
        assert_eq!(r.power.untracked.len(), 1);
        assert_eq!(r.power.untracked[0].attribute, "ratedPowerW");
        assert_eq!(r.power.untracked[0].value, Some(2000.0));
        // No limit and no mass roles: nothing to check, which is not a pass.
        assert_eq!(r.mass.status, Verdict::NotApplicable);

        // Tagging it makes the budget decidable: 2000 W > 100 W -> fail.
        let mut tagged = model.clone();
        if let PackageMember::PartDef(p) = &mut tagged.packages[0].members[0] {
            p.attributes[0].budget_role = Some(BudgetRole::Power);
        }
        let r = analyze_budgets(
            &tagged,
            &BudgetLimits {
                max_power_w: Some(100.0),
                ..Default::default()
            },
        );
        assert_eq!(r.power.status, Verdict::Fail);
        assert!((r.power.total - 2000.0).abs() < 1e-9);
        assert!(r.power.untracked.is_empty());
    }

    #[test]
    fn tbd_and_none_roles_and_inherited_std_roles() {
        let base = PartDef {
            name: "PowerElement".into(),
            is_abstract: true,
            attributes: vec![AttributeUsage {
                name: Some("ratedPower".into()),
                unit: Some("W".into()),
                budget_role: Some(BudgetRole::Power),
                ..Default::default()
            }],
            ..Default::default()
        };
        let fan = PartDef {
            name: "Fan".into(),
            specializes: vec!["PowerElement".into()],
            attributes: vec![
                AttributeUsage {
                    redefines: vec!["ratedPower".into()],
                    value: Some("170.0".into()),
                    unit: Some("W".into()),
                    ..Default::default()
                },
                attr("supplyCapacity", "500.0", Some("W"), Some(BudgetRole::None)),
            ],
            ..Default::default()
        };
        let pump = PartDef {
            name: "Pump".into(),
            specializes: vec!["PowerElement".into()],
            attributes: vec![AttributeUsage {
                redefines: vec!["ratedPower".into()],
                unit: Some("W".into()),
                tbd: vec![sysml_ir::TbdMark::new(
                    sysml_ir::TbdKind::Value,
                    "datasheet pending",
                )],
                ..Default::default()
            }],
            ..Default::default()
        };
        let model = Model::new(vec![Package {
            name: "Vent".into(),
            members: vec![
                PackageMember::PartDef(base),
                PackageMember::PartDef(fan),
                PackageMember::PartDef(pump),
            ],
            ..Default::default()
        }]);
        let r = analyze_budgets(
            &model,
            &BudgetLimits {
                max_power_w: Some(1000.0),
                ..Default::default()
            },
        );
        assert!((r.power.total - 170.0).abs() < 1e-9);
        assert!(r.power.untracked.is_empty(), "{:?}", r.power.untracked);
        assert_eq!(r.power.unresolved.len(), 1);
        assert_eq!(r.power.unresolved[0].element, "Pump");
        assert_eq!(r.power.status, Verdict::Unknown);
        assert!(!r.ok);
    }

    fn fan_model(context_parts: Vec<PartUsage>, extra: Vec<PackageMember>) -> Model {
        let mut members = vec![
            def(
                "Fan",
                vec![attr(
                    "ratedPower",
                    "170.0",
                    Some("W"),
                    Some(BudgetRole::Power),
                )],
            ),
            PackageMember::PartDef(PartDef {
                name: "VentUnit".into(),
                parts: context_parts,
                ..Default::default()
            }),
        ];
        members.extend(extra);
        Model::new(vec![Package {
            name: "Vent".into(),
            members,
            ..Default::default()
        }])
    }

    fn power_limit(w: f64) -> BudgetLimits {
        BudgetLimits {
            max_power_w: Some(w),
            ..Default::default()
        }
    }

    /// C1.6: two usages of one fan definition total 2 x 170 W (used to be 170 W).
    #[test]
    fn two_usages_of_one_definition_count_twice() {
        let model = fan_model(
            vec![usage("supplyFan", "Fan"), usage("exhaustFan", "Fan")],
            vec![],
        );
        let r = analyze_budgets(&model, &power_limit(300.0));
        assert_eq!(r.rollup, RollupMode::UsageTree);
        assert_eq!(r.roots, vec!["VentUnit"]);
        assert!((r.power.total - 340.0).abs() < 1e-9, "{:?}", r.power);
        assert_eq!(r.power.contributors, 2);
        assert_eq!(r.power.status, Verdict::Fail);
        let els: Vec<&str> = r
            .power
            .hot_spots
            .iter()
            .map(|h| h.element.as_str())
            .collect();
        assert!(els.contains(&"VentUnit.supplyFan") && els.contains(&"VentUnit.exhaustFan"));
    }

    #[test]
    fn fixed_multiplicity_nested_and_inherited_usages_multiply() {
        // VentUnit { fans[3] : Fan; bank : FanBank }, FanBank :> AbstractBank { (inherited) pair[2] : Fan }
        let mut fans = usage("fans", "Fan");
        fans.multiplicity = Some(sysml_ir::Multiplicity::new(None::<String>, "3"));
        let mut pair = usage("pair", "Fan");
        pair.multiplicity = Some(sysml_ir::Multiplicity::new(Some("2"), "2"));
        let bank_base = PackageMember::PartDef(PartDef {
            name: "AbstractBank".into(),
            is_abstract: true,
            parts: vec![pair],
            ..Default::default()
        });
        let bank = PackageMember::PartDef(PartDef {
            name: "FanBank".into(),
            specializes: vec!["AbstractBank".into()],
            ..Default::default()
        });
        let model = fan_model(vec![fans, usage("bank", "FanBank")], vec![bank_base, bank]);
        let r = analyze_budgets(&model, &power_limit(1000.0));
        assert!((r.power.total - 5.0 * 170.0).abs() < 1e-9, "{:?}", r.power);
        assert_eq!(r.power.contributors, 5);
        assert_eq!(r.power.status, Verdict::Pass);
        assert!(r.ok);
    }

    #[test]
    fn open_multiplicity_is_unresolved_lower_bound_never_a_pass() {
        let mut fans = usage("fans", "Fan");
        fans.multiplicity = Some(sysml_ir::Multiplicity::new(Some("1"), "*"));
        let model = fan_model(vec![fans], vec![]);
        let r = analyze_budgets(&model, &power_limit(1000.0));
        assert!((r.power.total - 170.0).abs() < 1e-9);
        assert_eq!(r.power.status, Verdict::Unknown);
        assert_eq!(r.power.unresolved[0].element, "VentUnit.fans");
        assert!(r.power.unresolved[0].attribute.contains("[1..*]"));
        // The lower bound alone already exceeds a small limit: `fail` is sound.
        let r = analyze_budgets(&model, &power_limit(100.0));
        assert_eq!(r.power.status, Verdict::Fail);
    }

    #[test]
    fn uninstantiated_definitions_are_listed_and_make_limited_domains_incomplete() {
        let heater = def(
            "Heater",
            vec![attr(
                "ratedPower",
                "2000.0",
                Some("W"),
                Some(BudgetRole::Power),
            )],
        );
        // `Spare` is only used inside an abstract definition nobody specializes or uses.
        let orphan_holder = PackageMember::PartDef(PartDef {
            name: "UnusedAssembly".into(),
            is_abstract: true,
            parts: vec![usage("h", "Heater")],
            ..Default::default()
        });
        let model = fan_model(vec![usage("fan", "Fan")], vec![heater, orphan_holder]);
        let r = analyze_budgets(&model, &power_limit(1000.0));
        assert!((r.power.total - 170.0).abs() < 1e-9);
        assert_eq!(
            r.power.uninstantiated.len(),
            1,
            "{:?}",
            r.power.uninstantiated
        );
        assert_eq!(r.power.uninstantiated[0].element, "Heater");
        assert_eq!(r.power.uninstantiated[0].value, Some(2000.0));
        assert_eq!(r.power.status, Verdict::Unknown);
        assert!(r.power.reasons.iter().any(|x| x.contains("uninstantiated")));
        assert!(!r.ok);
        // No limit on power: nothing to check.
        let r = analyze_budgets(&model, &BudgetLimits::default());
        assert_eq!(r.power.status, Verdict::NotApplicable);
    }

    #[test]
    fn ref_usages_variations_and_usage_level_redefinitions() {
        let mut r#ref = usage("observed", "Fan");
        r#ref.is_ref = true;
        let mut boosted = usage("boosted", "Fan");
        boosted.attributes.push(AttributeUsage {
            redefines: vec!["ratedPower".into()],
            value: Some("200.0".into()),
            unit: Some("W".into()),
            ..Default::default()
        });
        let variation = PackageMember::PartDef(PartDef {
            name: "FanChoice".into(),
            is_variation: true,
            variants: vec![sysml_ir::VariantPart {
                name: "std".into(),
                type_name: "Fan".into(),
                doc: None,
            }],
            ..Default::default()
        });
        let model = fan_model(
            vec![r#ref, boosted, usage("choice", "FanChoice")],
            vec![variation],
        );
        let r = analyze_budgets(&model, &power_limit(1000.0));
        // ref: not an owned instance; boosted: usage-level value; variation: unbound choice.
        assert!((r.power.total - 200.0).abs() < 1e-9, "{:?}", r.power);
        assert_eq!(r.power.unresolved.len(), 1);
        assert!(r.power.unresolved[0].attribute.contains("FanChoice"));
        assert_eq!(r.power.status, Verdict::Unknown);
    }

    #[test]
    fn no_root_falls_back_per_definition_and_is_incomplete() {
        // A contains B and B contains A: no top-level context part.
        let model = Model::new(vec![Package {
            name: "Loop".into(),
            members: vec![
                PackageMember::PartDef(PartDef {
                    name: "A".into(),
                    attributes: vec![attr(
                        "ratedPower",
                        "10.0",
                        Some("W"),
                        Some(BudgetRole::Power),
                    )],
                    parts: vec![usage("b", "B")],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "B".into(),
                    attributes: vec![attr(
                        "ratedPower",
                        "5.0",
                        Some("W"),
                        Some(BudgetRole::Power),
                    )],
                    parts: vec![usage("a", "A")],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        }]);
        let r = analyze_budgets(&model, &power_limit(1000.0));
        assert_eq!(r.rollup, RollupMode::PerDefinition);
        assert!(r.roots.is_empty());
        assert!((r.power.total - 15.0).abs() < 1e-9);
        assert_eq!(r.power.status, Verdict::Unknown);
        assert!(r
            .power
            .reasons
            .iter()
            .any(|x| x.contains("no top-level context part")));
    }
}
