//! What the changed parts touch: neighbours, assemblies, states, safety, products, budgets.

use super::index::*;
use super::*;

/// The parts that a change of the requirement reaches.
pub(super) struct Reach<'a> {
    idx: &'a IndexedModel<'a>,
    /// The definitions that satisfy it, and those that specialize them.
    part_defs: BTreeSet<String>,
    /// The definitions that have one of `part_defs` in them, at any depth.
    assemblies: BTreeSet<String>,
    /// The type of each part of a package.
    part_types: &'a Names,
}

impl<'a> Reach<'a> {
    pub(super) fn new(
        idx: &'a IndexedModel<'a>,
        satisfying: &BTreeSet<String>,
        part_types: &'a Names,
    ) -> Self {
        let defs = idx.part_defs.iter().map(|(_, _, p)| *p);
        let part_defs = defs
            .filter(|p| specializes_any(p, satisfying, &idx.part_defs_by_name))
            .map(|p| p.name.clone())
            .collect();
        Self {
            assemblies: assemblies(idx, &part_defs),
            idx,
            part_defs,
            part_types,
        }
    }

    fn parts(&self) -> impl Iterator<Item = &'a PartDef> + '_ {
        let defs = &self.idx.part_defs_by_name;
        self.part_defs
            .iter()
            .filter_map(|name| defs.get(name).copied())
    }

    pub(super) fn actions(&self) -> BTreeSet<String> {
        let action = |a: &PerformAction| {
            let ty = a.action_type.as_deref().map(last_bare);
            ty.or_else(|| a.references.as_deref().map(last_bare))
                .or(a.name.as_deref())
                .map(str::to_string)
        };
        self.parts()
            .flat_map(|p| p.performs.iter().filter_map(action))
            .collect()
    }

    /// The parts at the other end of a connection or a flow.
    pub(super) fn neighbors(&self) -> BTreeSet<ConnectedNeighbor> {
        let mut out = BTreeSet::new();
        for (_, _, assembly) in &self.idx.part_defs {
            let types = child_usage_to_type(assembly, &self.idx.part_defs_by_name);
            let mut link = |name: Option<&str>, from: &str, to: &str| {
                let part = |end: &str| {
                    let root = end.split('.').next().unwrap_or(end).trim();
                    (types.get(root).cloned(), root.to_string())
                };
                let (from_part, to_part) = (part(from), part(to));
                let is_reached = |(ty, _): &(Option<String>, String)| {
                    ty.as_ref().is_some_and(|t| self.part_defs.contains(t))
                };
                if is_reached(&from_part) || is_reached(&to_part) {
                    out.insert(ConnectedNeighbor {
                        via_assembly: assembly.name.clone(),
                        connection: name.map_or(format!("{from}->{to}"), str::to_string),
                        from_part: from_part.0.unwrap_or(from_part.1),
                        to_part: to_part.0.unwrap_or(to_part.1),
                    });
                }
            };
            for c in &assembly.connections {
                let name = c.name.as_deref().or(c.type_name.as_deref().map(last_bare));
                c.pairs().for_each(|(from, to)| link(name, from, to));
            }
            for f in &assembly.flows {
                let ty = f.item_type.as_deref().or(f.type_name.as_deref());
                let name = f.name.as_deref().or(ty.map(last_bare));
                if let (Some(from), Some(to)) = (&f.from, &f.to) {
                    link(name, from, to);
                }
            }
        }
        out
    }

    pub(super) fn allocations(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut add = |a: &AllocationUsage, types: &Names| {
            if [&a.from, &a.to]
                .into_iter()
                .any(|end| self.has_end(end, types))
            {
                out.insert(format!("{} -> {}", a.from, a.to));
            }
        };
        for (_, _, assembly) in &self.idx.part_defs {
            let types = child_usage_to_type(assembly, &self.idx.part_defs_by_name);
            assembly.allocations.iter().for_each(|a| add(a, &types));
        }
        for (_, a) in &self.idx.pkg_allocations {
            add(a, self.part_types);
        }
        out
    }

    /// Whether a part on the path `end` is one of the changed ones.
    fn has_end(&self, end: &str, types: &Names) -> bool {
        let end = end.trim();
        let mut path = end.split('.').map(str::trim);
        let root = path.next().unwrap_or_default();
        if self.part_defs.contains(last_bare(end)) || self.part_defs.contains(root) {
            return true;
        }
        let mut ty = types.get(root).cloned();
        while let Some(name) = ty {
            if self.part_defs.contains(&name) {
                return true;
            }
            let defs = &self.idx.part_defs_by_name;
            ty = path.next().and_then(|part| {
                let types = child_usage_to_type(defs.get(&name)?, defs);
                types.get(part).cloned()
            });
        }
        false
    }

