//! Semantic AST / graph comparator for proving lossless SysML v2 round-trip fidelity.
//!
//! Compares two sets of `.sysml` files (original vs. re-emitted) by parsing both
//! through Open-MBEE's `sysmlv2-syntax` parser and extracting normalized sets of:
//! - Packages (`name`, `is_library`)
//! - Imports (`target`, `wildcard`)
//! - Definitions (`kind`, `qualified_name`, `short_name`, `is_abstract`, `specializes`)
//! - Attributes (`owner`, `name_or_redef`, `type_or_subset`, `value_expr`)
//! - Nested parts (`owner`, `name`, `types`, `subsets`, `redefines`)
//! - Ports (`owner`, `name`, `type`, `conjugated`)
//! - `perform action` allocations (`owner`, `name`, `action_type`)
//! - `interface`/`connection` links (`owner`, `type`, `from`, `to`)
//! - `state` transitions (`owner`, `source`, `trigger`, `target`)
//! - `satisfy` / `verify` links (`owner`, `requirement`, `by`)
//! - `require constraint` predicates (`owner`, `expr`)

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;
use sysml_ir::*;

use crate::lift::lift_sysml_units;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticGraph {
    pub packages: BTreeSet<String>,
    pub imports: BTreeSet<String>,
    pub part_defs: BTreeSet<String>,
    pub specializations: BTreeSet<String>,
    pub attributes: BTreeSet<String>,
    pub nested_parts: BTreeSet<String>,
    pub port_defs: BTreeSet<String>,
    pub port_usages: BTreeSet<String>,
    pub interface_defs: BTreeSet<String>,
    pub connections: BTreeSet<String>,
    pub flows: BTreeSet<String>,
    pub bindings: BTreeSet<String>,
    pub item_defs: BTreeSet<String>,
    pub enum_defs: BTreeSet<String>,
    pub action_defs: BTreeSet<String>,
    pub perform_actions: BTreeSet<String>,
    pub state_defs: BTreeSet<String>,
    pub transitions: BTreeSet<String>,
    /// What states and actions do: entry, do, exit and effect actions, steps of action bodies.
    #[serde(default)]
    pub behaviors: BTreeSet<String>,
    pub requirement_defs: BTreeSet<String>,
    pub requirement_usages: BTreeSet<String>,
    pub satisfy_links: BTreeSet<String>,
    pub verify_links: BTreeSet<String>,
    pub constraints: BTreeSet<String>,
    pub refinements: BTreeSet<String>,
    pub calc_defs: BTreeSet<String>,
    pub analysis_defs: BTreeSet<String>,
    pub analysis_usages: BTreeSet<String>,
    pub portions: BTreeSet<String>,
    pub views: BTreeSet<String>,
    #[serde(default)]
    pub allocations: BTreeSet<String>,
    #[serde(default)]
    pub metadata_defs: BTreeSet<String>,
    #[serde(default)]
    pub flow_defs: BTreeSet<String>,
    /// `@SafetyGoal`, `@FMEA` and `@AsilDecomposition` annotations.
    #[serde(default)]
    pub safety: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryDiff {
    pub category: String,
    pub original_count: usize,
    pub reemitted_count: usize,
    pub missing: Vec<String>,
    pub extra: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundTripDiff {
    /// Every extracted fact matches (no missing / extra facts, no parse errors).
    pub fidelity_ok: bool,
    /// `fidelity_ok` AND the original lifted with zero unsupported constructs, i.e. nothing was
    /// dropped on both sides where the fact comparison cannot see it.
    #[serde(default)]
    pub lossless: bool,
    pub original_parse_errors: Vec<String>,
    pub reemitted_parse_errors: Vec<String>,
    pub original_unsupported_count: usize,
    pub total_original_facts: usize,
    pub total_reemitted_facts: usize,
    pub missing_count: usize,
    pub extra_count: usize,
    pub categories: Vec<CategoryDiff>,
}

fn norm_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn norm_simple_ref(s: &str) -> String {
    s.trim().replace('\'', "")
}

/// Extract a canonical `SemanticGraph` from a `sysml_ir::Model`.
pub fn extract_semantic_graph(model: &Model) -> SemanticGraph {
    let mut g = SemanticGraph::default();
    for pkg in &model.packages {
        extract_pkg(pkg, "", &mut g);
    }
    g
}

fn extract_pkg(pkg: &Package, prefix: &str, g: &mut SemanticGraph) {
    let qpkg = if prefix.is_empty() {
        pkg.name.clone()
    } else {
        format!("{prefix}::{}", pkg.name)
    };
    g.packages.insert(format!(
        "{}{qpkg}",
        if pkg.is_library { "library:" } else { "" }
    ));

    for imp in &pkg.imports {
        let wc = match imp.wildcard {
            ImportWildcard::None => "",
            ImportWildcard::Star => "::*",
            ImportWildcard::RecursiveStar => "::**",
        };
        g.imports.insert(format!("{qpkg} -> {}{wc}", imp.target));
    }

    for m in &pkg.members {
        record_member(&qpkg, m, g);
    }
}

fn record_member(qpkg: &str, m: &PackageMember, g: &mut SemanticGraph) {
    match m {
        PackageMember::Package(sub) => extract_pkg(sub, qpkg, g),
        PackageMember::PartDef(p) => record_part_def(qpkg, p, g),
        PackageMember::PartUsage(pu) => {
            record_part_usage(qpkg, "::", pu, g);
        }
        PackageMember::PortDef(p) => {
            let qp = format!("{qpkg}::{}", p.name);
            g.port_defs.insert(qp.clone());
            specializations(&qp, &p.specializes, g);
        }
        PackageMember::InterfaceDef(i) => record_interface_def(qpkg, i, g),
        PackageMember::ItemDef(i) => {
            g.item_defs.insert(format!("{qpkg}::{}", i.name));
        }
        PackageMember::EnumDef(e) => {
            g.enum_defs
                .insert(format!("{qpkg}::{}({})", e.name, e.variants.join(",")));
        }
        PackageMember::ActionDef(a) => record_action_def(qpkg, a, g),
        PackageMember::StateDef(s) => record_state_def(qpkg, s, g),
        PackageMember::RequirementDef(r) => record_requirement_def(qpkg, r, g),
        PackageMember::RequirementUsage(ru) => record_requirement_usage(qpkg, ru, g),
        PackageMember::CalcDef(c) | PackageMember::CalcUsage(c) => record_calc(qpkg, c, g),
        PackageMember::AttributeDef(a) => {
            let qa = format!("{qpkg}::{}", a.name);
            g.item_defs.insert(format!("attribute def {qa}"));
            attributes(&qa, &a.attributes, g);
        }
        PackageMember::AttributeUsage(a) => {
            record_attr(qpkg, a, g);
        }
        PackageMember::AnalysisDef(a) => {
            let qa = format!("{qpkg}::{}", a.name);
            g.analysis_defs.insert(qa.clone());
            constraints(&qa, &a.assert_constraints, g);
        }
        PackageMember::AnalysisUsage(a) => {
            let qa = format!("{qpkg}::{}", a.name);
            g.analysis_usages
                .insert(format!("{qa} : {}", a.type_name.as_deref().unwrap_or("")));
            constraints(&qa, &a.assert_constraints, g);
        }
        PackageMember::ViewUsage(v) => {
            g.views.insert(format!("{qpkg}::{}", v.name));
        }
        PackageMember::FlowDef(f) => record_flow_def(qpkg, f, g),
        PackageMember::FlowUsage(f) => record_flow(qpkg, f, g),
        PackageMember::Allocation(a) => record_allocation(qpkg, a, g),
        PackageMember::MetadataDef(m) => record_metadata_def(qpkg, m, g),
        PackageMember::Satisfy(sat) => {
            satisfies(qpkg, std::slice::from_ref(sat), g);
        }
        // Compared field by field only, see `fields`.
        PackageMember::ConnectionDef(_) | PackageMember::VerificationDef(_) => {}
    }
}

fn record_part_def(qpkg: &str, p: &PartDef, g: &mut SemanticGraph) {
    let qp = format!("{qpkg}::{}", p.name);
    g.part_defs.insert(format!(
        "{}{qp}",
        if p.is_abstract { "abstract:" } else { "" }
    ));
    specializations(&qp, &p.specializes, g);
    attributes(&qp, &p.attributes, g);
    for sub in &p.parts {
        record_part_usage(&qp, ".", sub, g);
    }
    for port in &p.ports {
        record_port(&qp, port, g);
    }
    g.safety
        .extend(p.fmea.iter().map(|f| format!("{qp} {f:?}")));
    let split = p.asil_decompositions.iter();
    g.safety.extend(split.map(|d| format!("{qp} {d:?}")));
    for alloc in &p.allocations {
        record_allocation(&qp, alloc, g);
    }
    for perf in &p.performs {
        let pname = perf.name.as_deref().unwrap_or("_");
        let pty = perf
            .action_type
            .as_deref()
            .or(perf.references.as_deref())
            .unwrap_or("_");
        let detail = perform_detail(perf);
        g.perform_actions
            .insert(format!("{qp}.{pname} : {pty}{detail}"));
    }
    for conn in &p.connections {
        record_connection(&qp, conn, g);
    }
    for ad in &p.attribute_defs {
        let qad = format!("{qp}::{}", ad.name);
        attributes(&qad, &ad.attributes, g);
    }
    for ed in &p.enum_defs {
        g.enum_defs
            .insert(format!("{qp}::{}({})", ed.name, ed.variants.join(",")));
    }
    for fl in &p.flows {
        record_flow(&qp, fl, g);
    }
    bindings(&qp, &p.bindings, g);
    satisfies(&qp, &p.satisfies, g);
    for ver in &p.verifies {
        g.verify_links
            .insert(format!("{qp} verify {}", norm_simple_ref(&ver.requirement)));
    }
    for st in &p.exhibit_states {
        record_state(&format!("{qp}.{}", st.name), st, g);
    }
    refinements(&qp, &p.refinements, g);
}

fn record_interface_def(qpkg: &str, i: &InterfaceDef, g: &mut SemanticGraph) {
    let qi = format!("{qpkg}::{}", i.name);
    let ends = i
        .ends
        .iter()
        .map(|e| {
            format!(
                "{}:{}{}",
                e.name,
                if e.conjugated { "~" } else { "" },
                e.type_name
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    g.interface_defs.insert(format!("{qi}({ends})"));
}

fn record_action_def(qpkg: &str, a: &ActionDef, g: &mut SemanticGraph) {
    let qa = format!("{qpkg}::{}", a.name);
    g.action_defs.insert(format!(
        "{}{qa}",
        if a.is_abstract { "abstract:" } else { "" }
    ));
    specializations(&qa, &a.specializes, g);
    for step in &a.steps {
        g.behaviors.insert(format!("{qa} {step:?}"));
    }
    for sub in &a.subactions {
        g.behaviors.insert(format!("{qa} {sub:?}"));
    }
    for (i, step) in a.body.iter().enumerate() {
        let step = format!("{qa} step {i}: {step:?}");
        g.behaviors.insert(norm_numbers(&step));
    }
    refinements(&qa, &a.refinements, g);
}

fn record_state_def(qpkg: &str, s: &StateDef, g: &mut SemanticGraph) {
    let qs = format!("{qpkg}::{}", s.name);
    g.state_defs.insert(qs.clone());
    specializations(&qs, &s.specializes, g);
    let usage = StateUsage {
        name: s.name.clone(),
        initial_state: s.initial_state.clone(),
        is_parallel: s.is_parallel,
        entry_action: s.entry_action.clone(),
        do_action: s.do_action.clone(),
        exit_action: s.exit_action.clone(),
        states: s.states.clone(),
        transitions: s.transitions.clone(),
        ..StateUsage::default()
    };
    record_state(&qs, &usage, g);
}

fn record_requirement_def(qpkg: &str, r: &RequirementDef, g: &mut SemanticGraph) {
    let qr = format!("{qpkg}::{}", r.name);
    let short = r.short_name.as_deref().unwrap_or("");
    g.requirement_defs.insert(format!("{qr}<{short}>"));
    g.safety
        .extend(r.safety_goal.iter().map(|s| format!("{qr} {s:?}")));
    attributes(&qr, &r.attributes, g);
    constraints(&qr, &r.require_constraints, g);
    refinements(&qr, &r.refinements, g);
}

fn record_requirement_usage(qpkg: &str, ru: &RequirementUsage, g: &mut SemanticGraph) {
    let qr = format!("{qpkg}::{}", ru.name);
    g.requirement_usages.insert(format!(
        "{qr} : {}",
        ru.type_name
            .as_deref()
            .map(norm_simple_ref)
            .unwrap_or_default()
    ));
    attributes(&qr, &ru.attributes, g);
    for n in &ru.nested_requirements {
        g.requirement_usages.insert(format!(
            "{qr}.{} : {}",
            norm_simple_ref(&n.name),
            n.type_name.as_deref().unwrap_or("")
        ));
    }
    satisfies(&qr, &ru.satisfies, g);
}

fn record_flow_def(qpkg: &str, f: &FlowDef, g: &mut SemanticGraph) {
    let qf = format!("{qpkg}::{}", f.name);
    g.flow_defs.insert(format!(
        "{}{qf}",
        if f.is_abstract { "abstract:" } else { "" }
    ));
    specializations(&qf, &f.specializes, g);
    attributes(&qf, &f.attributes, g);
}

fn record_metadata_def(qpkg: &str, m: &MetadataDef, g: &mut SemanticGraph) {
    let qm = format!("{qpkg}::{}", m.name);
    g.metadata_defs.insert(format!(
        "{qm}<{}> :> {} base={}",
        m.short_name.as_deref().unwrap_or(""),
        m.specializes
            .iter()
            .map(|s| norm_simple_ref(s))
            .collect::<Vec<_>>()
            .join(","),
        m.base_type.as_deref().map(norm_ws).unwrap_or_default()
    ));
    attributes(&qm, &m.attributes, g);
}

fn record_calc(qpkg: &str, c: &CalcDef, g: &mut SemanticGraph) {
    let qc = format!("{qpkg}::{}", c.name);
    let pnames = c
        .params
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(",");
    g.calc_defs
        .insert(format!("{qc}({pnames}) = {}", norm_ws(&c.result_expr)));
    if let Some(feature) = &c.rate_of {
        g.calc_defs.insert(format!("{qc} is the rate of {feature}"));
    }
}

fn specializations(owner: &str, bases: &[String], g: &mut SemanticGraph) {
    let facts = bases
        .iter()
        .map(|b| format!("{owner} :> {}", norm_simple_ref(b)));
    g.specializations.extend(facts);
}

fn attributes(owner: &str, attributes: &[AttributeUsage], g: &mut SemanticGraph) {
    for a in attributes {
        record_attr(owner, a, g);
    }
}

fn satisfies(owner: &str, links: &[SatisfyStmt], g: &mut SemanticGraph) {
    g.satisfy_links.extend(links.iter().map(|sat| {
        format!(
            "{owner} satisfy {} by {}",
            norm_simple_ref(&sat.requirement),
            sat.by.as_deref().map(norm_simple_ref).unwrap_or_default()
        )
    }));
}

fn refinements(owner: &str, links: &[RefinementDependency], g: &mut SemanticGraph) {
    g.refinements.extend(links.iter().map(|rf| {
        let (client, supplier) = (norm_simple_ref(&rf.client), norm_simple_ref(&rf.supplier));
        format!("{owner}: {client} -> {supplier}")
    }));
}

fn bindings(owner: &str, links: &[BindingUsage], g: &mut SemanticGraph) {
    g.bindings.extend(links.iter().map(|b| {
        let (lhs, rhs) = (norm_simple_ref(&b.lhs), norm_simple_ref(&b.rhs));
        format!("{owner}: {lhs} = {rhs}")
    }));
}

fn constraints(owner: &str, texts: &[String], g: &mut SemanticGraph) {
    let facts = texts.iter().map(|c| format!("{owner}: {}", norm_ws(c)));
    g.constraints.extend(facts);
}

/// Record a (possibly nested) part / ref usage and everything it owns.
fn record_part_usage(owner: &str, sep: &str, pu: &PartUsage, g: &mut SemanticGraph) {
    let pname = pu
        .name
        .clone()
        .or_else(|| {
            pu.redefines
                .first()
                .map(|r| format!(":>>{}", norm_simple_ref(r)))
        })
        .unwrap_or_else(|| "_".to_string());
    let qp = format!("{owner}{sep}{pname}");
    let kind = if pu.is_ref {
        if pu.is_bare_ref {
            "ref "
        } else {
            "ref part "
        }
    } else {
        ""
    };
    let value = pu
        .default_value
        .as_deref()
        .map(|v| {
            format!(
                " {} {}",
                if pu.value_is_bound { "=" } else { "default" },
                norm_ws(v)
            )
        })
        .unwrap_or_default();
    g.nested_parts.insert(format!(
        "{kind}{qp} : {}{}{value}",
        pu.type_names.join(","),
        pu.multiplicity
            .as_ref()
            .map(|m| m.render())
            .unwrap_or_default()
    ));
    specializations(&qp, &pu.subsets, g);
    attributes(&qp, &pu.attributes, g);
    for sub in &pu.nested_parts {
        record_part_usage(&qp, ".", sub, g);
    }
    for port in &pu.ports {
        record_port(&qp, port, g);
    }
    for conn in &pu.connections {
        record_connection(&qp, conn, g);
    }
    for fl in &pu.flows {
        record_flow(&qp, fl, g);
    }
    bindings(&qp, &pu.bindings, g);
    for req in &pu.requirements {
        let qr = format!("{qp}.{}", norm_simple_ref(&req.name));
        g.requirement_usages
            .insert(format!("{qr} : {}", req.type_name.as_deref().unwrap_or("")));
        attributes(&qr, &req.attributes, g);
    }
    for po in &pu.portions {
        record_portion(&qp, po, g);
    }
    for alloc in &pu.allocations {
        record_allocation(&qp, alloc, g);
    }
    satisfies(&qp, &pu.satisfies, g);
}

fn record_port(owner: &str, port: &PortUsage, g: &mut SemanticGraph) {
    let conj = if port.conjugated { "~" } else { "" };
    let qp = format!("{owner}.{}", port.name);
    g.port_usages
        .insert(format!("{qp} : {conj}{}", port.type_name));
    for r in &port.redefines {
        g.port_usages
            .insert(format!("{qp} :>> {}", norm_simple_ref(r)));
    }
    if let Some(m) = &port.multiplicity {
        g.port_usages.insert(format!("{qp} {}", m.render()));
    }
    for sub in &port.subsets {
        g.port_usages
            .insert(format!("{qp} :> {}", norm_simple_ref(sub)));
    }
    attributes(&qp, &port.attributes, g);
}

fn record_connection(owner: &str, conn: &ConnectionUsage, g: &mut SemanticGraph) {
    if let (Some(from), Some(to)) = (&conn.from, &conn.to) {
        let ty = conn.type_name.as_deref().unwrap_or("_");
        g.connections.insert(format!(
            "{owner} [{ty}] {} -> {}",
            norm_simple_ref(from),
            norm_simple_ref(to)
        ));
    }
    if !conn.attributes.is_empty() {
        let cname = conn
            .name
            .clone()
            .or_else(|| {
                conn.from
                    .as_ref()
                    .zip(conn.to.as_ref())
                    .map(|(f, t)| format!("{}->{}", norm_simple_ref(f), norm_simple_ref(t)))
            })
            .unwrap_or_else(|| "_".to_string());
        let qc = format!("{owner}.{cname}");
        attributes(&qc, &conn.attributes, g);
    }
}

fn record_flow(owner: &str, fl: &FlowUsage, g: &mut SemanticGraph) {
    let item = fl.item_type.as_deref().unwrap_or("_");
    let name = fl.name.as_deref().unwrap_or("_");
    let meta = fl
        .metadata
        .iter()
        .map(|m| format!("#{}", norm_simple_ref(m)))
        .collect::<Vec<_>>()
        .join(" ");
    let ends = match (&fl.from, &fl.to) {
        (Some(f), Some(t)) => format!(" {} -> {}", norm_simple_ref(f), norm_simple_ref(t)),
        _ => String::new(),
    };
    g.flows.insert(format!(
        "{owner} {}{meta} {name} : {}{} [{item}]{ends}",
        if fl.is_abstract { "abstract " } else { "" },
        fl.type_name
            .as_deref()
            .map(norm_simple_ref)
            .unwrap_or_default(),
        fl.multiplicity
            .as_ref()
            .map(|m| m.render())
            .unwrap_or_default()
    ));
    let qf = format!("{owner}.{name}");
    attributes(&qf, &fl.attributes, g);
}

/// The arguments and steps of a performed action.
fn perform_detail(p: &sysml_ir::PerformAction) -> String {
    p.detail
        .as_ref()
        .map(|d| format!(" {d:?}"))
        .unwrap_or_default()
}

fn record_allocation(owner: &str, a: &AllocationUsage, g: &mut SemanticGraph) {
    g.allocations.insert(format!(
        "{owner}: {}allocate {} to {}",
        a.name
            .as_deref()
            .map(|n| format!("{n} "))
            .unwrap_or_default(),
        norm_simple_ref(&a.from),
        norm_simple_ref(&a.to)
    ));
}

fn record_portion(owner: &str, p: &PortionUsage, g: &mut SemanticGraph) {
    let kind = match p.kind {
        PortionKind::Timeslice => "timeslice",
        PortionKind::Snapshot => "snapshot",
    };
    let qp = format!("{owner}.{}", norm_simple_ref(&p.name));
    g.portions.insert(format!("{kind}:{qp}"));
    constraints(&qp, &p.assert_constraints, g);
    attributes(&qp, &p.attributes, g);
    for sub in &p.parts {
        let sname = sub
            .name
            .as_deref()
            .or_else(|| sub.redefines.first().map(|s| s.as_str()))
            .unwrap_or("_");
        let qs = format!("{qp}.{}", norm_simple_ref(sname));
        attributes(&qs, &sub.attributes, g);
        for perf in &sub.performs {
            g.perform_actions.insert(format!(
                "{qs} perform {}{}",
                perf.references
                    .as_deref()
                    .or(perf.name.as_deref())
                    .map(norm_simple_ref)
                    .unwrap_or_default(),
                perform_detail(perf)
            ));
        }
    }
    for child in &p.portions {
        record_portion(&qp, child, g);
    }
}

fn record_attr(owner: &str, a: &AttributeUsage, g: &mut SemanticGraph) {
    let key = a
        .name
        .as_deref()
        .map(norm_simple_ref)
        .or_else(|| {
            a.redefines
                .first()
                .map(|r| format!(":>>{}", norm_simple_ref(r)))
        })
        .or_else(|| {
            a.subsets
                .first()
                .map(|s| format!(":>{}", norm_simple_ref(s)))
        })
        .unwrap_or_else(|| "_".to_string());
    let val = match (&a.value, &a.unit) {
        (Some(v), Some(u)) => format!("={} [{}]", norm_ws(v), norm_simple_ref(u)),
        (Some(v), None) => format!("={}", norm_ws(v)),
        _ => String::new(),
    };
    let qa = format!("{owner}.{key}");
    g.attributes.insert(format!("{qa}{val}"));
    for sub in &a.nested_attributes {
        record_attr(&qa, sub, g);
    }
}

/// Every field of every member, whether the categories above name it or not: `path = value`, by
/// name where there is one, so that order between members does not count.
fn fields(model: &Model) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let auto = [
        TBD_METADATA_PACKAGE,
        CUSTOM_UNIT_METADATA_PACKAGE,
        BUDGET_METADATA_PACKAGE,
    ];
    for pkg in &model.packages {
        if !auto.contains(&pkg.name.as_str()) {
            let members = serde_json::to_value(&pkg.members).unwrap_or_default();
            walk(&pkg.name, &members, &mut out);
        }
    }
    out
}

fn walk(path: &str, value: &Value, out: &mut BTreeSet<String>) {
    match value {
        // The mark the Rust writer puts on a unit it does not know, so that it compiles.
        Value::Object(map) if map.get("kind") == Some(&"custom_unit".into()) => {}
        Value::Object(map) => {
            let payload = map.get("trigger_payload_name").and_then(Value::as_str);
            for (key, v) in map.iter().filter(|(k, _)| *k != "trigger_payload_name") {
                let v = rename(v, payload);
                walk(&format!("{path}.{key}"), &v, out);
            }
        }
        Value::Array(list) => {
            for (i, v) in list.iter().enumerate() {
                let key = name_of(v).map_or(i.to_string(), str::to_string);
                walk(&format!("{path}[{key}]"), v, out);
            }
        }
        Value::Null | Value::Bool(false) => {}
        Value::String(text) => {
            out.insert(format!("{path} = {}", norm_numbers(&norm_ws(text))));
        }
        other => {
            out.insert(format!("{path} = {other}"));
        }
    }
}

/// The same with `payload` for the name a transition gives what it accepts, see [`norm_payload`].
fn rename<'a>(value: &'a Value, payload: Option<&str>) -> Cow<'a, Value> {
    let Some(name) = payload else {
        return Cow::Borrowed(value);
    };
    let each = |v: &Value| rename(v, payload).into_owned();
    Cow::Owned(match value {
        Value::String(text) => map_words(text, |w| if w == name { "payload" } else { w }).into(),
        Value::Array(list) => list.iter().map(each).collect(),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| (k.clone(), each(v))).collect())
        }
        other => other.clone(),
    })
}

