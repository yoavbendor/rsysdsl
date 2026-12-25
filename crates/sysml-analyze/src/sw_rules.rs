//! C4.2 / D5: SW/HW execution rules on the generic IR (`E003`, `E004`, `W001`).
//!
//! The rules find software concepts by **specialization of the `SysmlStdSoftware` types**, never
//! by element or attribute names chosen by the author, so they are the same for
//! models written with the macros and for lifted `.sysml` files:
//!
//! - **Kinds.** A part definition is a partition / task / compute node / bus when its
//!   specialization chain reaches `SysmlStdSoftware::SwPartition` / `SwTask` / `ComputeNode` /
//!   `BusChannel` (resolved through the model's definitions, or named qualified
//!   `SysmlStdSoftware::X` / unresolved simple `X` when the library is not loaded).
//!   `AiComponent` and `SafetyGuardrail` are partition markers.
//! - **ASIL.** The highest ASIL of the `@SafetyGoal` requirements the partition (or an ancestor)
//!   satisfies; an `@AsilDecomposition` witness naming the partition overrides it with the
//!   decomposed ASIL. No ASIL = QM.
//! - **Fallback.** A sub-state named after a satisfied goal's `safeState` in a state machine the
//!   partition exhibits or is the subject of.
//! - **Timing.** `period`, `deadline`, `wcet` features (own, inherited or redefined) converted to
//!   seconds; `cores` and `maxUtilization` on compute nodes.
//! - **Structure.** Connections and allocations of every part definition, endpoints resolved as
//!   usage paths (`perception.obstaclesOut`, `perception.detectTask`) through effective parts.
//!
//! Codes:
//! - `E003` (error): task `wcet > deadline`, `deadline > period`, `wcet > period` (no deadline),
//!   non-positive period / negative wcet; compute node utilization (sum of `wcet / period` of the
//!   tasks allocated to it, directly or via their partition) above `maxUtilization * cores`.
//! - `E004` (error): an ASIL C/D partition that is neither a `SafetyGuardrail` nor has a fallback
//!   receives data from an AI component or a QM partition that is not a guardrail, directly or
//!   through non-partition parts (buses) — i.e. without a guardrail partition in between.
//! - `W001` (warning): a safety-relevant partition (ASIL A..D) that neither it nor any
//!   specialization of it is allocated to a compute node.
//!
//! `E001` (broken connections) and `E002` (dangling `satisfy`) are compile errors on the macro
//! path. On lifted IR they are covered by the OMG validation in `rsysdsl audit` (unresolved
//! endpoint / requirement references are `model_ref` errors) and by
//! [`crate::validate_model_ir`].

use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::names::last_bare;

use sysml_ir::{
    Model, Package, PackageMember, PartDef, RequirementDef, Severity, StateDef, StateUsage,
};

use crate::ir_validate::IrDiagnostic;
use crate::roles::{base_scale, AttrValue, EffectiveAttr, RoleIndex};
use sysml_ir::is_sysml_std_package;

/// Name of the sysml-std package that declares the SW/HW execution bases.
pub const SOFTWARE_PACKAGE: &str = "SysmlStdSoftware";

const PARTITION: &str = "SwPartition";
const AI: &str = "AiComponent";
const GUARDRAIL: &str = "SafetyGuardrail";
const TASK: &str = "SwTask";
const NODE: &str = "ComputeNode";
const BUS: &str = "BusChannel";
const KINDS: [&str; 6] = [PARTITION, AI, GUARDRAIL, TASK, NODE, BUS];

/// ASIL rank: QM = 0, A = 1 .. D = 4 (accepts `ASIL_D`, `AsilD`, `D`, `QM`).
fn asil_rank(label: &str) -> Option<u8> {
    let l = label
        .trim()
        .trim_matches('"')
        .to_ascii_uppercase()
        .replace(['_', '-', ' '], "");
    Some(match l.as_str() {
        "QM" => 0,
        "ASILA" | "A" => 1,
        "ASILB" | "B" => 2,
        "ASILC" | "C" => 3,
        "ASILD" | "D" => 4,
        _ => return None,
    })
}