    pub(super) fn states(&self) -> BTreeSet<String> {
        let is_about = |ty: &str| self.part_defs.contains(ty) || self.assemblies.contains(ty);
        let machines = self.idx.state_defs.iter().map(|(_, _, s)| *s);
        let mut out: BTreeSet<String> = machines
            .filter(|s| {
                s.subject_type
                    .as_deref()
                    .map(last_bare)
                    .is_some_and(is_about)
            })
            .map(|s| s.name.clone())
            .collect();
        for s in self.parts().flat_map(|p| &p.exhibit_states) {
            let ty = s.type_name.as_deref().map(last_bare);
            out.insert(ty.unwrap_or(&s.name).to_string());
        }
        out
    }

    pub(super) fn safety(&self, requirement: &RequirementDef) -> BTreeSet<String> {
        let goal = requirement.safety_goal.iter();
        let goal = goal.map(|g| format!("SafetyGoal({}) [safe_state={}]", g.asil, g.safe_state));
        let failures = self.parts().flat_map(|p| {
            p.fmea.iter().map(|f| {
                let (name, mode, rpn) = (&p.name, &f.failure_mode, f.rpn());
                format!("FMEA({name}::{mode}) -> {} [RPN={rpn}]", f.effect)
            })
        });
        goal.chain(failures).collect()
    }

    pub(super) fn products(&self, model: &Model) -> BTreeSet<String> {
        let line = PlIndex::new(model);
        if !line.is_product_line() {
            return BTreeSet::new();
        }
        let has = |name: &str| self.part_defs.contains(name);
        let is_reached =
            |product: &PartDef| {
                has(&product.name)
                    || line.core_of(&product.name).is_some_and(|core| has(&core))
                    || line
                        .selected_features(product)
                        .iter()
                        .any(|f| has(f) || has(&line.root_feature(f)))
                    || line.resolve(&product.name).0.iter().any(|u| {
                        has(&u.ty) || self.assemblies.contains(&u.ty) || has(&u.declared_in)
                    })
            };
        let products = line.with_role(PlRole::Product).into_iter();
        products
            .filter(|p| is_reached(p))
            .map(|p| p.name.clone())
            .collect()
    }

    /// The attributes that a bound total adds up.
    pub(super) fn budgets(
        &self,
        model: &Model,
        bindings: &BTreeSet<BudgetBinding>,
    ) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if bindings.is_empty() {
            return out;
        }
        let roles = RoleIndex::new(model);
        let defs = &self.idx.part_defs_by_name;
        for binding in bindings {
            let part = last_bare(&binding.part);
            let of_usage = || defs.get(self.part_types.get(part)?);
            let root = defs.get(part).or_else(of_usage);
            let role = BudgetRole::parse(&binding.role).filter(|r| *r != BudgetRole::None);
            if let (Some(root), Some(role)) = (root, role) {
                let names = contributors(&roles, defs, root, role);
                out.extend(names.map(|name| format!("{name} [{}]", binding.role)));
            }
        }
        out
    }
}

/// `Part.attribute` for each attribute of the role in `root` and the parts below it.
fn contributors<'a>(
    roles: &'a RoleIndex<'a>,
    defs: &BTreeMap<String, &'a PartDef>,
    root: &'a PartDef,
    role: BudgetRole,
) -> impl Iterator<Item = String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![(root, Vec::new())];
    while let Some((def, overlays)) = stack.pop() {
        if !seen.insert(&def.name) {
            continue;
        }
        let own = roles.effective_attributes(def);
        for a in roles.overlay_attributes(own, &overlays, &def.name) {
            let has_value = !matches!(a.value, AttrValue::Absent);
            let is_open = !def.is_abstract && a.declared_in == def.name;
            if !a.is_evidence && a.role == Some(role) && (has_value || is_open) {
                out.push(format!("{}.{}", def.name, a.key));
            }
        }
        for part in roles.effective_parts(def) {
            let def_of = |t: &str| defs.get(last_bare(t)).copied().or_else(|| roles.get(t));
            let child = part.type_name.as_deref().and_then(def_of);
            if let Some(child) = child.filter(|_| !part.is_ref) {
                stack.push((child, part.attributes));
            }
        }
    }
    out.into_iter()
}

/// The definitions that have one of `parts` in them, at any depth.
fn assemblies(idx: &IndexedModel<'_>, parts: &BTreeSet<String>) -> BTreeSet<String> {
    let mut owners: BTreeMap<String, BTreeSet<&String>> = BTreeMap::new();
    for (_, _, assembly) in &idx.part_defs {
        for ty in child_usage_to_type(assembly, &idx.part_defs_by_name).into_values() {
            owners.entry(ty).or_default().insert(&assembly.name);
        }
    }
    let mut out = BTreeSet::new();
    let mut queue: Vec<&String> = parts.iter().collect();
    while let Some(part) = queue.pop() {
        for owner in owners.get(part).into_iter().flatten() {
            if out.insert((*owner).clone()) && !parts.contains(*owner) {
                queue.push(owner);
            }
        }
    }
    out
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