/// The name of a member (`{"PartDef": {"name": ...}}`) or of what it owns.
fn name_of(value: &Value) -> Option<&str> {
    let object = value.as_object()?;
    let own = object.get("name");
    let inner = || object.values().next()?.get("name");
    own.or_else(inner)?.as_str()
}

fn diff_set(name: &str, orig: &BTreeSet<String>, reemit: &BTreeSet<String>) -> CategoryDiff {
    let missing: Vec<String> = orig.difference(reemit).cloned().collect();
    let extra: Vec<String> = reemit.difference(orig).cloned().collect();
    CategoryDiff {
        category: name.to_string(),
        original_count: orig.len(),
        reemitted_count: reemit.len(),
        missing,
        extra,
    }
}

fn diff_imports(orig: &BTreeSet<String>, reemit: &BTreeSet<String>) -> CategoryDiff {
    let missing: Vec<String> = orig.difference(reemit).cloned().collect();
    let extra: Vec<String> = reemit
        .difference(orig)
        .filter(|imp| {
            !imp.ends_with(" -> ScalarValues::*")
                && !imp.ends_with(" -> SI::*")
                && !imp.ends_with(" -> ModelingMetadata::*")
        })
        .cloned()
        .collect();
    CategoryDiff {
        category: "imports".to_string(),
        original_count: orig.len(),
        reemitted_count: reemit.len(),
        missing,
        extra,
    }
}