fn asil_label(rank: u8) -> &'static str {
    match rank {
        1 => "ASIL_A",
        2 => "ASIL_B",
        3 => "ASIL_C",
        4 => "ASIL_D",
        _ => "QM",
    }
}

/// What the rules know about one part definition.
#[derive(Debug, Clone, Default)]
struct SwFacts {
    name: String,
    kinds: BTreeSet<&'static str>,
    asil: u8,
    fallback: bool,
}

impl SwFacts {
    fn is(&self, k: &str) -> bool {
        self.kinds.contains(k)
    }
    fn partition(&self) -> bool {
        self.is(PARTITION)
    }
}

struct Ctx<'a> {
    idx: RoleIndex<'a>,
    software_defs: BTreeSet<&'a str>,
    requirements: BTreeMap<String, &'a RequirementDef>,
    decompositions: BTreeMap<String, u8>,
    state_defs: BTreeMap<String, &'a StateDef>,
    facts: BTreeMap<String, SwFacts>,
    /// Effective part usages per definition name, by usage key (computed lazily).
    parts: std::cell::RefCell<
        BTreeMap<String, std::rc::Rc<BTreeMap<String, crate::roles::EffectivePart<'a>>>>,
    >,
    empty: SwFacts,
}

fn walk_pkg<'a>(pkg: &'a Package, f: &mut dyn FnMut(&'a Package, &'a PackageMember)) {
    for m in &pkg.members {
        if let PackageMember::Package(sub) = m {
            walk_pkg(sub, f);
        } else {
            f(pkg, m);
        }
    }
}

impl<'a> Ctx<'a> {
    fn new(model: &'a Model) -> Self {
        let mut software_defs = BTreeSet::new();
        let mut requirements = BTreeMap::new();
        let mut decompositions: BTreeMap<String, u8> = BTreeMap::new();
        let mut state_defs = BTreeMap::new();
        for top in &model.packages {
            walk_pkg(top, &mut |pkg, m| match m {
                PackageMember::PartDef(p) => {
                    if pkg.name == SOFTWARE_PACKAGE {
                        software_defs.insert(p.name.as_str());
                    }
                    for d in &p.asil_decompositions {
                        for (part, asil) in
                            [(&d.left_part, &d.left_asil), (&d.right_part, &d.right_asil)]
                        {
                            if let Some(r) = asil_rank(asil) {
                                let e = decompositions
                                    .entry(last_bare(part).to_string())
                                    .or_insert(r);
                                *e = (*e).max(r);
                            }
                        }
                    }
                }
                PackageMember::RequirementDef(r) => {
                    requirements.entry(r.name.clone()).or_insert(r);
                    if let Some(sn) = &r.short_name {
                        requirements.entry(sn.clone()).or_insert(r);
                    }
                }
                PackageMember::StateDef(s) => {
                    state_defs.entry(s.name.clone()).or_insert(s);
                }
                _ => {}
            });
        }
        let mut ctx = Self {
            idx: RoleIndex::new(model),
            software_defs,
            requirements,
            decompositions,
            state_defs,
            facts: BTreeMap::new(),
            parts: Default::default(),
            empty: SwFacts::default(),
        };
        let mut all: Vec<&'a PartDef> = Vec::new();
        for top in &model.packages {
            walk_pkg(top, &mut |_, m| {
                if let PackageMember::PartDef(p) = m {
                    all.push(p);
                }
            });
        }
        for p in all {
            let f = ctx.compute_facts(p);
            ctx.facts.entry(p.name.clone()).or_insert(f);
        }
        ctx
    }

