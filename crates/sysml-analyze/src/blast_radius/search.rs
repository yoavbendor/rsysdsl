//! The parts, bindings and tests that a requirement leads to.

use super::index::*;
use super::*;

/// What was found to belong to the requirement.
#[derive(Default)]
pub(super) struct Hits {
    pub(super) satisfied_by: BTreeSet<String>,
    /// The part definitions behind `satisfied_by`.
    pub(super) part_defs: BTreeSet<String>,
    pub(super) bound_attributes: BTreeSet<BoundTarget>,
    pub(super) budget_bindings: BTreeSet<BudgetBinding>,
    pub(super) verified_by: BTreeSet<String>,
}

impl Hits {
    fn satisfied(&mut self, s: &SatisfyStmt, part: &str, part_def: Option<String>) {
        self.satisfied_by.insert(part.to_string());
        self.part_defs.extend(part_def);
        for b in &s.bindings {
            let (part, req_attr) = (part.to_string(), b.attribute.clone());
            if let Some(value) = &b.value {
                self.bound_attributes.insert(BoundTarget {
                    part: part.clone(),
                    req_attr: req_attr.clone(),
                    design_path: value.to_string(),
                });
            }
            if let Some(role) = &b.total {
                let role = role.as_str().to_string();
                self.budget_bindings.insert(BudgetBinding {
                    part,
                    req_attr,
                    role,
                });
            }
        }
    }
}

struct Search<'a> {
    idx: &'a IndexedModel<'a>,
    /// The requirement and those that refine it.
    targets: &'a [TargetReq<'a>],
    hits: Hits,
}

/// Looks for the requirements `targets` in every part, requirement and test.
pub(super) fn search(
    idx: &IndexedModel<'_>,
    targets: &[TargetReq<'_>],
    part_types: &Names,
) -> Hits {
    let hits = Hits::default();
    let mut search = Search { idx, targets, hits };
    let names_in = |qpkg: &str| idx.pkg_usage_maps.get(qpkg).cloned().unwrap_or_default();
    for (_, qpkg, p) in &idx.part_defs {
        search.part_def(p, names_in(qpkg));
    }
    for (qpkg, pu) in &idx.pkg_part_usages {
        search.part_usage(pu, None, names_in(qpkg));
    }
    for (qpkg, ru) in &idx.pkg_req_usages {
        search.requirement(ru, None, &ru.name, names_in(qpkg));
    }
    for (qpkg, s) in &idx.pkg_satisfies {
        if search.is_target(&s.requirement, &names_in(qpkg)) {
            let part_def = s.by.as_deref().and_then(|by| part_of(by, idx, part_types));
            let label = s.by.as_deref().unwrap_or(last(qpkg));
            search.hits.satisfied(s, label, part_def);
        }
    }
    for (_, qpkg, vd) in &idx.verification_defs {
        let names = names_in(qpkg);
        let is_target = |v: &VerifyStmt| search.is_target(&v.requirement, &names);
        if vd.verifies.iter().any(is_target) {
            search.hits.verified_by.insert(vd.name.clone());
        }
    }
    search.hits
}

/// The definition of the part `by` of a package: `rover.power`.
fn part_of(by: &str, idx: &IndexedModel<'_>, part_types: &Names) -> Option<String> {
    let defs = &idx.part_defs_by_name;
    let root = by.split('.').next().unwrap_or(by).trim();
    let Some(ty) = part_types.get(root) else {
        return resolve_part_path_to_def(None, by, defs);
    };
    let rest = by.strip_prefix(root).unwrap_or("").trim_start_matches('.');
    if rest.is_empty() {
        return Some(ty.clone());
    }
    resolve_part_path_to_def(defs.get(ty).copied(), rest, defs)
}

fn add_names(list: &[RequirementUsage], names: &mut Names) {
    for ru in list {
        record_req_usage_map(ru, names, &mut BTreeMap::new());
    }
}

impl Search<'_> {
    fn is_target(&self, requirement: &str, names: &Names) -> bool {
        let everywhere = &self.idx.global_usage_map;
        let mut targets = self.targets.iter();
        targets.any(|t| t.matches_ref(requirement, names, everywhere))
    }

    /// `part` is the name to show when the statement does not say `by`; `owner` is where a path
    /// after `by` starts.
    fn satisfies(
        &mut self,
        list: &[SatisfyStmt],
        part: &str,
        owner: Option<&PartDef>,
        names: &Names,
    ) {
        for s in list {
            if !self.is_target(&s.requirement, names) {
                continue;
            }
            let defs = &self.idx.part_defs_by_name;
            let by = s.by.as_deref();
            let part_def = by
                .and_then(|by| resolve_part_path_to_def(owner, by, defs))
                .or_else(|| owner.map(|p| p.name.clone()));
            self.hits.satisfied(s, by.unwrap_or(part), part_def);
        }
    }

    fn verifies(&mut self, list: &[VerifyStmt], owner: &str, names: &Names) {
        for v in list {
            if self.is_target(&v.requirement, names) {
                let by = v.by.as_deref().unwrap_or(owner);
                self.hits.verified_by.insert(by.to_string());
            }
        }
    }

    fn part_def(&mut self, p: &PartDef, mut names: Names) {
        add_names(&p.requirements, &mut names);
        self.satisfies(&p.satisfies, &p.name, Some(p), &names);
        self.verifies(&p.verifies, &p.name, &names);
        for ru in &p.requirements {
            self.requirement(ru, Some(p), &p.name, names.clone());
        }
        for pu in &p.parts {
            self.part_usage(pu, Some(p), names.clone());
        }
    }

    fn part_usage(&mut self, pu: &PartUsage, owner: Option<&PartDef>, mut names: Names) {
        add_names(&pu.requirements, &mut names);
        let defs = &self.idx.part_defs_by_name;
        let ty = pu.type_names.first();
        let owner = ty.and_then(|t| defs.get(last_bare(t)).copied()).or(owner);
        let of_owner = owner.map(|p| p.name.as_str());
        let label = pu.name.as_deref().or(of_owner).unwrap_or_default();
        self.satisfies(&pu.satisfies, label, owner, &names);
        for ru in &pu.requirements {
            self.requirement(ru, owner, label, names.clone());
        }
        for nested in &pu.nested_parts {
            self.part_usage(nested, owner, names.clone());
        }
    }

    fn requirement(
        &mut self,
        ru: &RequirementUsage,
        owner: Option<&PartDef>,
        part: &str,
        mut names: Names,
    ) {
        add_names(&ru.nested_requirements, &mut names);
        self.satisfies(&ru.satisfies, part, owner, &names);
        self.verifies(&ru.verifies, &ru.name, &names);
        for nested in &ru.nested_requirements {
            self.requirement(nested, owner, &nested.name, names.clone());
        }
    }
}