/// Compare original `.sysml` units against re-emitted `.sysml` units for semantic round-trip fidelity.
pub fn compare_sysml_roundtrip(
    original_units: &[(String, String)],
    reemitted_units: &[(String, String)],
) -> RoundTripDiff {
    let orig_lift = lift_sysml_units(original_units);
    let reemit_lift = lift_sysml_units(reemitted_units);

    let og = extract_semantic_graph(&orig_lift.model);
    let rg = extract_semantic_graph(&reemit_lift.model);

    let categories = vec![
        diff_set("packages", &og.packages, &rg.packages),
        diff_imports(&og.imports, &rg.imports),
        diff_set("part_defs", &og.part_defs, &rg.part_defs),
        diff_set("specializations", &og.specializations, &rg.specializations),
        diff_set("attributes", &og.attributes, &rg.attributes),
        diff_set("nested_parts", &og.nested_parts, &rg.nested_parts),
        diff_set("port_defs", &og.port_defs, &rg.port_defs),
        diff_set("port_usages", &og.port_usages, &rg.port_usages),
        diff_set("interface_defs", &og.interface_defs, &rg.interface_defs),
        diff_set("connections", &og.connections, &rg.connections),
        diff_set("flows", &og.flows, &rg.flows),
        diff_set("bindings", &og.bindings, &rg.bindings),
        diff_set("item_defs", &og.item_defs, &rg.item_defs),
        diff_set("enum_defs", &og.enum_defs, &rg.enum_defs),
        diff_set("action_defs", &og.action_defs, &rg.action_defs),
        diff_set("perform_actions", &og.perform_actions, &rg.perform_actions),
        diff_set("state_defs", &og.state_defs, &rg.state_defs),
        diff_set("transitions", &og.transitions, &rg.transitions),
        diff_set("behaviors", &og.behaviors, &rg.behaviors),
        diff_set(
            "requirement_defs",
            &og.requirement_defs,
            &rg.requirement_defs,
        ),
        diff_set(
            "requirement_usages",
            &og.requirement_usages,
            &rg.requirement_usages,
        ),
        diff_set("satisfy_links", &og.satisfy_links, &rg.satisfy_links),
        diff_set("verify_links", &og.verify_links, &rg.verify_links),
        diff_set("constraints", &og.constraints, &rg.constraints),
        diff_set("refinements", &og.refinements, &rg.refinements),
        diff_set("calc_defs", &og.calc_defs, &rg.calc_defs),
        diff_set("analysis_defs", &og.analysis_defs, &rg.analysis_defs),
        diff_set("analysis_usages", &og.analysis_usages, &rg.analysis_usages),
        diff_set("portions", &og.portions, &rg.portions),
        diff_set("views", &og.views, &rg.views),
        diff_set("allocations", &og.allocations, &rg.allocations),
        diff_set("metadata_defs", &og.metadata_defs, &rg.metadata_defs),
        diff_set("flow_defs", &og.flow_defs, &rg.flow_defs),
        diff_set("safety", &og.safety, &rg.safety),
        diff_set(
            "fields",
            &fields(&orig_lift.model),
            &fields(&reemit_lift.model),
        ),
    ];

    let total_original_facts: usize = categories.iter().map(|c| c.original_count).sum();
    let total_reemitted_facts: usize = categories.iter().map(|c| c.reemitted_count).sum();
    let missing_count: usize = categories.iter().map(|c| c.missing.len()).sum();
    let extra_count: usize = categories.iter().map(|c| c.extra.len()).sum();

    let fidelity_ok = orig_lift.parse_errors.is_empty()
        && reemit_lift.parse_errors.is_empty()
        && missing_count == 0
        && extra_count == 0;
    // A construct the lifter could not carry is lost on BOTH sides of this comparison, so the
    // fact sets alone cannot see it: `lossless` additionally requires zero unsupported constructs.
    let lossless = fidelity_ok && orig_lift.unsupported.is_empty();

    RoundTripDiff {
        fidelity_ok,
        lossless,
        original_parse_errors: orig_lift.parse_errors,
        reemitted_parse_errors: reemit_lift.parse_errors,
        original_unsupported_count: orig_lift.unsupported.len(),
        total_original_facts,
        total_reemitted_facts,
        missing_count,
        extra_count,
        categories,
    }
}