    fn kinds_of(&self, def: &'a PartDef) -> BTreeSet<&'static str> {
        let mut kinds = BTreeSet::new();
        for d in self.idx.lineage(def) {
            if self.software_defs.contains(d.name.as_str()) {
                if let Some(k) = KINDS.iter().find(|k| **k == d.name) {
                    kinds.insert(*k);
                }
            }
            for sup in &d.specializes {
                let s = last_bare(sup);
                let Some(k) = KINDS.iter().find(|k| **k == s) else {
                    continue;
                };
                let qualified_std = sup.trim().starts_with(&format!("{SOFTWARE_PACKAGE}::"));
                let resolved = self.idx.get(sup);
                let resolved_std =
                    resolved.is_some_and(|r| self.software_defs.contains(r.name.as_str()));
                if qualified_std || resolved_std || resolved.is_none() {
                    kinds.insert(*k);
                }
            }
        }
        if kinds.contains(AI) || kinds.contains(GUARDRAIL) {
            kinds.insert(PARTITION);
        }
        kinds
    }

    fn satisfied_goals(&self, def: &'a PartDef) -> Vec<&'a RequirementDef> {
        let mut out = Vec::new();
        for d in self.idx.lineage(def) {
            for s in &d.satisfies {
                let key = last_bare(&s.requirement);
                if let Some(r) = self
                    .requirements
                    .get(key)
                    .or_else(|| self.requirements.get(s.requirement.as_str()))
                {
                    if r.safety_goal.is_some()
                        && !out.iter().any(|x: &&RequirementDef| x.name == r.name)
                    {
                        out.push(*r);
                    }
                }
            }
        }
        out
    }

    fn compute_facts(&self, def: &'a PartDef) -> SwFacts {
        let kinds = self.kinds_of(def);
        if kinds.is_empty() {
            return SwFacts::default();
        }
        let goals = self.satisfied_goals(def);
        let goal_asil = goals
            .iter()
            .filter_map(|g| g.safety_goal.as_ref().and_then(|sg| asil_rank(&sg.asil)))
            .max()
            .unwrap_or(0);
        let lineage = self.idx.lineage(def);
        let asil = lineage
            .iter()
            .find_map(|d| self.decompositions.get(d.name.as_str()).copied())
            .unwrap_or(goal_asil);
        // Compared case-insensitively: `safe_state = "SafeStop"` names the emitted `state safeStop`.
        let safe_states: BTreeSet<String> = goals
            .iter()
            .filter_map(|g| g.safety_goal.as_ref())
            .map(|sg| sg.safe_state.to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let fallback = !safe_states.is_empty() && self.has_state_named(&lineage, &safe_states);
        SwFacts {
            name: def.name.clone(),
            kinds,
            asil,
            fallback,
        }
    }

    fn has_state_named(&self, lineage: &[&'a PartDef], names: &BTreeSet<String>) -> bool {
        fn usage_has(u: &StateUsage, names: &BTreeSet<String>) -> bool {
            names.contains(&u.name.to_ascii_lowercase())
                || u.states.iter().any(|s| usage_has(s, names))
        }
        let def_has = |sd: &StateDef| sd.states.iter().any(|s| usage_has(s, names));
        let lineage_names: BTreeSet<&str> = lineage.iter().map(|d| d.name.as_str()).collect();
        for d in lineage {
            for ex in &d.exhibit_states {
                if ex.states.iter().any(|s| usage_has(s, names)) {
                    return true;
                }
                if let Some(sd) = ex
                    .type_name
                    .as_deref()
                    .and_then(|t| self.state_defs.get(last_bare(t)))
                {
                    if def_has(sd) {
                        return true;
                    }
                }
            }
        }
        self.state_defs.values().any(|sd| {
            sd.subject_type
                .as_deref()
                .is_some_and(|t| lineage_names.contains(last_bare(t)))
                && def_has(sd)
        })
    }

    fn facts(&self, def: &PartDef) -> &SwFacts {
        self.facts.get(&def.name).unwrap_or(&self.empty)
    }

    fn parts_of(
        &self,
        def: &'a PartDef,
    ) -> std::rc::Rc<BTreeMap<String, crate::roles::EffectivePart<'a>>> {
        if let Some(p) = self.parts.borrow().get(&def.name) {
            return p.clone();
        }
        let map: BTreeMap<_, _> = self
            .idx
            .effective_parts(def)
            .into_iter()
            .map(|p| (p.key.clone(), p))
            .collect();
        let rc = std::rc::Rc::new(map);
        self.parts.borrow_mut().insert(def.name.clone(), rc.clone());
        rc
    }

    /// Resolve a usage path (`a.b`) inside `owner` to the definitions along it.
    fn resolve_path(
        &self,
        owner: &'a PartDef,
        path: &[&str],
    ) -> Option<Vec<(&'a PartDef, Vec<&'a sysml_ir::AttributeUsage>)>> {
        let mut cur = owner;
        let mut out = Vec::new();
        for seg in path {
            let parts = self.parts_of(cur);
            let p = parts.get(last_bare(seg))?;
            let ty = self.idx.get(p.type_name.as_deref()?)?;
            out.push((ty, p.attributes.clone()));
            cur = ty;
        }
        Some(out)
    }

    fn timing(&self, def: &'a PartDef, overlays: &[&'a sysml_ir::AttributeUsage]) -> Timing {
        let attrs =
            self.idx
                .overlay_attributes(self.idx.effective_attributes(def), overlays, &def.name);
        let get = |k: &str| attrs.iter().find(|a| a.key == k);
        let secs = |a: Option<&EffectiveAttr>| {
            a.and_then(|a| match a.value {
                AttrValue::Number(v) => Some(v * base_scale(a.unit.as_deref())?),
                _ => None,
            })
        };
        let num = |a: Option<&EffectiveAttr>| a.and_then(EffectiveAttr::number);
        Timing {
            period: secs(get("period")),
            deadline: secs(get("deadline")),
            wcet: secs(get("wcet")),
            cores: num(get("cores")),
            max_utilization: num(get("maxUtilization")),
        }
    }

    /// Utilization (`sum wcet / period`) of the tasks of a partition (recursively), or of a task.
    fn utilization(
        &self,
        def: &'a PartDef,
        overlays: &[&'a sysml_ir::AttributeUsage],
        depth: usize,
    ) -> f64 {
        if depth > 16 {
            return 0.0;
        }
        let f = self.facts(def);
        if f.is(TASK) {
            let t = self.timing(def, overlays);
            return match (t.wcet, t.period) {
                (Some(w), Some(p)) if p > 0.0 => w / p,
                _ => 0.0,
            };
        }
        let mut sum = 0.0;
        for p in self.parts_of(def).values() {
            if p.is_ref {
                continue;
            }
            let Some(ty) = p.type_name.as_deref().and_then(|t| self.idx.get(t)) else {
                continue;
            };
            let tf = self.facts(ty);
            if tf.is(TASK) || tf.partition() {
                let n = crate::roles::instance_count(p.multiplicity.as_ref()).unwrap_or_else(|l| l)
                    as f64;
                sum += n * self.utilization(ty, &p.attributes, depth + 1);
            }
        }
        sum
    }
}

#[derive(Debug, Default)]
struct Timing {
    period: Option<f64>,
    deadline: Option<f64>,
    wcet: Option<f64>,
    cores: Option<f64>,
    max_utilization: Option<f64>,
}

fn diag(
    code: &str,
    severity: Severity,
    element: String,
    hint: String,
    message: String,
    fix: String,
) -> IrDiagnostic {
    IrDiagnostic {
        code: code.to_string(),
        severity,
        element,
        source_hint: hint,
        message,
        suggested_fix: fix,
    }
}

fn user_defs(model: &Model) -> Vec<&PartDef> {
    let mut out = Vec::new();
    for top in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk_pkg(top, &mut |_, m| {
            if let PackageMember::PartDef(p) = m {
                out.push(p);
            }
        });
    }
    out
}

/// Run `E003`, `E004` and `W001` over any model (see the module docs).
pub fn check_software_rules(model: &Model) -> Vec<IrDiagnostic> {
    sysml_ir::scope::analyze(model, software_rules)
}

fn software_rules(model: &Model) -> Vec<IrDiagnostic> {
    let ctx = Ctx::new(model);
    let defs = user_defs(model);
    if !defs.iter().any(|d| !ctx.facts(d).kinds.is_empty()) {
        return Vec::new();
    }
    let concrete = defs.iter().copied().filter(|d| !d.is_abstract);
    let mut diags = Vec::new();
    for task in concrete.clone().filter(|d| ctx.facts(d).is(TASK)) {
        task_timing(&task.name, &ctx.timing(task, &[]), &mut diags);
    }
    let mut allocated = BTreeSet::new();
    for owner in &defs {
        node_loads(&ctx, owner, &mut allocated, &mut diags);
    }
    for owner in &defs {
        unguarded_flows(&ctx, owner, &mut diags);
    }
    // A partition counts as allocated when one that specializes it is.
    let allocated = allocated.iter().filter_map(|n| ctx.idx.get(n));
    let allocated: BTreeSet<&str> = allocated
        .flat_map(|d| ctx.idx.lineage(d))
        .map(|d| d.name.as_str())
        .collect();
    for d in concrete.filter(|d| !allocated.contains(d.name.as_str())) {
        not_allocated(&ctx, d, &mut diags);
    }
    diags
}

/// E003: a task that cannot be done in its time.
fn task_timing(task: &str, t: &Timing, diags: &mut Vec<IrDiagnostic>) {
    let mut report = |values: String, problem: String, fix: String| {
        diags.push(diag(
            "E003",
            Severity::Error,
            task.to_string(),
            format!("{task} ({values})"),
            format!("task `{task}` has {problem}"),
            fix,
        ));
    };
    match (t.wcet, t.deadline) {
        (Some(w), Some(dl)) if w > dl => report(
            format!("wcet={w} s, deadline={dl} s"),
            format!("wcet ({w} s) > deadline ({dl} s)"),
            format!("reduce `wcet` to <= {dl} s or relax `deadline` on `{task}`"),
        ),
        _ => {}
    }
    match (t.deadline, t.period) {
        (Some(dl), Some(p)) if dl > p => report(
            format!("deadline={dl} s, period={p} s"),
            format!("deadline ({dl} s) > period ({p} s)"),
            format!("set `deadline` <= {p} s or increase `period` on `{task}`"),
        ),
        _ => {}
    }
    match (t.wcet, t.period) {
        (Some(w), Some(p)) if p <= 0.0 || w < 0.0 => report(
            format!("wcet={w} s, period={p} s"),
            format!("non-positive period ({p} s) or negative wcet ({w} s)"),
            format!("set a positive `period` and a non-negative `wcet` on `{task}`"),
        ),
        (Some(w), Some(p)) if t.deadline.is_none() && w > p => report(
            format!("wcet={w} s, period={p} s"),
            format!("wcet ({w} s) > period ({p} s)"),
            format!("reduce `wcet` to <= {p} s or increase `period` on `{task}`"),
        ),
        _ => {}
    }
}

/// E003: a node with more work than it can do. Adds the partitions that `owner` puts on a node
/// to `allocated`.
fn node_loads<'a>(
    ctx: &Ctx<'a>,
    owner: &'a PartDef,
    allocated: &mut BTreeSet<String>,
    diags: &mut Vec<IrDiagnostic>,
) {
    let mut loads: BTreeMap<&str, (f64, &PartDef)> = BTreeMap::new();
    for a in &owner.allocations {
        let path = |end: &str| ctx.resolve_path(owner, &end.split('.').collect::<Vec<_>>());
        let node = path(&a.to).and_then(|chain| Some(chain.last()?.0));
        let Some(node) = node.filter(|node| ctx.facts(node).is(NODE)) else {
            continue;
        };
        let source = path(&a.from).unwrap_or_default();
        let partitions = source.iter().filter(|(ty, _)| ctx.facts(ty).partition());
        allocated.extend(partitions.map(|(ty, _)| ty.name.clone()));
        if let Some((ty, overlays)) = source.last() {
            loads.entry(&a.to).or_insert((0.0, node)).0 += ctx.utilization(ty, overlays, 0);
        }
    }
    for (path, (used, node)) in loads {
        let t = ctx.timing(node, &[]);
        let (Some(max), cores) = (t.max_utilization, t.cores.unwrap_or(1.0)) else {
            continue;
        };
        let (name, limit) = (&node.name, max * cores);
        if used <= limit + 1e-9 {
            continue;
        }
        diags.push(diag(
            "E003",
            Severity::Error,
            name.clone(),
            format!(
                "{}.{path} : {name} (used={used:.3}, limit={limit:.3} across {cores} core(s))",
                owner.name
            ),
            format!(
                "compute node `{name}` utilization {:.1}% exceeds limit {:.1}% ({cores} core(s) x {:.0}%)",
                used * 100.0,
                limit * 100.0,
                max * 100.0
            ),
            format!("offload a task from `{name}`, reduce task `wcet`, or add cores"),
        ));
    }
}

/// Which part of an assembly sends data to which.
#[derive(Default)]
struct DataFlow {
    parts: BTreeMap<String, SwFacts>,
    /// By sender: the receiver, and the name of the connection.
    to: BTreeMap<String, Vec<(String, String)>>,
}

impl DataFlow {
    fn of<'a>(ctx: &Ctx<'a>, owner: &'a PartDef) -> Self {
        let mut out = Self::default();
        for c in &owner.connections {
            let (Some(from), Some(to)) = (c.from.as_deref(), c.to.as_deref()) else {
                continue;
            };
            let ends = (Self::end(ctx, owner, from), Self::end(ctx, owner, to));
            let (Some((a, a_facts, a_receives)), Some((b, b_facts, b_receives))) = ends else {
                continue;
            };
            let name = c.name.clone().unwrap_or(format!("{from} -> {to}"));
            out.parts.insert(a.clone(), a_facts);
            out.parts.insert(b.clone(), b_facts);
            let (sender, receiver) = match a_receives && !b_receives {
                true => (b, a),
                false => (a, b),
            };
            out.to.entry(sender).or_default().push((receiver, name));
        }
        out
    }

