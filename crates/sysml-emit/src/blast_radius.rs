//! Requirement change-impact ("blast radius") analysis (`rsysdsl blast-radius --req <ID>`).
//!
//! Traverses direct traceability links (satisfy, design/budget bindings, upstream/downstream
//! refinements, verification cases, allocated `perform action`s) and 1-hop architectural,
//! allocation, state-machine, ISO 26262 safety, and product-line impacts across a `sysml_ir::Model`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;
use sysml_ir::names::{last, last_bare, written};
use sysml_ir::{
    AllocationUsage, BudgetRole, Model, Package, PackageMember, PartDef, PartUsage, PlRole,
    RequirementDef, RequirementUsage, SatisfyStmt, StateDef, VerificationDef,
};

use crate::product_line::PlIndex;
use crate::roles::{AttrValue, RoleIndex};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BoundTarget {
    pub part: String,
    pub req_attr: String,
    pub design_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BudgetBinding {
    pub part: String,
    pub req_attr: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConnectedNeighbor {
    pub via_assembly: String,
    pub connection: String,
    pub from_part: String,
    pub to_part: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlastRadiusReport {
    pub model: String,
    pub query: String,
    pub found: bool,
    /// Populated when `query` matched 2+ requirements across packages (`found` is `false`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_matches: Vec<String>,
    pub req_id: Option<String>,
    pub req_name: Option<String>,
    pub package: Option<String>,
    /// `true` when at least one `bind(...)` design binding or `verify` link connects this
    /// requirement to the design or test suite; `false` indicates a "paper satisfy" / 0 design blast radius.
    pub design_coupled: bool,
    pub total_impacted_elements: usize,
    // Direct
    pub satisfied_by: Vec<String>,
    pub bound_attributes: Vec<BoundTarget>,
    pub budget_bindings: Vec<BudgetBinding>,
    /// Sub-parts/attributes under bound `budget(role)` assemblies that contribute to that role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub budget_contributors: Vec<String>,
    pub refines_upstream: Vec<String>,
    pub refined_by_downstream: Vec<String>,
    pub verified_by: Vec<String>,
    pub allocated_actions: Vec<String>,
    // 1-hop architectural & safety impact
    pub connected_neighbors: Vec<ConnectedNeighbor>,
    pub allocated_peers: Vec<String>,
    pub affected_states: Vec<String>,
    pub affected_safety: Vec<String>,
    pub affected_products: Vec<String>,
    /// `Logic: ...` statements declared via `#[sysml::require_logic("...")]` on this requirement
    /// (and its transitive downstream refinements).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logic_statements: Vec<String>,
    /// Other requirements sharing at least one `#[sysml::require_logic]` predicate or constant term.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logically_coupled_requirements: Vec<String>,
    pub notes: Vec<String>,
}

fn is_library_pkg(pkg: &Package) -> bool {
    pkg.is_library
        || pkg.name.starts_with("SysmlStd")
        || pkg.name == "ISO26262Metadata"
        || pkg.name == sysml_ir::TBD_METADATA_PACKAGE
        || pkg.name == sysml_ir::CUSTOM_UNIT_METADATA_PACKAGE
}

struct IndexedModel<'a> {
    req_defs: Vec<(String, String, &'a RequirementDef)>,
    part_defs: Vec<(String, String, &'a PartDef)>,
    part_defs_by_name: BTreeMap<String, &'a PartDef>,
    verification_defs: Vec<(String, String, &'a VerificationDef)>,
    state_defs: Vec<(String, String, &'a StateDef)>,
    pkg_req_usages: Vec<(String, &'a RequirementUsage)>,
    pkg_part_usages: Vec<(String, &'a PartUsage)>,
    pkg_satisfies: Vec<(String, &'a SatisfyStmt)>,
    pkg_allocations: Vec<(String, &'a AllocationUsage)>,
    pkg_usage_maps: BTreeMap<String, BTreeMap<String, String>>,
    global_usage_map: BTreeMap<String, String>,
}

fn index_model(model: &Model) -> IndexedModel<'_> {
    let mut idx = IndexedModel {
        req_defs: Vec::new(),
        part_defs: Vec::new(),
        part_defs_by_name: BTreeMap::new(),
        verification_defs: Vec::new(),
        state_defs: Vec::new(),
        pkg_req_usages: Vec::new(),
        pkg_part_usages: Vec::new(),
        pkg_satisfies: Vec::new(),
        pkg_allocations: Vec::new(),
        pkg_usage_maps: BTreeMap::new(),
        global_usage_map: BTreeMap::new(),
    };
    for pkg in &model.packages {
        walk_pkg(pkg, "", &mut idx);
    }
    idx
}

fn record_req_usage_map(
    ru: &RequirementUsage,
    local: &mut BTreeMap<String, String>,
    global: &mut BTreeMap<String, String>,
) {
    if let Some(ty) = &ru.type_name {
        local.insert(ru.name.clone(), ty.clone());
        global.entry(ru.name.clone()).or_insert_with(|| ty.clone());
        if let Some(sn) = &ru.short_name {
            local.insert(sn.clone(), ty.clone());
            global.entry(sn.clone()).or_insert_with(|| ty.clone());
        }
    }
    for nested in &ru.nested_requirements {
        record_req_usage_map(nested, local, global);
    }
}

fn walk_pkg<'a>(pkg: &'a Package, prefix: &str, idx: &mut IndexedModel<'a>) {
    if is_library_pkg(pkg) {
        return;
    }
    let qpkg = if prefix.is_empty() {
        pkg.name.clone()
    } else {
        format!("{prefix}::{}", pkg.name)
    };
    let mut pkg_map = BTreeMap::new();
    for m in &pkg.members {
        if let PackageMember::RequirementUsage(ru) = m {
            record_req_usage_map(ru, &mut pkg_map, &mut idx.global_usage_map);
        } else if let PackageMember::RequirementDef(r) = m {
            for nested in &r.nested_requirements {
                record_req_usage_map(nested, &mut pkg_map, &mut idx.global_usage_map);
            }
        }
    }
    idx.pkg_usage_maps.insert(qpkg.clone(), pkg_map);

    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => walk_pkg(sub, &qpkg, idx),
            PackageMember::RequirementDef(r) => {
                idx.req_defs.push((pkg.name.clone(), qpkg.clone(), r));
            }
            PackageMember::PartDef(p) => {
                idx.part_defs.push((pkg.name.clone(), qpkg.clone(), p));
                idx.part_defs_by_name.entry(p.name.clone()).or_insert(p);
                for ru in &p.requirements {
                    let mut tmp = BTreeMap::new();
                    record_req_usage_map(ru, &mut tmp, &mut idx.global_usage_map);
                }
            }
            PackageMember::VerificationDef(v) => {
                idx.verification_defs
                    .push((pkg.name.clone(), qpkg.clone(), v));
            }
            PackageMember::StateDef(s) => {
                idx.state_defs.push((pkg.name.clone(), qpkg.clone(), s));
            }
            PackageMember::RequirementUsage(ru) => {
                idx.pkg_req_usages.push((qpkg.clone(), ru));
            }
            PackageMember::PartUsage(pu) => {
                idx.pkg_part_usages.push((qpkg.clone(), pu));
            }
            PackageMember::Satisfy(s) => {
                idx.pkg_satisfies.push((qpkg.clone(), s));
            }
            PackageMember::Allocation(a) => {
                idx.pkg_allocations.push((qpkg.clone(), a));
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct TargetReq<'a> {
    pkg_name: &'a str,
    qpkg: &'a str,
    def: &'a RequirementDef,
}

impl<'a> TargetReq<'a> {
    fn key(&self) -> String {
        format!("{}::{}", self.qpkg, self.def.name)
    }

    fn matches_def_type(&self, raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.contains("::") {
            let full_q = format!("{}::{}", self.qpkg, self.def.name);
            let local_q = format!("{}::{}", self.pkg_name, self.def.name);
            if trimmed == full_q || trimmed == local_q {
                return true;
            }
            if let Some(short) = &self.def.short_name {
                return trimmed == format!("{}::{short}", self.qpkg)
                    || trimmed == format!("{}::{short}", self.pkg_name)
                    || trimmed == format!("{}::'{short}'", self.qpkg)
                    || trimmed == format!("{}::'{short}'", self.pkg_name);
            }
            false
        } else {
            let simp = last_bare(trimmed);
            simp == self.def.name || self.def.short_name.as_deref() == Some(simp)
        }
    }

    fn matches_ref(
        &self,
        raw: &str,
        local_usage_map: &BTreeMap<String, String>,
        global_usage_map: &BTreeMap<String, String>,
    ) -> bool {
        if self.matches_def_type(raw) {
            return true;
        }
        let trimmed = raw.trim();
        if !trimmed.contains("::") {
            let simp = last_bare(trimmed);
            if let Some(ty) = local_usage_map
                .get(simp)
                .or_else(|| global_usage_map.get(simp))
            {
                return self.matches_def_type(ty);
            }
        }
        false
    }
}

fn find_target_reqs<'a>(idx: &'a IndexedModel<'a>, query: &str) -> Vec<TargetReq<'a>> {
    let q = query.trim();
    let q_unquoted = q.trim_matches('\'');
    let mut out = Vec::new();
    for (pkg_name, qpkg, rdef) in &idx.req_defs {
        let short_match = rdef
            .short_name
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(q) || s.eq_ignore_ascii_case(q_unquoted));
        let matches = |name: &str| {
            [
                name.to_string(),
                format!("{qpkg}::{name}"),
                format!("{pkg_name}::{name}"),
            ]
            .iter()
            .any(|n| n.eq_ignore_ascii_case(q))
        };
        let name_match = matches(&rdef.name) || matches(written(&rdef.name));
        if short_match || name_match {
            out.push(TargetReq {
                pkg_name,
                qpkg,
                def: rdef,
            });
        }
    }
    out
}

fn child_usage_to_type(
    part_def: &PartDef,
    part_defs_by_name: &BTreeMap<String, &PartDef>,
) -> BTreeMap<String, String> {
    fn collect(
        pd: &PartDef,
        part_defs_by_name: &BTreeMap<String, &PartDef>,
        visited: &mut BTreeSet<String>,
        out: &mut BTreeMap<String, String>,
    ) {
        if !visited.insert(pd.name.clone()) {
            return;
        }
        for sp in &pd.specializes {
            if let Some(parent) = part_defs_by_name.get(last_bare(sp)) {
                collect(parent, part_defs_by_name, visited, out);
            }
        }
        for pu in &pd.parts {
            let uname = pu
                .name
                .as_deref()
                .or_else(|| pu.redefines.first().map(|r| last_bare(r)));
            if let (Some(name), Some(ty)) = (uname, pu.type_names.first()) {
                out.insert(name.to_string(), last_bare(ty).to_string());
            }
        }
    }
    let mut visited = BTreeSet::new();
    let mut out = BTreeMap::new();
    collect(part_def, part_defs_by_name, &mut visited, &mut out);
    out
}

fn resolve_part_path_to_def(
    start_part: Option<&PartDef>,
    path: &str,
    part_defs_by_name: &BTreeMap<String, &PartDef>,
) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return start_part.map(|p| p.name.clone());
    }
    let direct = last_bare(trimmed);
    if start_part.is_none() && part_defs_by_name.contains_key(direct) {
        return Some(direct.to_string());
    }
    let mut cur_def = start_part;
    let mut segs = trimmed.split('.').peekable();
    if segs.peek() == Some(&"self") {
        segs.next();
        if segs.peek().is_none() {
            return cur_def.map(|p| p.name.clone());
        }
    }
    let mut last_resolved: Option<String> = None;
    for seg in segs {
        let seg = seg.trim();
        let Some(pd) = cur_def else {
            break;
        };
        let cmap = child_usage_to_type(pd, part_defs_by_name);
        if let Some(ty) = cmap.get(seg) {
            last_resolved = Some(ty.clone());
            cur_def = part_defs_by_name.get(ty.as_str()).copied();
        } else if part_defs_by_name.contains_key(last_bare(seg)) {
            let ty = last_bare(seg).to_string();
            last_resolved = Some(ty.clone());
            cur_def = part_defs_by_name.get(ty.as_str()).copied();
        } else {
            break;
        }
    }
    last_resolved.or_else(|| {
        if part_defs_by_name.contains_key(direct) {
            Some(direct.to_string())
        } else {
            start_part.map(|p| p.name.clone())
        }
    })
}

fn collect_satisfy_hit(
    s: &SatisfyStmt,
    part_label: String,
    resolved_part_def: Option<String>,
    satisfied_by: &mut BTreeSet<String>,
    satisfying_part_defs: &mut BTreeSet<String>,
    bound_attributes: &mut BTreeSet<BoundTarget>,
    budget_bindings: &mut BTreeSet<BudgetBinding>,
) {
    satisfied_by.insert(part_label.clone());
    if let Some(pd_name) = resolved_part_def {
        satisfying_part_defs.insert(pd_name);
    }
    for b in &s.bindings {
        if let Some(val) = &b.value {
            bound_attributes.insert(BoundTarget {
                part: part_label.clone(),
                req_attr: b.attribute.clone(),
                design_path: val.clone(),
            });
        }
        if let Some(role) = &b.total {
            budget_bindings.insert(BudgetBinding {
                part: part_label.clone(),
                req_attr: b.attribute.clone(),
                role: role.as_str().to_string(),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_req_usage(
    ru: &RequirementUsage,
    owner_part: Option<&PartDef>,
    default_label: &str,
    enclosing_map: &BTreeMap<String, String>,
    global_map: &BTreeMap<String, String>,
    targets: &[TargetReq<'_>],
    part_defs_by_name: &BTreeMap<String, &PartDef>,
    satisfied_by: &mut BTreeSet<String>,
    satisfying_part_defs: &mut BTreeSet<String>,
    bound_attributes: &mut BTreeSet<BoundTarget>,
    budget_bindings: &mut BTreeSet<BudgetBinding>,
    verified_by: &mut BTreeSet<String>,
) {
    let mut local_map = enclosing_map.clone();
    for nested in &ru.nested_requirements {
        record_req_usage_map(nested, &mut local_map, &mut BTreeMap::new());
    }
    for s in &ru.satisfies {
        if targets
            .iter()
            .any(|t| t.matches_ref(&s.requirement, &local_map, global_map))
        {
            let label = s.by.clone().unwrap_or_else(|| default_label.to_string());
            let resolved_def =
                s.by.as_deref()
                    .and_then(|by| resolve_part_path_to_def(owner_part, by, part_defs_by_name))
                    .or_else(|| owner_part.map(|p| p.name.clone()));
            collect_satisfy_hit(
                s,
                label,
                resolved_def,
                satisfied_by,
                satisfying_part_defs,
                bound_attributes,
                budget_bindings,
            );
        }
    }
    for v in &ru.verifies {
        if targets
            .iter()
            .any(|t| t.matches_ref(&v.requirement, &local_map, global_map))
        {
            verified_by.insert(v.by.clone().unwrap_or_else(|| ru.name.clone()));
        }
    }
    for nested in &ru.nested_requirements {
        walk_req_usage(
            nested,
            owner_part,
            &nested.name,
            &local_map,
            global_map,
            targets,
            part_defs_by_name,
            satisfied_by,
            satisfying_part_defs,
            bound_attributes,
            budget_bindings,
            verified_by,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_part_usage(
    pu: &PartUsage,
    owner_part: Option<&PartDef>,
    enclosing_map: &BTreeMap<String, String>,
    global_map: &BTreeMap<String, String>,
    targets: &[TargetReq<'_>],
    part_defs_by_name: &BTreeMap<String, &PartDef>,
    satisfied_by: &mut BTreeSet<String>,
    satisfying_part_defs: &mut BTreeSet<String>,
    bound_attributes: &mut BTreeSet<BoundTarget>,
    budget_bindings: &mut BTreeSet<BudgetBinding>,
    verified_by: &mut BTreeSet<String>,
) {
    let mut local_map = enclosing_map.clone();
    for ru in &pu.requirements {
        record_req_usage_map(ru, &mut local_map, &mut BTreeMap::new());
    }
    let pu_type_def = pu
        .type_names
        .first()
        .and_then(|t| part_defs_by_name.get(last_bare(t)).copied());
    let pu_label = pu
        .name
        .clone()
        .or_else(|| pu_type_def.map(|d| d.name.clone()))
        .or_else(|| owner_part.map(|p| p.name.clone()))
        .unwrap_or_default();

    for s in &pu.satisfies {
        if targets
            .iter()
            .any(|t| t.matches_ref(&s.requirement, &local_map, global_map))
        {
            let label = s.by.clone().unwrap_or_else(|| pu_label.clone());
            let resolved_def =
                s.by.as_deref()
                    .and_then(|by| {
                        resolve_part_path_to_def(pu_type_def.or(owner_part), by, part_defs_by_name)
                    })
                    .or_else(|| pu_type_def.map(|d| d.name.clone()))
                    .or_else(|| owner_part.map(|p| p.name.clone()));
            collect_satisfy_hit(
                s,
                label,
                resolved_def,
                satisfied_by,
                satisfying_part_defs,
                bound_attributes,
                budget_bindings,
            );
        }
    }
    for ru in &pu.requirements {
        walk_req_usage(
            ru,
            pu_type_def.or(owner_part),
            &pu_label,
            &local_map,
            global_map,
            targets,
            part_defs_by_name,
            satisfied_by,
            satisfying_part_defs,
            bound_attributes,
            budget_bindings,
            verified_by,
        );
    }
    for nested in &pu.nested_parts {
        walk_part_usage(
            nested,
            pu_type_def.or(owner_part),
            &local_map,
            global_map,
            targets,
            part_defs_by_name,
            satisfied_by,
            satisfying_part_defs,
            bound_attributes,
            budget_bindings,
            verified_by,
        );
    }
}

fn specializes_any(
    pd: &PartDef,
    roots: &BTreeSet<String>,
    part_defs_by_name: &BTreeMap<String, &PartDef>,
) -> bool {
    let mut stack = vec![pd.name.clone()];
    let mut seen = BTreeSet::new();
    while let Some(cur) = stack.pop() {
        if !seen.insert(cur.clone()) {
            continue;
        }
        if roots.contains(&cur) {
            return true;
        }
        if let Some(d) = part_defs_by_name.get(&cur) {
            for sp in &d.specializes {
                stack.push(last_bare(sp).to_string());
            }
        }
    }
    false
}

fn endpoint_maps_to_impacted(
    ep: &str,
    cmap: &BTreeMap<String, String>,
    part_defs_by_name: &BTreeMap<String, &PartDef>,
    impacted_part_defs: &BTreeSet<String>,
) -> bool {
    let trimmed = ep.trim();
    if impacted_part_defs.contains(last_bare(trimmed)) {
        return true;
    }
    let mut segs = trimmed.split('.');
    let Some(root) = segs.next().map(str::trim) else {
        return false;
    };
    if impacted_part_defs.contains(root) {
        return true;
    }
    let Some(mut cur_ty) = cmap.get(root).cloned() else {
        return false;
    };
    if impacted_part_defs.contains(&cur_ty) {
        return true;
    }
    for seg in segs {
        let seg = seg.trim();
        let Some(pd) = part_defs_by_name.get(&cur_ty) else {
            break;
        };
        let sub_map = child_usage_to_type(pd, part_defs_by_name);
        if let Some(next_ty) = sub_map.get(seg) {
            if impacted_part_defs.contains(next_ty) {
                return true;
            }
            cur_ty = next_ty.clone();
        } else {
            break;
        }
    }
    false
}

/// Compute deterministic requirement change-impact ("blast radius") analysis across `model`.
pub fn compute_blast_radius(
    model_name: impl Into<String>,
    model: &Model,
    req_query: &str,
) -> BlastRadiusReport {
    sysml_ir::scope::analyze(model, |model| blast_radius(model_name, model, req_query))
}

fn blast_radius(
    model_name: impl Into<String>,
    model: &Model,
    req_query: &str,
) -> BlastRadiusReport {
    let model_name = model_name.into();
    let idx = index_model(model);

    let matches = find_target_reqs(&idx, req_query);
    if matches.is_empty() {
        return BlastRadiusReport {
            model: model_name.clone(),
            query: req_query.to_string(),
            found: false,
            ambiguous_matches: Vec::new(),
            req_id: None,
            req_name: None,
            package: None,
            design_coupled: false,
            total_impacted_elements: 0,
            satisfied_by: Vec::new(),
            bound_attributes: Vec::new(),
            budget_bindings: Vec::new(),
            budget_contributors: Vec::new(),
            refines_upstream: Vec::new(),
            refined_by_downstream: Vec::new(),
            verified_by: Vec::new(),
            allocated_actions: Vec::new(),
            connected_neighbors: Vec::new(),
            allocated_peers: Vec::new(),
            affected_states: Vec::new(),
            affected_safety: Vec::new(),
            affected_products: Vec::new(),
            logic_statements: Vec::new(),
            logically_coupled_requirements: Vec::new(),
            notes: vec![format!(
                "Requirement `{req_query}` was not found in non-library packages of `{model_name}`."
            )],
        };
    }
    if matches.len() > 1 {
        let ambiguous_matches: Vec<String> = matches
            .iter()
            .map(TargetReq::key)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let note = format!(
            "ambiguous requirement query `{req_query}` matched {} requirements ({}); disambiguate with `<Package>::<Name>` or a unique requirement ID",
            ambiguous_matches.len(),
            ambiguous_matches.join(", ")
        );
        return BlastRadiusReport {
            model: model_name,
            query: req_query.to_string(),
            found: false,
            ambiguous_matches,
            req_id: None,
            req_name: None,
            package: None,
            design_coupled: false,
            total_impacted_elements: 0,
            satisfied_by: Vec::new(),
            bound_attributes: Vec::new(),
            budget_bindings: Vec::new(),
            budget_contributors: Vec::new(),
            refines_upstream: Vec::new(),
            refined_by_downstream: Vec::new(),
            verified_by: Vec::new(),
            allocated_actions: Vec::new(),
            connected_neighbors: Vec::new(),
            allocated_peers: Vec::new(),
            affected_states: Vec::new(),
            affected_safety: Vec::new(),
            affected_products: Vec::new(),
            logic_statements: Vec::new(),
            logically_coupled_requirements: Vec::new(),
            notes: vec![note],
        };
    }
    let target = matches[0];

    let req_id = target
        .def
        .short_name
        .clone()
        .unwrap_or_else(|| target.def.name.clone());

    let mut satisfied_by = BTreeSet::new();
    let mut satisfying_part_defs = BTreeSet::new();
    let mut bound_attributes = BTreeSet::new();
    let mut budget_bindings = BTreeSet::new();
    let mut refines_upstream = BTreeSet::new();
    let mut refined_by_downstream = BTreeSet::new();
    let mut verified_by = BTreeSet::new();
    let mut allocated_actions = BTreeSet::new();

    // 2a. Refinements upstream & transitive downstream (cycle-safe)
    for rf in &target.def.refinements {
        let client = last_bare(&rf.client);
        if rf.client.trim().is_empty()
            || client == target.def.name
            || target.def.short_name.as_deref() == Some(client)
        {
            refines_upstream.insert(rf.supplier.clone());
        }
    }
    for sp in &target.def.specializes {
        refines_upstream.insert(sp.clone());
    }

    let mut visited_reqs: BTreeSet<String> = BTreeSet::from([target.key()]);
    let mut all_targets: Vec<TargetReq<'_>> = vec![target];
    let mut req_queue: VecDeque<TargetReq<'_>> = VecDeque::from([target]);
    while let Some(cur) = req_queue.pop_front() {
        for (pkg_name, qpkg, other) in &idx.req_defs {
            let other_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
            let refines_cur = other
                .refinements
                .iter()
                .any(|rf| cur.matches_ref(&rf.supplier, &other_map, &idx.global_usage_map))
                || other
                    .specializes
                    .iter()
                    .any(|sp| cur.matches_ref(sp, &other_map, &idx.global_usage_map));
            if refines_cur {
                let child = TargetReq {
                    pkg_name,
                    qpkg,
                    def: other,
                };
                if visited_reqs.insert(child.key()) {
                    refined_by_downstream.insert(other.name.clone());
                    all_targets.push(child);
                    req_queue.push_back(child);
                }
            }
        }
    }

    // 2b. Satisfy links & bindings + PartDef/PartUsage/RequirementUsage verifies across {target} U downstream_targets
    for (_, qpkg, p) in &idx.part_defs {
        let mut part_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
        for ru in &p.requirements {
            record_req_usage_map(ru, &mut part_map, &mut BTreeMap::new());
        }

        for s in &p.satisfies {
            if all_targets
                .iter()
                .any(|t| t.matches_ref(&s.requirement, &part_map, &idx.global_usage_map))
            {
                let part_label = s.by.clone().unwrap_or_else(|| p.name.clone());
                let resolved_def = match &s.by {
                    Some(by) => resolve_part_path_to_def(Some(p), by, &idx.part_defs_by_name),
                    None => Some(p.name.clone()),
                };
                collect_satisfy_hit(
                    s,
                    part_label,
                    resolved_def,
                    &mut satisfied_by,
                    &mut satisfying_part_defs,
                    &mut bound_attributes,
                    &mut budget_bindings,
                );
            }
        }
        for v in &p.verifies {
            if all_targets
                .iter()
                .any(|t| t.matches_ref(&v.requirement, &part_map, &idx.global_usage_map))
            {
                verified_by.insert(v.by.clone().unwrap_or_else(|| p.name.clone()));
            }
        }
        for ru in &p.requirements {
            walk_req_usage(
                ru,
                Some(p),
                &p.name,
                &part_map,
                &idx.global_usage_map,
                &all_targets,
                &idx.part_defs_by_name,
                &mut satisfied_by,
                &mut satisfying_part_defs,
                &mut bound_attributes,
                &mut budget_bindings,
                &mut verified_by,
            );
        }
        for pu in &p.parts {
            walk_part_usage(
                pu,
                Some(p),
                &part_map,
                &idx.global_usage_map,
                &all_targets,
                &idx.part_defs_by_name,
                &mut satisfied_by,
                &mut satisfying_part_defs,
                &mut bound_attributes,
                &mut budget_bindings,
                &mut verified_by,
            );
        }
    }

    for (qpkg, pu) in &idx.pkg_part_usages {
        let pkg_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
        walk_part_usage(
            pu,
            None,
            &pkg_map,
            &idx.global_usage_map,
            &all_targets,
            &idx.part_defs_by_name,
            &mut satisfied_by,
            &mut satisfying_part_defs,
            &mut bound_attributes,
            &mut budget_bindings,
            &mut verified_by,
        );
    }

    for (qpkg, ru) in &idx.pkg_req_usages {
        let pkg_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
        walk_req_usage(
            ru,
            None,
            &ru.name,
            &pkg_map,
            &idx.global_usage_map,
            &all_targets,
            &idx.part_defs_by_name,
            &mut satisfied_by,
            &mut satisfying_part_defs,
            &mut bound_attributes,
            &mut budget_bindings,
            &mut verified_by,
        );
    }

    let pkg_part_usage_map: BTreeMap<String, String> = idx
        .pkg_part_usages
        .iter()
        .filter_map(|(_, pu)| {
            Some((
                pu.name.as_ref()?.clone(),
                last_bare(pu.type_names.first()?).to_string(),
            ))
        })
        .collect();

    for (qpkg, s) in &idx.pkg_satisfies {
        let pkg_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
        if all_targets
            .iter()
            .any(|t| t.matches_ref(&s.requirement, &pkg_map, &idx.global_usage_map))
        {
            let pkg_short = last(qpkg);
            let label = s.by.clone().unwrap_or_else(|| pkg_short.to_string());
            let resolved_def = s.by.as_deref().and_then(|by| {
                let root = by.split('.').next().unwrap_or(by).trim();
                if let Some(ty) = pkg_part_usage_map.get(root) {
                    let rest = by.strip_prefix(root).unwrap_or("").trim_start_matches('.');
                    if rest.is_empty() {
                        Some(ty.clone())
                    } else {
                        resolve_part_path_to_def(
                            idx.part_defs_by_name.get(ty.as_str()).copied(),
                            rest,
                            &idx.part_defs_by_name,
                        )
                    }
                } else {
                    resolve_part_path_to_def(None, by, &idx.part_defs_by_name)
                }
            });
            collect_satisfy_hit(
                s,
                label,
                resolved_def,
                &mut satisfied_by,
                &mut satisfying_part_defs,
                &mut bound_attributes,
                &mut budget_bindings,
            );
        }
    }

    // 2c. VerificationDefs
    for (_, qpkg, vd) in &idx.verification_defs {
        let pkg_map = idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
        if vd.verifies.iter().any(|v| {
            all_targets
                .iter()
                .any(|t| t.matches_ref(&v.requirement, &pkg_map, &idx.global_usage_map))
        }) {
            verified_by.insert(vd.name.clone());
        }
    }

    // 3. Build set of impacted PartDef names = satisfying PartDefs + direct/transitive specializations
    let mut impacted_part_defs: BTreeSet<String> = BTreeSet::new();
    for (_, _, p) in &idx.part_defs {
        if specializes_any(p, &satisfying_part_defs, &idx.part_defs_by_name) {
            impacted_part_defs.insert(p.name.clone());
        }
    }

    // 2d. Allocated actions on impacted PartDefs (satisfying PartDefs + specializations)
    for pd_name in &impacted_part_defs {
        if let Some(p) = idx.part_defs_by_name.get(pd_name) {
            for perf in &p.performs {
                if let Some(act) = perf
                    .action_type
                    .as_deref()
                    .map(last_bare)
                    .or_else(|| perf.references.as_deref().map(last_bare))
                    .or(perf.name.as_deref())
                {
                    allocated_actions.insert(act.to_string());
                }
            }
        }
    }

    // 3a. Connected neighbors (ConnectionUsage & FlowUsage) + 3b. Allocated peers
    let mut connected_neighbors = BTreeSet::new();
    let mut allocated_peers = BTreeSet::new();

    for (_, _, asm) in &idx.part_defs {
        let cmap = child_usage_to_type(asm, &idx.part_defs_by_name);

        for c in &asm.connections {
            if let (Some(from_ep), Some(to_ep)) = (&c.from, &c.to) {
                let from_root = from_ep.split('.').next().unwrap_or(from_ep).trim();
                let to_root = to_ep.split('.').next().unwrap_or(to_ep).trim();
                let from_ty = cmap.get(from_root).cloned();
                let to_ty = cmap.get(to_root).cloned();
                let hits_impacted = from_ty
                    .as_deref()
                    .is_some_and(|t| impacted_part_defs.contains(t))
                    || to_ty
                        .as_deref()
                        .is_some_and(|t| impacted_part_defs.contains(t));
                if hits_impacted {
                    let conn_name = c
                        .name
                        .clone()
                        .or_else(|| c.type_name.as_deref().map(|t| last_bare(t).to_string()))
                        .unwrap_or_else(|| format!("{from_ep}->{to_ep}"));
                    connected_neighbors.insert(ConnectedNeighbor {
                        via_assembly: asm.name.clone(),
                        connection: conn_name,
                        from_part: from_ty.unwrap_or_else(|| from_root.to_string()),
                        to_part: to_ty.unwrap_or_else(|| to_root.to_string()),
                    });
                }
            }
        }

        for f in &asm.flows {
            if let (Some(from_ep), Some(to_ep)) = (&f.from, &f.to) {
                let from_root = from_ep.split('.').next().unwrap_or(from_ep).trim();
                let to_root = to_ep.split('.').next().unwrap_or(to_ep).trim();
                let from_ty = cmap.get(from_root).cloned();
                let to_ty = cmap.get(to_root).cloned();
                let hits_impacted = from_ty
                    .as_deref()
                    .is_some_and(|t| impacted_part_defs.contains(t))
                    || to_ty
                        .as_deref()
                        .is_some_and(|t| impacted_part_defs.contains(t));
                if hits_impacted {
                    let flow_name = f
                        .name
                        .clone()
                        .or_else(|| f.item_type.as_deref().map(|t| last_bare(t).to_string()))
                        .or_else(|| f.type_name.as_deref().map(|t| last_bare(t).to_string()))
                        .unwrap_or_else(|| format!("{from_ep}->{to_ep}"));
                    connected_neighbors.insert(ConnectedNeighbor {
                        via_assembly: asm.name.clone(),
                        connection: flow_name,
                        from_part: from_ty.unwrap_or_else(|| from_root.to_string()),
                        to_part: to_ty.unwrap_or_else(|| to_root.to_string()),
                    });
                }
            }
        }

        for a in &asm.allocations {
            if endpoint_maps_to_impacted(
                &a.from,
                &cmap,
                &idx.part_defs_by_name,
                &impacted_part_defs,
            ) || endpoint_maps_to_impacted(
                &a.to,
                &cmap,
                &idx.part_defs_by_name,
                &impacted_part_defs,
            ) {
                allocated_peers.insert(format!("{} -> {}", a.from, a.to));
            }
        }
    }

    for (_, a) in &idx.pkg_allocations {
        if endpoint_maps_to_impacted(
            &a.from,
            &pkg_part_usage_map,
            &idx.part_defs_by_name,
            &impacted_part_defs,
        ) || endpoint_maps_to_impacted(
            &a.to,
            &pkg_part_usage_map,
            &idx.part_defs_by_name,
            &impacted_part_defs,
        ) {
            allocated_peers.insert(format!("{} -> {}", a.from, a.to));
        }
    }

    // Build owning assemblies (direct & transitive PartDefs composing any impacted PartDef)
    let mut part_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (_, _, asm) in &idx.part_defs {
        let cmap = child_usage_to_type(asm, &idx.part_defs_by_name);
        for ty in cmap.values() {
            part_owners
                .entry(ty.clone())
                .or_default()
                .insert(asm.name.clone());
        }
    }
    let mut owning_assemblies: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<String> = impacted_part_defs.iter().cloned().collect();
    let mut visited_owners: BTreeSet<String> = impacted_part_defs.clone();
    while let Some(cur) = queue.pop() {
        if let Some(owners) = part_owners.get(&cur) {
            for owner in owners {
                owning_assemblies.insert(owner.clone());
                if visited_owners.insert(owner.clone()) {
                    queue.push(owner.clone());
                }
            }
        }
    }

    // 3c. Affected states
    let mut affected_states = BTreeSet::new();
    for (_, _, sd) in &idx.state_defs {
        if let Some(st) = sd.subject_type.as_deref().map(last_bare) {
            if impacted_part_defs.contains(st) || owning_assemblies.contains(st) {
                affected_states.insert(sd.name.clone());
            }
        }
    }
    for pd_name in &impacted_part_defs {
        if let Some(p) = idx.part_defs_by_name.get(pd_name) {
            for st in &p.exhibit_states {
                let sname = st
                    .type_name
                    .as_deref()
                    .map(last_bare)
                    .unwrap_or(&st.name)
                    .to_string();
                affected_states.insert(sname);
            }
        }
    }

    // 3d. Affected safety
    let mut affected_safety = BTreeSet::new();
    if let Some(sg) = &target.def.safety_goal {
        affected_safety.insert(format!(
            "SafetyGoal({}) [safe_state={}]",
            sg.asil, sg.safe_state
        ));
    }
    for pd_name in &impacted_part_defs {
        if let Some(p) = idx.part_defs_by_name.get(pd_name) {
            for f in &p.fmea {
                affected_safety.insert(format!(
                    "FMEA({}::{}) -> {} [RPN={}]",
                    p.name,
                    f.failure_mode,
                    f.effect,
                    f.rpn()
                ));
            }
        }
    }

    // 3e. Affected products (product-line models)
    let mut affected_products = BTreeSet::new();
    let pl_idx = PlIndex::new(model);
    if pl_idx.is_product_line() {
        for prod in pl_idx.with_role(PlRole::Product) {
            let (usages, _) = pl_idx.resolve(&prod.name);
            let core_hit = pl_idx
                .core_of(&prod.name)
                .is_some_and(|c| impacted_part_defs.contains(&c));
            let feature_hit = pl_idx.selected_features(prod).iter().any(|f| {
                impacted_part_defs.contains(f)
                    || impacted_part_defs.contains(&pl_idx.root_feature(f))
            });
            let usage_hit = usages.iter().any(|u| {
                impacted_part_defs.contains(&u.ty)
                    || owning_assemblies.contains(&u.ty)
                    || impacted_part_defs.contains(&u.declared_in)
            });
            if impacted_part_defs.contains(&prod.name) || core_hit || feature_hit || usage_hit {
                affected_products.insert(prod.name.clone());
            }
        }
    }

    // 3f. Budget contributors (subtree expansion for bound budget(role) assemblies)
    let mut budget_contributors = BTreeSet::new();
    if !budget_bindings.is_empty() {
        let role_idx = RoleIndex::new(model);
        for bb in &budget_bindings {
            let Some(target_role) = BudgetRole::parse(&bb.role) else {
                continue;
            };
            if target_role == BudgetRole::None {
                continue;
            }
            let root_pd = idx
                .part_defs_by_name
                .get(last_bare(&bb.part))
                .copied()
                .or_else(|| {
                    pkg_part_usage_map
                        .get(last_bare(&bb.part))
                        .and_then(|ty| idx.part_defs_by_name.get(ty.as_str()).copied())
                });
            let Some(root_pd) = root_pd else {
                continue;
            };
            let mut visited_parts = BTreeSet::new();
            let mut stack = vec![(root_pd, Vec::<&sysml_ir::AttributeUsage>::new())];
            while let Some((pd, overlays)) = stack.pop() {
                if !visited_parts.insert(pd.name.clone()) {
                    continue;
                }
                let attrs = role_idx.overlay_attributes(
                    role_idx.effective_attributes(pd),
                    &overlays,
                    &pd.name,
                );
                for attr in &attrs {
                    if attr.is_evidence {
                        continue;
                    }
                    if attr.role == Some(target_role)
                        && (!matches!(attr.value, AttrValue::Absent)
                            || (!pd.is_abstract && attr.declared_in == pd.name))
                    {
                        budget_contributors
                            .insert(format!("{}.{} [{}]", pd.name, attr.key, bb.role));
                    }
                }
                for ep in role_idx.effective_parts(pd) {
                    if ep.is_ref {
                        continue;
                    }
                    if let Some(child_pd) = ep.type_name.as_deref().and_then(|t| {
                        idx.part_defs_by_name
                            .get(last_bare(t))
                            .copied()
                            .or_else(|| role_idx.get(t))
                    }) {
                        if !visited_parts.contains(&child_pd.name) {
                            stack.push((child_pd, ep.attributes));
                        }
                    }
                }
            }
        }
    }

    // 3g. Logic statements & logically coupled requirements
    let mut logic_statement_set = BTreeSet::new();
    for t in &all_targets {
        for line in crate::codependence::extract_logic_lines(t.def.doc.as_deref()) {
            logic_statement_set.insert(line);
        }
    }
    let logic_statements: Vec<String> = logic_statement_set.into_iter().collect();
    let (target_preds, target_terms) =
        crate::codependence::extract_logic_symbols(&logic_statements);
    let mut logically_coupled_set = BTreeSet::new();
    if !target_preds.is_empty() || !target_terms.is_empty() {
        for (_, qpkg, other) in &idx.req_defs {
            let other_key = format!("{qpkg}::{}", other.name);
            if visited_reqs.contains(&other_key) {
                continue;
            }
            let other_lines = crate::codependence::extract_logic_lines(other.doc.as_deref());
            let (other_preds, other_terms) =
                crate::codependence::extract_logic_symbols(&other_lines);
            if !target_preds.is_disjoint(&other_preds) || !target_terms.is_disjoint(&other_terms) {
                let label = match &other.short_name {
                    Some(short) => format!("{short} ({})", other.name),
                    None => other.name.clone(),
                };
                logically_coupled_set.insert(label);
            }
        }
    }
    let logically_coupled_requirements: Vec<String> = logically_coupled_set.into_iter().collect();

    let satisfied_by: Vec<String> = satisfied_by.into_iter().collect();
    let bound_attributes: Vec<BoundTarget> = bound_attributes.into_iter().collect();
    let budget_bindings: Vec<BudgetBinding> = budget_bindings.into_iter().collect();
    let budget_contributors: Vec<String> = budget_contributors.into_iter().collect();
    let refines_upstream: Vec<String> = refines_upstream.into_iter().collect();
    let refined_by_downstream: Vec<String> = refined_by_downstream.into_iter().collect();
    let verified_by: Vec<String> = verified_by.into_iter().collect();
    let allocated_actions: Vec<String> = allocated_actions.into_iter().collect();
    let connected_neighbors: Vec<ConnectedNeighbor> = connected_neighbors.into_iter().collect();
    let allocated_peers: Vec<String> = allocated_peers.into_iter().collect();
    let affected_states: Vec<String> = affected_states.into_iter().collect();
    let affected_safety: Vec<String> = affected_safety.into_iter().collect();
    let affected_products: Vec<String> = affected_products.into_iter().collect();

    let design_coupled =
        !bound_attributes.is_empty() || !budget_bindings.is_empty() || !verified_by.is_empty();

    let total_impacted_elements = satisfied_by.len()
        + bound_attributes.len()
        + budget_bindings.len()
        + budget_contributors.len()
        + refines_upstream.len()
        + refined_by_downstream.len()
        + verified_by.len()
        + allocated_actions.len()
        + connected_neighbors.len()
        + allocated_peers.len()
        + affected_states.len()
        + affected_safety.len()
        + affected_products.len()
        + logically_coupled_requirements.len();

    let mut notes = Vec::new();
    if !design_coupled {
        notes.push(
            "Zero design or verification coupling (\"paper satisfy\"): no `bind(...)` attribute/budget bindings and no `verify` link connect this requirement to design values or test cases."
                .to_string(),
        );
    }

    BlastRadiusReport {
        model: model_name,
        query: req_query.to_string(),
        found: true,
        ambiguous_matches: Vec::new(),
        req_id: Some(req_id),
        req_name: Some(target.def.name.clone()),
        package: Some(target.qpkg.to_string()),
        design_coupled,
        total_impacted_elements,
        satisfied_by,
        bound_attributes,
        budget_bindings,
        budget_contributors,
        refines_upstream,
        refined_by_downstream,
        verified_by,
        allocated_actions,
        connected_neighbors,
        allocated_peers,
        affected_states,
        affected_safety,
        affected_products,
        logic_statements,
        logically_coupled_requirements,
        notes,
    }
}

/// Render a human-readable Markdown summary of a [`BlastRadiusReport`].
pub fn render_blast_radius_markdown(report: &BlastRadiusReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Blast Radius — `{}` (`{}`)\n",
        report.query, report.model
    );
    if !report.found {
        let _ = writeln!(out, "- **Status:** NOT FOUND");
        for note in &report.notes {
            let _ = writeln!(out, "- **Note:** {note}");
        }
        if !report.ambiguous_matches.is_empty() {
            let _ = writeln!(out, "\n## Ambiguous Matches\n");
            for m in &report.ambiguous_matches {
                let _ = writeln!(out, "- `{m}`");
            }
        }
        return out;
    }

    let req_id = report.req_id.as_deref().unwrap_or("—");
    let req_name = report.req_name.as_deref().unwrap_or("—");
    let pkg = report.package.as_deref().unwrap_or("—");
    let coupling = if report.design_coupled {
        "yes"
    } else {
        "no (paper satisfy)"
    };
    let _ = writeln!(
        out,
        "- **Requirement:** `{req_id}` (`{req_name}`) in `{pkg}`"
    );
    let _ = writeln!(out, "- **Design/Test Coupled:** **{coupling}**");
    let _ = writeln!(
        out,
        "- **Total Impacted Elements:** {}\n",
        report.total_impacted_elements
    );

    let write_list = |out: &mut String, heading: &str, items: &[String]| {
        if !items.is_empty() {
            let _ = writeln!(out, "## {heading}\n");
            for item in items {
                let _ = writeln!(out, "- `{item}`");
            }
            out.push('\n');
        }
    };

    write_list(&mut out, "Satisfied By", &report.satisfied_by);

    if !report.bound_attributes.is_empty() {
        let _ = writeln!(out, "## Bound Design Attributes\n");
        for b in &report.bound_attributes {
            let _ = writeln!(
                out,
                "- `{}`: `{}` = `{}`",
                b.part, b.req_attr, b.design_path
            );
        }
        out.push('\n');
    }
    if !report.budget_bindings.is_empty() {
        let _ = writeln!(out, "## Budget Bindings\n");
        for b in &report.budget_bindings {
            let _ = writeln!(
                out,
                "- `{}`: `{}` = `budget({})`",
                b.part, b.req_attr, b.role
            );
        }
        out.push('\n');
    }

    write_list(&mut out, "Budget Contributors", &report.budget_contributors);
    write_list(&mut out, "Refines (Upstream)", &report.refines_upstream);
    write_list(
        &mut out,
        "Refined By (Downstream)",
        &report.refined_by_downstream,
    );
    write_list(&mut out, "Verified By", &report.verified_by);
    write_list(&mut out, "Allocated Actions", &report.allocated_actions);

    if !report.connected_neighbors.is_empty() {
        let _ = writeln!(out, "## Connected Neighbors (1-Hop)\n");
        for c in &report.connected_neighbors {
            let _ = writeln!(
                out,
                "- `{}` (`{}`): `{}` -> `{}`",
                c.via_assembly, c.connection, c.from_part, c.to_part
            );
        }
        out.push('\n');
    }

    write_list(&mut out, "Allocated Peers", &report.allocated_peers);
    write_list(&mut out, "Affected State Machines", &report.affected_states);
    write_list(
        &mut out,
        "Affected Safety Artifacts",
        &report.affected_safety,
    );
    write_list(&mut out, "Affected Products", &report.affected_products);
    write_list(&mut out, "Logic Statements", &report.logic_statements);
    write_list(
        &mut out,
        "Logically Coupled Requirements",
        &report.logically_coupled_requirements,
    );

    if !report.notes.is_empty() {
        let _ = writeln!(out, "## Notes\n");
        for note in &report.notes {
            let _ = writeln!(out, "- {note}");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{
        BudgetRole, ConnectionKind, ConnectionUsage, FmeaEntry, PerformAction, PlMark,
        RefinementDependency, RequirementBinding, SafetyGoalMeta, StateUsage, VerifyStmt,
    };

    fn full_impact_model() -> Model {
        let pkg = Package {
            name: "BrakeSys".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-PARENT".to_string()),
                    name: "ParentSafetyReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-BRK-1".to_string()),
                    name: "BrakeLatencyReq".to_string(),
                    safety_goal: Some(SafetyGoalMeta {
                        asil: "AsilD".to_string(),
                        safe_state: "EngageMechBrake".to_string(),
                        ftti_ms: Some(10),
                    }),
                    refinements: vec![RefinementDependency {
                        client: "BrakeLatencyReq".to_string(),
                        supplier: "ParentSafetyReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-BRK-CHILD".to_string()),
                    name: "ActuatorStepReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "ActuatorStepReq".to_string(),
                        supplier: "REQ-BRK-1".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeControllerBase".to_string(),
                    is_abstract: true,
                    pl: Some(PlMark::new(PlRole::Module)),
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "BrakeLatencyReq".to_string(),
                        by: None,
                        bindings: vec![
                            RequirementBinding {
                                attribute: "actualLatencyS".to_string(),
                                value: Some("ecu.latency".to_string()),
                                total: None,
                            },
                            RequirementBinding {
                                attribute: "totalMassKg".to_string(),
                                value: None,
                                total: Some(BudgetRole::Mass),
                            },
                        ],
                    }],
                    performs: vec![PerformAction {
                        name: Some("brake".to_string()),
                        action_type: Some("ApplyBrakeTorque".to_string()),
                        ..Default::default()
                    }],
                    fmea: vec![FmeaEntry {
                        failure_mode: "OpenCircuit".to_string(),
                        effect: "LossOfBraking".to_string(),
                        severity: 10,
                        occurrence: 2,
                        detection: 2,
                        asil: Some("AsilD".to_string()),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeControllerPro".to_string(),
                    specializes: vec!["BrakeControllerBase".to_string()],
                    pl: Some(PlMark {
                        role: PlRole::ModuleVariant,
                        variant_of: Some("BrakeControllerBase".to_string()),
                        requires: Vec::new(),
                        excludes: Vec::new(),
                    }),
                    exhibit_states: vec![StateUsage {
                        name: "mode".to_string(),
                        type_name: Some("BrakeControllerMode".to_string()),
                        is_exhibit: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "WheelSensor".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "BrakeEcuHw".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "ChassisSubsystem".to_string(),
                    parts: vec![
                        PartUsage {
                            name: Some("ctrl".to_string()),
                            type_names: vec!["BrakeControllerPro".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("sensor".to_string()),
                            type_names: vec!["WheelSensor".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("ecuHw".to_string()),
                            type_names: vec!["BrakeEcuHw".to_string()],
                            ..Default::default()
                        },
                    ],
                    connections: vec![ConnectionUsage {
                        kind: ConnectionKind::Interface,
                        name: Some("sensorToCtrl".to_string()),
                        from: Some("sensor.out".to_string()),
                        to: Some("ctrl.in".to_string()),
                        ..Default::default()
                    }],
                    allocations: vec![AllocationUsage {
                        name: Some("ctrlToEcu".to_string()),
                        from: "ctrl".to_string(),
                        to: "ecuHw".to_string(),
                        doc: None,
                    }],
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "BrakeControllerMode".to_string(),
                    subject_type: Some("BrakeControllerPro".to_string()),
                    ..Default::default()
                }),
                PackageMember::StateDef(StateDef {
                    name: "ChassisSupervisorState".to_string(),
                    subject_type: Some("ChassisSubsystem".to_string()),
                    ..Default::default()
                }),
                PackageMember::VerificationDef(VerificationDef {
                    name: "VerifyBrakeLatencyHil".to_string(),
                    verifies: vec![VerifyStmt {
                        requirement: "REQ-BRK-1".to_string(),
                        by: None,
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "PlatformCore".to_string(),
                    pl: Some(PlMark::new(PlRole::Core)),
                    parts: vec![PartUsage {
                        name: Some("ctrl".to_string()),
                        type_names: vec!["BrakeControllerBase".to_string()],
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "SedanProduct".to_string(),
                    specializes: vec!["PlatformCore".to_string()],
                    pl: Some(PlMark::new(PlRole::Product)),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        Model::new(vec![pkg])
    }

    #[test]
    fn full_impact_graph_collects_direct_and_1hop_layers() {
        let model = full_impact_model();
        let report = compute_blast_radius("brake_sys", &model, "req-brk-1");
        assert!(report.found);
        assert_eq!(report.req_id.as_deref(), Some("REQ-BRK-1"));
        assert_eq!(report.req_name.as_deref(), Some("BrakeLatencyReq"));
        assert_eq!(report.package.as_deref(), Some("BrakeSys"));
        assert!(report.design_coupled);
        assert_eq!(report.satisfied_by, vec!["BrakeControllerBase"]);
        assert_eq!(
            report.bound_attributes,
            vec![BoundTarget {
                part: "BrakeControllerBase".to_string(),
                req_attr: "actualLatencyS".to_string(),
                design_path: "ecu.latency".to_string(),
            }]
        );
        assert_eq!(
            report.budget_bindings,
            vec![BudgetBinding {
                part: "BrakeControllerBase".to_string(),
                req_attr: "totalMassKg".to_string(),
                role: "mass".to_string(),
            }]
        );
        assert_eq!(report.refines_upstream, vec!["ParentSafetyReq"]);
        assert_eq!(report.refined_by_downstream, vec!["ActuatorStepReq"]);
        assert_eq!(report.verified_by, vec!["VerifyBrakeLatencyHil"]);
        assert_eq!(report.allocated_actions, vec!["ApplyBrakeTorque"]);
        assert_eq!(
            report.connected_neighbors,
            vec![ConnectedNeighbor {
                via_assembly: "ChassisSubsystem".to_string(),
                connection: "sensorToCtrl".to_string(),
                from_part: "WheelSensor".to_string(),
                to_part: "BrakeControllerPro".to_string(),
            }]
        );
        assert_eq!(report.allocated_peers, vec!["ctrl -> ecuHw"]);
        assert_eq!(
            report.affected_states,
            vec!["BrakeControllerMode", "ChassisSupervisorState"]
        );
        assert_eq!(
            report.affected_safety,
            vec![
                "FMEA(BrakeControllerBase::OpenCircuit) -> LossOfBraking [RPN=40]",
                "SafetyGoal(AsilD) [safe_state=EngageMechBrake]",
            ]
        );
        assert_eq!(report.affected_products, vec!["SedanProduct"]);
        assert!(report.total_impacted_elements >= 13);
        assert!(report.notes.is_empty());

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("REQ-BRK-1"));
        assert!(md.contains("SedanProduct"));
    }

    #[test]
    fn paper_satisfy_sets_design_coupled_false_with_note() {
        let pkg = Package {
            name: "PaperPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("P-001".to_string()),
                    name: "PaperReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Box".to_string(),
                    satisfies: vec![SatisfyStmt {
                        requirement: "PaperReq".to_string(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };
        let report = compute_blast_radius("paper", &Model::new(vec![pkg]), "PaperPkg::PaperReq");
        assert!(report.found);
        assert!(!report.design_coupled);
        assert_eq!(report.satisfied_by, vec!["Box"]);
        assert!(report.bound_attributes.is_empty());
        assert!(report.budget_bindings.is_empty());
        assert!(report.verified_by.is_empty());
        assert!(report.notes.iter().any(|n| n.contains("paper satisfy")));
    }

    #[test]
    fn unknown_requirement_returns_not_found() {
        let model = full_impact_model();
        let report = compute_blast_radius("brake_sys", &model, "DOES-NOT-EXIST");
        assert!(!report.found);
        assert!(!report.design_coupled);
        assert_eq!(report.total_impacted_elements, 0);
        assert_eq!(report.req_id, None);
        assert!(!report.notes.is_empty());
    }

    #[test]
    fn ambiguous_requirement_query_reports_all_candidates() {
        let pkg_a = Package {
            name: "PkgA".to_string(),
            members: vec![PackageMember::RequirementDef(RequirementDef {
                short_name: Some("REQ-A".to_string()),
                name: "PowerReq".to_string(),
                ..Default::default()
            })],
            ..Default::default()
        };
        let pkg_b = Package {
            name: "PkgB".to_string(),
            members: vec![PackageMember::RequirementDef(RequirementDef {
                short_name: Some("REQ-B".to_string()),
                name: "PowerReq".to_string(),
                ..Default::default()
            })],
            ..Default::default()
        };
        let model = Model::new(vec![pkg_a, pkg_b]);

        let amb = compute_blast_radius("amb_sys", &model, "PowerReq");
        assert!(!amb.found);
        assert_eq!(
            amb.ambiguous_matches,
            vec!["PkgA::PowerReq".to_string(), "PkgB::PowerReq".to_string()]
        );
        assert!(amb
            .notes
            .iter()
            .any(|n| n.contains("ambiguous requirement query `PowerReq`")));
        let md = render_blast_radius_markdown(&amb);
        assert!(md.contains("PkgA::PowerReq"));
        assert!(md.contains("PkgB::PowerReq"));

        let resolved = compute_blast_radius("amb_sys", &model, "PkgB::PowerReq");
        assert!(resolved.found);
        assert!(resolved.ambiguous_matches.is_empty());
        assert_eq!(resolved.package.as_deref(), Some("PkgB"));
        assert_eq!(resolved.req_id.as_deref(), Some("REQ-B"));
    }

    #[test]
    fn transitive_downstream_refinement_rolls_up_coupling_and_impacts() {
        let pkg = Package {
            name: "ChainPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-TOP".to_string()),
                    name: "TopReq".to_string(),
                    // Cycle edge back from LeafReq -> TopReq in downstream traversal
                    refinements: vec![RefinementDependency {
                        client: "TopReq".to_string(),
                        supplier: "LeafReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-MID".to_string()),
                    name: "MidReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "MidReq".to_string(),
                        supplier: "TopReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("REQ-LEAF".to_string()),
                    name: "LeafReq".to_string(),
                    refinements: vec![RefinementDependency {
                        client: "LeafReq".to_string(),
                        supplier: "MidReq".to_string(),
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Motor".to_string(),
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "LeafReq".to_string(),
                        by: None,
                        bindings: vec![RequirementBinding {
                            attribute: "actual".to_string(),
                            value: Some("self.power".to_string()),
                            total: None,
                        }],
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("chain", &Model::new(vec![pkg]), "TopReq");
        assert!(report.found);
        assert!(report.design_coupled);
        assert_eq!(
            report.refined_by_downstream,
            vec!["LeafReq".to_string(), "MidReq".to_string()]
        );
        assert_eq!(report.satisfied_by, vec!["Motor".to_string()]);
        assert_eq!(
            report.bound_attributes,
            vec![BoundTarget {
                part: "Motor".to_string(),
                req_attr: "actual".to_string(),
                design_path: "self.power".to_string(),
            }]
        );
    }

    #[test]
    fn budget_binding_expands_contributing_subparts() {
        use sysml_ir::AttributeUsage;

        let pkg = Package {
            name: "BudgetPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("MASS-1".to_string()),
                    name: "MassReq".to_string(),
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Motor".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("mass".to_string()),
                        value: Some("1.5".to_string()),
                        unit: Some("kg".to_string()),
                        budget_role: Some(BudgetRole::Mass),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Housing".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("mass".to_string()),
                        value: Some("0.8".to_string()),
                        unit: Some("kg".to_string()),
                        budget_role: Some(BudgetRole::Mass),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "Controller".to_string(),
                    attributes: vec![AttributeUsage {
                        name: Some("clockHz".to_string()),
                        value: Some("1000000".to_string()),
                        unit: Some("Hz".to_string()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                PackageMember::PartDef(PartDef {
                    name: "TopAssembly".to_string(),
                    parts: vec![
                        PartUsage {
                            name: Some("motor".to_string()),
                            type_names: vec!["Motor".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("housing".to_string()),
                            type_names: vec!["Housing".to_string()],
                            ..Default::default()
                        },
                        PartUsage {
                            name: Some("ctrl".to_string()),
                            type_names: vec!["Controller".to_string()],
                            ..Default::default()
                        },
                    ],
                    satisfies: vec![SatisfyStmt {
                        asserted: true,
                        is_typed: true,
                        name: None,
                        requirement: "MassReq".to_string(),
                        by: None,
                        bindings: vec![RequirementBinding {
                            attribute: "total_mass".to_string(),
                            value: None,
                            total: Some(BudgetRole::Mass),
                        }],
                    }],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("budget_sys", &Model::new(vec![pkg]), "MassReq");
        assert!(report.found);
        assert!(report.design_coupled);
        assert_eq!(
            report.budget_contributors,
            vec![
                "Housing.mass [mass]".to_string(),
                "Motor.mass [mass]".to_string(),
            ]
        );
        assert!(!report
            .budget_contributors
            .iter()
            .any(|c| c.contains("Controller")));
        assert!(report.total_impacted_elements >= 4);

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("## Budget Contributors"));
        assert!(md.contains("Motor.mass [mass]"));
        assert!(md.contains("Housing.mass [mass]"));
    }

    #[test]
    fn require_logic_couples_requirements_sharing_predicates_or_terms() {
        let pkg = Package {
            name: "LogicCouplingPkg".to_string(),
            members: vec![
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R1".to_string()),
                    name: "DogGetsIn".to_string(),
                    doc: Some("Logic: before(dog, window)".to_string()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R2".to_string()),
                    name: "CatStaysIn".to_string(),
                    doc: Some("Logic: before(window, cat)".to_string()),
                    ..Default::default()
                }),
                PackageMember::RequirementDef(RequirementDef {
                    short_name: Some("R3".to_string()),
                    name: "UnrelatedReq".to_string(),
                    doc: Some("Logic: optics(lens, opaque)".to_string()),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        };

        let report = compute_blast_radius("logic_sys", &Model::new(vec![pkg]), "R1");
        assert!(report.found);
        assert_eq!(
            report.logic_statements,
            vec!["before(dog, window)".to_string()]
        );
        assert_eq!(
            report.logically_coupled_requirements,
            vec!["R2 (CatStaysIn)".to_string()]
        );
        assert!(!report
            .logically_coupled_requirements
            .iter()
            .any(|r| r.contains("R3") || r.contains("UnrelatedReq")));
        assert_eq!(report.total_impacted_elements, 1);

        let md = render_blast_radius_markdown(&report);
        assert!(md.contains("## Logic Statements"));
        assert!(md.contains("before(dog, window)"));
        assert!(md.contains("## Logically Coupled Requirements"));
        assert!(md.contains("R2 (CatStaysIn)"));
    }
}
