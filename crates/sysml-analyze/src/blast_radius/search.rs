//! The parts, bindings and tests that a requirement leads to.

use super::index::*;
use super::*;
use std::borrow::Cow;
use sysml_ir::names::{as_path_name, path_names, path_root};

/// What was found to belong to the requirement.
#[derive(Default)]
pub(super) struct Hits {
    pub(super) satisfied_by: BTreeSet<String>,
    /// The part definitions behind `satisfied_by`.
    pub(super) part_defs: BTreeSet<String>,
    pub(super) bound_attributes: BTreeSet<BoundTarget>,
    pub(super) budget_bindings: BTreeSet<BudgetBinding>,
    pub(super) verified_by: BTreeSet<String>,
    /// The requirements that something says it satisfies.
    pub(super) satisfied: BTreeSet<usize>,
    /// The requirements that a test verifies or that get a value of the design.
    pub(super) coupled: BTreeSet<usize>,
}

impl Hits {
    /// Each of `found` with what the requirement reads of its subject.
    fn add_satisfy(
        &mut self,
        found: &[usize],
        reqs: &[Requirement<'_>],
        s: &SatisfyStmt,
        part: &str,
        part_def: Option<String>,
    ) {
        self.satisfied.extend(found);
        if s.bindings
            .iter()
            .any(|b| b.value.is_some() || b.total.is_some())
        {
            self.coupled.extend(found);
        }
        self.satisfied_by.insert(part.to_string());
        self.part_defs.extend(part_def);
        for &i in found {
            let read = reqs[i].def.reads_of_subject();
            if !read.is_empty() {
                self.coupled.insert(i);
            }
            let bound = read.into_iter().map(|design_path| BoundTarget {
                part: part.to_string(),
                req_attr: design_path.clone(),
                design_path,
            });
            self.bound_attributes.extend(bound);
        }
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

struct Search<'a, F> {
    idx: &'a IndexedModel<'a>,
    is_target: F,
    hits: Hits,
}

/// Looks for the requirements at the places `is_target` in every part, requirement and test.
pub(super) fn search(
    idx: &IndexedModel<'_>,
    is_target: impl Fn(usize) -> bool,
    part_types: &Names,
) -> Hits {
    let hits = Hits::default();
    let mut search = Search {
        idx,
        is_target,
        hits,
    };
    let names_in = |qpkg: &str| &idx.pkg_usage_maps[qpkg];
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
        let found = search.found(&s.requirement, names_in(qpkg));
        if !found.is_empty() {
            let part_def = s.by.as_deref().and_then(|by| part_of(by, idx, part_types));
            let label = s.by.as_deref().unwrap_or(last(qpkg));
            search
                .hits
                .add_satisfy(&found, &idx.reqs, s, label, part_def);
        }
    }
    for (_, qpkg, vd) in &idx.verification_defs {
        for v in &vd.verifies {
            search.verified(&v.requirement, &vd.name, names_in(qpkg));
        }
    }
    search.hits
}

/// The definition of the part `by` of a package: `rover.power`.
fn part_of(by: &str, idx: &IndexedModel<'_>, part_types: &Names) -> Option<String> {
    let defs = &idx.part_defs_by_name;
    let Some(ty) = part_types.get(path_root(by)) else {
        return resolve_part_path_to_def(None, by, defs);
    };
    let rest: Vec<_> = path_names(by)[1..]
        .iter()
        .map(|n| as_path_name(n))
        .collect();
    match rest.is_empty() {
        true => Some(ty.clone()),
        false => resolve_part_path_to_def(defs.get(ty).copied(), &rest.join("."), defs),
    }
}

/// `names` with those of the usages in `list`.
fn with_names<'n>(list: &[RequirementUsage], names: &'n Names) -> Cow<'n, Names> {
    let mut names = Cow::Borrowed(names);
    for ru in list {
        record_req_usage_map(ru, names.to_mut(), &mut BTreeMap::new());
    }
    names
}

impl<F: Fn(usize) -> bool> Search<'_, F> {
    /// The targets that `requirement` means.
    fn found(&self, requirement: &str, names: &Names) -> Vec<usize> {
        let meant = self.idx.meant_by(requirement, names);
        meant.filter(|i| (self.is_target)(*i)).collect()
    }

    fn verified(&mut self, requirement: &str, by: &str, names: &Names) {
        let found = self.found(requirement, names);
        if !found.is_empty() {
            self.hits.coupled.extend(found);
            self.hits.verified_by.insert(by.to_string());
        }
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
            let found = self.found(&s.requirement, names);
            if found.is_empty() {
                continue;
            }
            let defs = &self.idx.part_defs_by_name;
            let by = s.by.as_deref();
            let part_def = by
                .and_then(|by| resolve_part_path_to_def(owner, by, defs))
                .or_else(|| owner.map(|p| p.name.clone()));
            self.hits
                .add_satisfy(&found, &self.idx.reqs, s, by.unwrap_or(part), part_def);
        }
    }

    fn verifies(&mut self, list: &[VerifyStmt], owner: &str, names: &Names) {
        for v in list {
            self.verified(&v.requirement, v.by.as_deref().unwrap_or(owner), names);
        }
    }

    fn part_def(&mut self, p: &PartDef, names: &Names) {
        let names = with_names(&p.requirements, names);
        self.satisfies(&p.satisfies, &p.name, Some(p), &names);
        self.verifies(&p.verifies, &p.name, &names);
        for ru in &p.requirements {
            self.requirement(ru, Some(p), &p.name, &names);
        }
        for pu in &p.parts {
            self.part_usage(pu, Some(p), &names);
        }
    }

    fn part_usage(&mut self, pu: &PartUsage, owner: Option<&PartDef>, names: &Names) {
        let names = with_names(&pu.requirements, names);
        let defs = &self.idx.part_defs_by_name;
        let ty = pu.type_names.first();
        let owner = ty.and_then(|t| defs.get(last_bare(t)).copied()).or(owner);
        let of_owner = owner.map(|p| p.name.as_str());
        let label = pu.name.as_deref().or(of_owner).unwrap_or_default();
        self.satisfies(&pu.satisfies, label, owner, &names);
        for ru in &pu.requirements {
            self.requirement(ru, owner, label, &names);
        }
        for nested in &pu.nested_parts {
            self.part_usage(nested, owner, &names);
        }
    }

    fn requirement(
        &mut self,
        ru: &RequirementUsage,
        owner: Option<&PartDef>,
        part: &str,
        names: &Names,
    ) {
        let names = with_names(&ru.nested_requirements, names);
        self.satisfies(&ru.satisfies, part, owner, &names);
        self.verifies(&ru.verifies, &ru.name, &names);
        for nested in &ru.nested_requirements {
            self.requirement(nested, owner, &nested.name, &names);
        }
    }
}