    /// The part at the end `path` of a connection, and whether its port is the receiving one.
    fn end<'a>(ctx: &Ctx<'a>, owner: &'a PartDef, path: &str) -> Option<(String, SwFacts, bool)> {
        let (part, port) = path.rsplit_once('.')?;
        let chain = ctx.resolve_path(owner, &part.split('.').collect::<Vec<_>>())?;
        let (ty, _) = chain.last()?;
        let mut ports = ctx.idx.lineage(ty).into_iter().flat_map(|d| &d.ports);
        let port =
            ports.find(|p| p.name == port || p.redefines.iter().any(|r| last_bare(r) == port));
        let receives = port.is_some_and(|p| p.conjugated);
        Some((part.to_string(), ctx.facts(ty).clone(), receives))
    }

    /// The partitions that data from `from` reaches first, through buses and nodes, each with
    /// the connection that it leaves by.
    fn first_partitions(&self, from: &str) -> Vec<(&str, &str)> {
        let next = |part: &str| self.to.get(part).into_iter().flatten();
        let mut stack: Vec<(&str, &str)> = next(from)
            .map(|(to, name)| (to.as_str(), name.as_str()))
            .collect();
        let mut seen = BTreeSet::from([from]);
        let mut out = Vec::new();
        while let Some((part, by)) = stack.pop() {
            if !seen.insert(part) {
                continue;
            }
            match self.parts[part].partition() {
                true => out.push((part, by)),
                false => stack.extend(next(part).map(|(to, _)| (to.as_str(), by))),
            }
        }
        out
    }
}

