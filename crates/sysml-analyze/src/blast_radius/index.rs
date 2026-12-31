//! What stands where in the model, and how a requirement or a part is found by its name.

use super::*;
use sysml_ir::names::path_names;
use sysml_ir::Derivation;

/// The type of each requirement, by the name that it is used under.
pub(super) type Names = BTreeMap<String, String>;

#[derive(Default)]
pub(super) struct IndexedModel<'a> {
    pub(super) reqs: Vec<Requirement<'a>>,
    /// By everything that a requirement can be called: its places in `reqs`.
    req_names: BTreeMap<String, Vec<usize>>,
    /// By its place in `reqs`: the requirements that refine or specialize it.
    pub(super) refined_by: Vec<BTreeSet<usize>>,
    pub(super) part_defs: Vec<(String, String, &'a PartDef)>,
    pub(super) part_defs_by_name: BTreeMap<String, &'a PartDef>,
    pub(super) verification_defs: Vec<(String, String, &'a VerificationDef)>,
    pub(super) state_defs: Vec<(String, String, &'a StateDef)>,
    pub(super) pkg_req_usages: Vec<(String, &'a RequirementUsage)>,
    pub(super) pkg_part_usages: Vec<(String, &'a PartUsage)>,
    pub(super) pkg_satisfies: Vec<(String, &'a SatisfyStmt)>,
    pub(super) pkg_allocations: Vec<(String, &'a AllocationUsage)>,
    derivations: Vec<(String, &'a Derivation)>,
    /// `not satisfy`, with the package that it is in.
    denied: Vec<(String, &'a SatisfyStmt)>,
    pub(super) pkg_usage_maps: BTreeMap<String, Names>,
    pub(super) global_usage_map: BTreeMap<String, String>,
}

pub(super) fn index_model(model: &Model) -> IndexedModel<'_> {
    let mut idx = IndexedModel::default();
    for pkg in &model.packages {
        walk_pkg(pkg, "", &mut idx);
    }
    for (i, req) in idx.reqs.iter().enumerate() {
        for name in req.names() {
            idx.req_names.entry(name).or_default().push(i);
        }
    }
    idx.refined_by = refined_by(&idx);
    idx
}

fn refined_by(idx: &IndexedModel<'_>) -> Vec<BTreeSet<usize>> {
    let mut out = vec![BTreeSet::new(); idx.reqs.len()];
    for (i, req) in idx.reqs.iter().enumerate() {
        let names = &idx.pkg_usage_maps[&req.qpkg];
        let suppliers = req.def.refinements.iter().map(|r| r.supplier.as_str());
        for general in suppliers.chain(req.def.specializes.iter().map(|s| s.as_ref())) {
            for refined in idx.meant_by(general, names) {
                out[refined].insert(i);
            }
        }
    }
    for (qpkg, d) in &idx.derivations {
        let meant = |name: &String| idx.meant_by(name, &idx.pkg_usage_maps[qpkg]);
        for original in meant(&d.original) {
            out[original].extend(d.derived.iter().flat_map(meant).filter(|i| *i != original));
        }
    }
    out
}

impl IndexedModel<'_> {
    /// What `number` is derived from, by the `#derivation connection`s.
    pub(super) fn originals(&self, number: usize) -> Vec<String> {
        let is_of = |(qpkg, d): &&(String, &Derivation)| {
            let names = &self.pkg_usage_maps[qpkg];
            let mut derived = d.derived.iter().flat_map(|r| self.meant_by(r, names));
            derived.any(|i| i == number)
        };
        let its = self.derivations.iter().filter(is_of);
        its.map(|(_, d)| d.original.clone()).collect()
    }

    /// The requirements that something says not to satisfy.
    pub(super) fn denied(&self) -> BTreeSet<usize> {
        let meant = |(qpkg, s): &(String, &SatisfyStmt)| {
            let names = &self.pkg_usage_maps[qpkg];
            self.meant_by(&s.requirement, names).collect::<Vec<_>>()
        };
        self.denied.iter().flat_map(meant).collect()
    }

    /// The places in `reqs` of what `reference` means where the usages `names` can be seen: a
    /// requirement of that name, or the type of a usage of that name.
    pub(super) fn meant_by(
        &self,
        reference: &str,
        names: &Names,
    ) -> impl Iterator<Item = usize> + '_ {
        let reference = reference.trim();
        let is_path = reference.contains("::");
        let usage = last_bare(reference);
        let of_usage = || {
            names
                .get(usage)
                .or_else(|| self.global_usage_map.get(usage))
        };
        let of_usage = (!is_path).then(of_usage).flatten();
        let named = |name: &str| {
            let name = name.trim();
            let key = if name.contains("::") {
                name
            } else {
                last_bare(name)
            };
            self.req_names.get(key).into_iter().flatten().copied()
        };
        let direct = named(reference);
        direct.chain(of_usage.map(|ty| named(ty)).into_iter().flatten())
    }
}

pub(super) fn record_req_usage_map(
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

/// The requirement usages of `pkg`, by name, and the type of each.
fn usage_map(pkg: &Package, idx: &mut IndexedModel<'_>) -> BTreeMap<String, String> {
    let mut pkg_map = BTreeMap::new();
    for m in &pkg.members {
        let usages = match m {
            PackageMember::RequirementUsage(ru) => std::slice::from_ref(ru),
            PackageMember::RequirementDef(r) => &r.nested_requirements,
            _ => &[],
        };
        for ru in usages {
            record_req_usage_map(ru, &mut pkg_map, &mut idx.global_usage_map);
        }
    }
    pkg_map
}

fn walk_pkg<'a>(pkg: &'a Package, prefix: &str, idx: &mut IndexedModel<'a>) {
    if pkg.comes_with_the_tool() {
        return;
    }
    let qpkg = match prefix {
        "" => pkg.name.clone(),
        _ => format!("{prefix}::{}", pkg.name),
    };
    let pkg_map = usage_map(pkg, idx);
    idx.pkg_usage_maps.insert(qpkg.clone(), pkg_map);

    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => walk_pkg(sub, &qpkg, idx),
            PackageMember::RequirementDef(r) => {
                idx.reqs.push(Requirement {
                    pkg_name: pkg.name.clone(),
                    qpkg: qpkg.clone(),
                    def: r,
                });
            }
            PackageMember::PartDef(p) => {
                idx.part_defs.push((pkg.name.clone(), qpkg.clone(), p));
                let denied = p.not_satisfied.iter();
                idx.denied.extend(denied.map(|s| (qpkg.clone(), s)));
                idx.part_defs_by_name.entry(p.name.clone()).or_insert(p);
                for ru in &p.requirements {
                    record_req_usage_map(ru, &mut BTreeMap::new(), &mut idx.global_usage_map);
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
                let denied = pu.not_satisfied.iter();
                idx.denied.extend(denied.map(|s| (qpkg.clone(), s)));
            }
            PackageMember::Satisfy(s) => {
                idx.pkg_satisfies.push((qpkg.clone(), s));
            }
            PackageMember::NotSatisfy(s) => idx.denied.push((qpkg.clone(), s)),
            PackageMember::Derivation(d) => idx.derivations.push((qpkg.clone(), d)),
            PackageMember::Allocation(a) => {
                idx.pkg_allocations.push((qpkg.clone(), a));
            }
            _ => {}
        }
    }
}

pub(super) struct Requirement<'a> {
    pkg_name: String,
    pub(super) qpkg: String,
    pub(super) def: &'a RequirementDef,
}

impl Requirement<'_> {
    pub(super) fn key(&self) -> String {
        format!("{}::{}", self.qpkg, self.def.name)
    }

    /// Its name and its short name, alone and after the package.
    fn names(&self) -> BTreeSet<String> {
        let name = &self.def.name;
        let mut out = BTreeSet::from([name.clone()]);
        for pkg in [&self.qpkg, &self.pkg_name] {
            out.insert(format!("{pkg}::{name}"));
            if let Some(short) = &self.def.short_name {
                out.insert(short.clone());
                out.insert(format!("{pkg}::{short}"));
                out.insert(format!("{pkg}::'{short}'"));
            }
        }
        out
    }

    /// Whether a user means it by `query`; upper and lower case are the same.
    fn is_called(&self, query: &str) -> bool {
        let is_query = |name: &str| name.eq_ignore_ascii_case(query);
        let packages = [&self.qpkg, &self.pkg_name];
        let mut names = [self.def.name.as_str(), written(&self.def.name)].into_iter();
        let short = self.def.short_name.as_deref();
        short.is_some_and(|s| is_query(s) || s.eq_ignore_ascii_case(query.trim_matches('\'')))
            || names.any(|name| {
                is_query(name)
                    || packages
                        .iter()
                        .any(|pkg| is_query(&format!("{pkg}::{name}")))
            })
    }
}

/// The places in `reqs` of the requirements that a user can mean by `query`.
pub(super) fn find_target_reqs(idx: &IndexedModel<'_>, query: &str) -> Vec<usize> {
    let reqs = idx.reqs.iter().enumerate();
    let called = reqs.filter(|(_, r)| r.is_called(query.trim()));
    called.map(|(i, _)| i).collect()
}

pub(super) fn child_usage_to_type(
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

/// The definition of the last part of `path` that is known, starting in `start_part`: `self.b.cell`.
pub(super) fn resolve_part_path_to_def(
    start_part: Option<&PartDef>,
    path: &str,
    part_defs_by_name: &BTreeMap<String, &PartDef>,
) -> Option<String> {
    let start = start_part.map(|p| p.name.clone());
    let path = path.trim();
    let path = path.strip_prefix("self.").unwrap_or(path);
    let known = |name: &str| part_defs_by_name.get(last_bare(name)).copied();
    let mut reached = None;
    let mut def = start_part;
    for part in path_names(path) {
        let Some(owner) = def else { break };
        let of_owner = child_usage_to_type(owner, part_defs_by_name).remove(part);
        let Some(ty) = of_owner.or_else(|| known(part).map(|p| p.name.clone())) else {
            break;
        };
        def = known(&ty);
        reached = Some(ty);
    }
    reached
        .or_else(|| known(path).map(|p| p.name.clone()))
        .or(start)
}
