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

use sysml_ir::{Model, Package, PackageMember, PartDef, RequirementDef, StateDef, StateUsage};

use crate::emit_cli::is_sysml_std_package;
use crate::ir_validate::{IrDiagnostic, IrSeverity};
use crate::roles::{base_scale, AttrValue, EffectiveAttr, RoleIndex};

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
    severity: IrSeverity,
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
    let mut diags = Vec::new();

    // E003: per-task timing sanity (concrete task definitions, effective values in s).
    for d in defs
        .iter()
        .filter(|d| !d.is_abstract && ctx.facts(d).is(TASK))
    {
        let t = ctx.timing(d, &[]);
        let elem = d.name.clone();
        if let (Some(w), Some(dl)) = (t.wcet, t.deadline) {
            if w > dl {
                diags.push(diag(
                    "E003",
                    IrSeverity::Error,
                    elem.clone(),
                    format!("{elem} (wcet={w} s, deadline={dl} s)"),
                    format!("task `{elem}` has wcet ({w} s) > deadline ({dl} s)"),
                    format!("reduce `wcet` to <= {dl} s or relax `deadline` on `{elem}`"),
                ));
            }
        }
        if let (Some(dl), Some(p)) = (t.deadline, t.period) {
            if dl > p {
                diags.push(diag(
                    "E003",
                    IrSeverity::Error,
                    elem.clone(),
                    format!("{elem} (deadline={dl} s, period={p} s)"),
                    format!("task `{elem}` has deadline ({dl} s) > period ({p} s)"),
                    format!("set `deadline` <= {p} s or increase `period` on `{elem}`"),
                ));
            }
        }
        if let (Some(w), Some(p)) = (t.wcet, t.period) {
            if p <= 0.0 || w < 0.0 {
                diags.push(diag(
                    "E003",
                    IrSeverity::Error,
                    elem.clone(),
                    format!("{elem} (wcet={w} s, period={p} s)"),
                    format!(
                        "task `{elem}` has non-positive period ({p} s) or negative wcet ({w} s)"
                    ),
                    format!("set a positive `period` and a non-negative `wcet` on `{elem}`"),
                ));
            } else if t.deadline.is_none() && w > p {
                diags.push(diag(
                    "E003",
                    IrSeverity::Error,
                    elem.clone(),
                    format!("{elem} (wcet={w} s, period={p} s)"),
                    format!("task `{elem}` has wcet ({w} s) > period ({p} s)"),
                    format!("reduce `wcet` to <= {p} s or increase `period` on `{elem}`"),
                ));
            }
        }
    }

    // Allocations: node utilization (E003) and allocated partitions (W001).
    let mut allocated: BTreeSet<String> = BTreeSet::new();
    for owner in &defs {
        let mut node_util: BTreeMap<String, (f64, &PartDef)> = BTreeMap::new();
        for a in &owner.allocations {
            let to: Vec<&str> = a.to.split('.').collect();
            let from: Vec<&str> = a.from.split('.').collect();
            let Some(to_chain) = ctx.resolve_path(owner, &to) else {
                continue;
            };
            let Some((node, _)) = to_chain.last() else {
                continue;
            };
            if !ctx.facts(node).is(NODE) {
                continue;
            }
            let Some(from_chain) = ctx.resolve_path(owner, &from) else {
                continue;
            };
            for (ty, _) in &from_chain {
                if ctx.facts(ty).partition() {
                    allocated.insert(ty.name.clone());
                }
            }
            let Some((src, overlays)) = from_chain.last() else {
                continue;
            };
            let u = ctx.utilization(src, overlays, 0);
            node_util.entry(a.to.clone()).or_insert((0.0, node)).0 += u;
        }
        for (path, (used, node)) in node_util {
            let t = ctx.timing(node, &[]);
            let Some(max_u) = t.max_utilization else {
                continue;
            };
            let cores = t.cores.unwrap_or(1.0);
            let cap = max_u * cores;
            if used > cap + 1e-9 {
                diags.push(diag("E003", IrSeverity::Error, node.name.clone(),
                    format!("{}.{path} : {} (used={used:.3}, limit={cap:.3} across {cores} core(s))", owner.name, node.name),
                    format!(
                        "compute node `{}` utilization {:.1}% exceeds limit {:.1}% ({cores} core(s) x {:.0}%)",
                        node.name, used * 100.0, cap * 100.0, max_u * 100.0
                    ),
                    format!("offload a task from `{}`, reduce task `wcet`, or add cores", node.name)));
            }
        }
    }

    // E004: untrusted (AI / QM) partition feeding an unprotected ASIL C/D partition.
    for owner in &defs {
        let mut nodes: BTreeMap<String, SwFacts> = BTreeMap::new();
        let mut edges: Vec<(String, String, String)> = Vec::new();
        for c in &owner.connections {
            let (Some(from), Some(to)) = (c.from.as_deref(), c.to.as_deref()) else {
                continue;
            };
            let ends: Vec<Option<(String, SwFacts, bool)>> = [from, to]
                .iter()
                .map(|ep| {
                    let segs: Vec<&str> = ep.split('.').collect();
                    if segs.len() < 2 {
                        return None;
                    }
                    let (node_path, port) = segs.split_at(segs.len() - 1);
                    let chain = ctx.resolve_path(owner, node_path)?;
                    let (ty, _) = chain.last()?;
                    let conj = ctx
                        .idx
                        .lineage(ty)
                        .iter()
                        .flat_map(|d| d.ports.iter())
                        .find(|p| {
                            p.name == port[0] || p.redefines.iter().any(|r| last_bare(r) == port[0])
                        })
                        .map(|p| p.conjugated)
                        .unwrap_or(false);
                    Some((node_path.join("."), ctx.facts(ty).clone(), conj))
                })
                .collect();
            let (Some((a, fa, ca)), Some((b, fb, cb))) = (ends[0].clone(), ends[1].clone()) else {
                continue;
            };
            let name = c.name.clone().unwrap_or_else(|| format!("{from} -> {to}"));
            nodes.insert(a.clone(), fa);
            nodes.insert(b.clone(), fb);
            if ca && !cb {
                edges.push((b, a, name));
            } else {
                edges.push((a, b, name));
            }
        }
        let mut adj: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for (f, t, n) in &edges {
            adj.entry(f.as_str())
                .or_default()
                .push((t.as_str(), n.as_str()));
        }
        for (src, sf) in &nodes {
            let untrusted = sf.partition() && !sf.is(GUARDRAIL) && (sf.is(AI) || sf.asil == 0);
            if !untrusted {
                continue;
            }
            // Walk forward through non-partition parts (buses, nodes) until partitions.
            let mut stack: Vec<(String, String)> = adj
                .get(src.as_str())
                .into_iter()
                .flatten()
                .map(|(t, n)| (t.to_string(), n.to_string()))
                .collect();
            let mut seen: BTreeSet<String> = BTreeSet::from([src.clone()]);
            while let Some((cur, first_conn)) = stack.pop() {
                if !seen.insert(cur.clone()) {
                    continue;
                }
                let cf = &nodes[&cur];
                if cf.partition() {
                    if cf.asil >= 3 && !cf.is(GUARDRAIL) && !cf.fallback {
                        diags.push(diag("E004", IrSeverity::Error, first_conn.clone(),
                            format!("{}: {src} -> {cur}", owner.name),
                            format!(
                                "high-integrity partition `{}` ({}) consumes data from `{}` ({}{}) without a safety guardrail partition in between or a fallback state",
                                cf.name,
                                asil_label(cf.asil),
                                sf.name,
                                if sf.asil == 0 { "QM" } else { asil_label(sf.asil) },
                                if sf.is(AI) { ", AI component" } else { "" }
                            ),
                            format!(
                                "route `{first_conn}` through a partition specializing `SafetyGuardrail` (`safety_guardrail(true)` on a builder model), or give `{cur}` a fallback: exhibit a state machine with the satisfied safety goal's `safe_state`"
                            )));
                    }
                    continue;
                }
                for (t, _) in adj.get(cur.as_str()).into_iter().flatten() {
                    stack.push((t.to_string(), first_conn.clone()));
                }
            }
        }
    }

    // W001: safety-relevant partition not allocated (neither it nor a specialization).
    let covered_names: BTreeSet<String> = allocated
        .iter()
        .filter_map(|n| ctx.idx.get(n))
        .flat_map(|a| ctx.idx.lineage(a).into_iter().map(|l| l.name.clone()))
        .collect();
    for d in defs.iter().filter(|d| !d.is_abstract) {
        let f = ctx.facts(d);
        if !f.partition() || f.asil == 0 {
            continue;
        }
        let covered = covered_names.contains(&d.name);
        if !covered {
            let label = asil_label(f.asil);
            diags.push(diag("W001", IrSeverity::Warning, d.name.clone(),
                format!("{} ({label})", d.name),
                format!("safety-critical partition `{}` ({label}) is not allocated to any ComputeNode yet", d.name),
                format!("add `#[sysml::allocate(from = <{} usage>, to = <ComputeNode usage>)]` (builder: `SwAllocation`) when the hardware mapping is decided", d.name)));
        }
    }

    diags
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