/// E004: data from an untrusted partition (AI, QM) reaches one of ASIL C or D without a guard.
fn unguarded_flows<'a>(ctx: &Ctx<'a>, owner: &'a PartDef, diags: &mut Vec<IrDiagnostic>) {
    let flow = DataFlow::of(ctx, owner);
    let is_untrusted = |f: &SwFacts| f.partition() && !f.is(GUARDRAIL) && (f.is(AI) || f.asil == 0);
    for (from, source) in flow.parts.iter().filter(|(_, f)| is_untrusted(f)) {
        for (to, by) in flow.first_partitions(from) {
            let target = &flow.parts[to];
            if target.asil < 3 || target.is(GUARDRAIL) || target.fallback {
                continue;
            }
            diags.push(diag(
                "E004",
                Severity::Error,
                by.to_string(),
                format!("{}: {from} -> {to}", owner.name),
                format!(
                    "high-integrity partition `{}` ({}) consumes data from `{}` ({}{}) without a safety guardrail partition in between or a fallback state",
                    target.name,
                    asil_label(target.asil),
                    source.name,
                    if source.asil == 0 { "QM" } else { asil_label(source.asil) },
                    if source.is(AI) { ", AI component" } else { "" }
                ),
                format!(
                    "route `{by}` through a partition specializing `SafetyGuardrail` (`safety_guardrail(true)` on a builder model), or give `{to}` a fallback: exhibit a state machine with the satisfied safety goal's `safe_state`"
                ),
            ));
        }
    }
}