/// The states and transitions below `path`, and what they do.
fn record_state(path: &str, st: &StateUsage, g: &mut SemanticGraph) {
    if let Some(i) = &st.initial_state {
        g.behaviors.insert(format!("{path} starts in {i}"));
    }
    if st.is_parallel {
        g.behaviors.insert(format!("{path} is parallel"));
    }
    for (what, action) in [
        ("entry", &st.entry_action),
        ("do", &st.do_action),
        ("exit", &st.exit_action),
    ] {
        if let Some(a) = action {
            g.behaviors
                .insert(norm_numbers(&format!("{path} {what} {a:?}")));
        }
    }
    for tr in &st.transitions {
        let trigger = tr.trigger_text().unwrap_or_default();
        let step = format!("{path}: {} -[{trigger}]-> {}", tr.source, tr.target);
        let step = norm_numbers(&step);
        if tr.effect.is_some() || tr.effect_action.is_some() {
            let effect = format!("{:?}", (&tr.effect, &tr.effect_action));
            let effect = norm_numbers(&norm_payload(tr, &effect));
            g.behaviors.insert(format!("{step} does {effect}"));
        }
        if let Some(guard) = &tr.guard {
            let guard = norm_numbers(&norm_payload(tr, guard));
            g.behaviors.insert(format!("{step} if {guard}"));
        }
        g.transitions.insert(step);
    }
    for sub in &st.states {
        g.behaviors.insert(format!("{path} has state {}", sub.name));
        record_state(&format!("{path}.{}", sub.name), sub, g);
    }
}

/// `door.angle` -> `payload.angle` for `accept door : DoorOpened`: the name says nothing.
fn norm_payload(tr: &Transition, text: &str) -> String {
    match tr.trigger_payload_name.as_deref() {
        None | Some("payload") => text.to_string(),
        Some(name) => map_words(text, |w| if w == name { "payload" } else { w }),
    }
}

/// `2.0` and `2` are the same number.
fn norm_numbers(text: &str) -> String {
    map_words(text, |w| {
        let whole = w.strip_suffix(".0").unwrap_or(w);
        let is_number = !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit());
        if is_number {
            whole
        } else {
            w
        }
    })
}

/// Apply `f` to every name and every number in `text`. The first name of a path is its own word.
fn map_words(text: &str, f: impl Fn(&str) -> &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let mut end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
        if end == 0 {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let fraction = rest[end..].strip_prefix('.').map_or(0, |r| {
            r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len())
        });
        if c.is_ascii_digit() && fraction > 0 {
            end += 1 + fraction;
        }
        let member = out.ends_with(['.', ':']);
        out.push_str(if member {
            &rest[..end]
        } else {
            f(&rest[..end])
        });
        rest = &rest[end..];
    }
    out
}
