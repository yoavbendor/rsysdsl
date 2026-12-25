//! What stands where in the model, and how a requirement or a part is found by its name.

use super::*;

/// The type of each requirement, by the name that it is used under.
pub(super) type Names = BTreeMap<String, String>;

#[derive(Default)]
pub(super) struct IndexedModel<'a> {
    pub(super) req_defs: Vec<(String, String, &'a RequirementDef)>,
    pub(super) part_defs: Vec<(String, String, &'a PartDef)>,
    pub(super) part_defs_by_name: BTreeMap<String, &'a PartDef>,
    pub(super) verification_defs: Vec<(String, String, &'a VerificationDef)>,
    pub(super) state_defs: Vec<(String, String, &'a StateDef)>,
    pub(super) pkg_req_usages: Vec<(String, &'a RequirementUsage)>,
    pub(super) pkg_part_usages: Vec<(String, &'a PartUsage)>,
    pub(super) pkg_satisfies: Vec<(String, &'a SatisfyStmt)>,
    pub(super) pkg_allocations: Vec<(String, &'a AllocationUsage)>,
    pub(super) pkg_usage_maps: BTreeMap<String, Names>,
    pub(super) global_usage_map: BTreeMap<String, String>,
}

pub(super) fn index_model(model: &Model) -> IndexedModel<'_> {
    let mut idx = IndexedModel::default();
    for pkg in &model.packages {
        walk_pkg(pkg, "", &mut idx);
    }
    idx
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

fn walk_pkg<'a>(pkg: &'a Package, prefix: &str, idx: &mut IndexedModel<'a>) {
    if pkg.comes_with_the_tool() {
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
pub(super) struct TargetReq<'a> {
    pub(super) pkg_name: &'a str,
    pub(super) qpkg: &'a str,
    pub(super) def: &'a RequirementDef,
}

impl<'a> TargetReq<'a> {
    pub(super) fn key(&self) -> String {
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

    pub(super) fn matches_ref(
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

pub(super) fn find_target_reqs<'a>(idx: &'a IndexedModel<'a>, query: &str) -> Vec<TargetReq<'a>> {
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

pub(super) fn resolve_part_path_to_def(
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