/// W001: a partition that matters for safety and is on no node.
fn not_allocated(ctx: &Ctx<'_>, d: &PartDef, diags: &mut Vec<IrDiagnostic>) {
    let facts = ctx.facts(d);
    if !facts.partition() || facts.asil == 0 {
        return;
    }
    let (name, label) = (&d.name, asil_label(facts.asil));
    diags.push(diag(
        "W001",
        Severity::Warning,
        name.clone(),
        format!("{name} ({label})"),
        format!(
            "safety-critical partition `{name}` ({label}) is not allocated to any ComputeNode yet"
        ),
        format!(
            "add `#[sysml::allocate(from = <{name} usage>, to = <ComputeNode usage>)]` (builder: `SwAllocation`) when the hardware mapping is decided"
        ),
    ));
}

/// [`check_software_rules`] with the package owning each diagnostic's element (for `lint`).
pub fn check_software_rules_by_package(model: &Model) -> Vec<(String, IrDiagnostic)> {
    sysml_ir::scope::analyze(model, software_rules_by_package)
}

fn software_rules_by_package(model: &Model) -> Vec<(String, IrDiagnostic)> {
    let mut pkg_of: BTreeMap<String, String> = BTreeMap::new();
    for top in model.packages.iter().filter(|p| !is_sysml_std_package(p)) {
        walk_pkg(top, &mut |pkg, m| {
            if let PackageMember::PartDef(p) = m {
                pkg_of
                    .entry(p.name.clone())
                    .or_insert_with(|| pkg.name.clone());
            }
        });
    }
    check_software_rules(model)
        .into_iter()
        .map(|d| {
            let owner = d
                .source_hint
                .split([':', '.', ' '])
                .next()
                .unwrap_or_default()
                .to_string();
            let pkg = pkg_of
                .get(&d.element)
                .or_else(|| pkg_of.get(&owner))
                .cloned()
                .unwrap_or_default();
            (pkg, d)
        })
        .collect()
}
