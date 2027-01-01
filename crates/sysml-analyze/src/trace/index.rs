//! What the trace table looks up in a model: its requirements, what satisfies them, and what the parts do.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::{last_bare, path_names};
use sysml_ir::{
    Package, PackageMember, PartDef, PartUsage, PerformAction, RequirementDef, RequirementUsage,
    SatisfyStmt,
};

#[derive(Default)]
pub(super) struct Index<'a> {
    /// Each with its package.
    pub reqs: Vec<(String, &'a RequirementDef)>,
    pub parts: BTreeMap<String, &'a PartDef>,
    /// The parts that stand in a package.
    usages: Vec<&'a PartUsage>,
    /// By the name of a requirement.
    satisfiers: BTreeMap<String, BTreeSet<Satisfier>>,
    pub calcs: Vec<String>,
    pub actions: usize,
    pub performs: usize,
    pub states: usize,
}

/// What a model names as meeting a requirement: `pot.lid` in `House`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Satisfier {
    pub path: String,
    /// The part definition that `path` starts in; empty for one that starts in a package.
    owner: String,
}

/// One name of a path.
pub(super) struct Stop<'a> {
    pub name: String,
    /// The definitions that the part there is of.
    pub types: BTreeSet<String>,
    usages: Vec<&'a PartUsage>,
}

impl<'a> Index<'a> {
    pub fn add(&mut self, pkg: &'a Package) {
        let usages = pkg.members.iter().filter_map(|m| match m {
            PackageMember::RequirementUsage(r) => Some(r),
            _ => None,
        });
        let types = types_by_name(usages);
        for member in &pkg.members {
            match member {
                PackageMember::Package(sub) => self.add(sub),
                PackageMember::RequirementDef(r) => self.reqs.push((pkg.name.clone(), r)),
                PackageMember::PartDef(p) => self.add_part(p),
                PackageMember::PartUsage(u) => {
                    self.usages.push(u);
                    self.add_usage(u, "", "");
                }
                PackageMember::RequirementUsage(r) => self.add_req_usage(r),
                PackageMember::Satisfy(s) => self.add_satisfy(s, &pkg.name, &types),
                PackageMember::ActionDef(_) => self.actions += 1,
                PackageMember::StateDef(_) => self.states += 1,
                PackageMember::CalcDef(c) => self.calcs.push(format!("{}::{}", pkg.name, c.name)),
                _ => {}
            }
        }
    }

    fn add_part(&mut self, p: &'a PartDef) {
        self.parts.insert(p.name.clone(), p);
        self.performs += p.performs.len();
        for s in &p.satisfies {
            match &s.by {
                Some(by) => self.satisfied(&s.requirement, by.clone(), &p.name),
                None => self.satisfied(&s.requirement, p.name.clone(), ""),
            }
        }
        p.requirements.iter().for_each(|r| self.add_req_usage(r));
        for u in &p.parts {
            self.add_usage(u, "", &p.name);
        }
    }

    /// What a part says itself: `part pot : Kettle { satisfy Hot; }`. `before` is the path to it.
    fn add_usage(&mut self, u: &'a PartUsage, before: &str, owner: &str) {
        let Some(name) = name_of(u) else { return };
        let path = format!("{before}{name}");
        for s in &u.satisfies {
            let by = s.by.as_ref().map(|by| format!(".{by}"));
            let to = format!("{path}{}", by.unwrap_or_default());
            self.satisfied(&s.requirement, to, owner);
        }
        u.requirements.iter().for_each(|r| self.add_req_usage(r));
        for inner in &u.nested_parts {
            self.add_usage(inner, &format!("{path}."), owner);
        }
    }

    fn add_req_usage(&mut self, r: &RequirementUsage) {
        let types = types_by_name(r.nested_requirements.iter());
        for nested in &r.nested_requirements {
            self.add_req_usage(nested);
        }
        for s in &r.satisfies {
            self.add_satisfy(s, &r.name, &types);
        }
    }

    /// A `satisfy` outside of the parts, in `home`. It may name a requirement of `types`.
    fn add_satisfy(&mut self, s: &SatisfyStmt, home: &str, types: &BTreeMap<&str, &str>) {
        let named = last_bare(&s.requirement);
        let by = s.by.clone().unwrap_or_else(|| home.to_string());
        self.satisfied(types.get(named).unwrap_or(&named), by, "");
    }

    fn satisfied(&mut self, requirement: &str, path: String, owner: &str) {
        let all = self.satisfiers.entry(last_bare(requirement).to_string());
        let owner = owner.to_string();
        all.or_default().insert(Satisfier { path, owner });
    }

    pub fn satisfiers_of(&self, r: &RequirementDef) -> BTreeSet<Satisfier> {
        let names = [Some(&r.name), r.short_name.as_ref()];
        let found = names.into_iter().flatten();
        let found = found.filter_map(|name| self.satisfiers.get(name));
        found.flatten().cloned().collect()
    }

    /// The parts along the path of `s`.
    pub fn stops(&self, s: &Satisfier) -> Vec<Stop<'a>> {
        let mut within = match s.owner.as_str() {
            "" => self.usages.clone(),
            owner => self.parts_in(owner),
        };
        let mut out = Vec::new();
        for name in path_names(&s.path) {
            let name = last_bare(name);
            let usages: Vec<_> = within
                .into_iter()
                .filter(|u| name_of(u) == Some(name))
                .collect();
            let mut types: BTreeSet<String> = usages
                .iter()
                .flat_map(|u| &u.type_names)
                .map(|t| last_bare(t).to_string())
                .collect();
            if usages.is_empty() {
                // The name of a definition, or of a part of one that is called like it.
                let like = [name.to_string(), upper_first(name)];
                types.extend(like.into_iter().filter(|n| self.parts.contains_key(n)));
            }
            within = usages.iter().flat_map(|u| &u.nested_parts).collect();
            within.extend(types.iter().flat_map(|t| self.parts_in(t)));
            out.push(Stop {
                name: name.to_string(),
                types,
                usages,
            });
        }
        out
    }

    /// The actions that the last part along `stops` performs, or else the one before it.
    pub fn functions(&self, stops: &[Stop<'a>]) -> BTreeSet<String> {
        let of_stop = |stop: &Stop<'a>| {
            let defs = stop.types.iter().flat_map(|t| self.lineage(t));
            let said = defs.flat_map(|p| &p.performs);
            let said = said.chain(stop.usages.iter().flat_map(|u| &u.performs));
            said.filter_map(action_of).collect::<BTreeSet<_>>()
        };
        let mut all = stops.iter().rev().map(of_stop);
        all.find(|names| !names.is_empty()).unwrap_or_default()
    }

    fn parts_in(&self, def: &str) -> Vec<&'a PartUsage> {
        let lineage = self.lineage(def).into_iter();
        lineage.flat_map(|p| &p.parts).collect()
    }

    /// `def` and everything that it specializes.
    fn lineage(&self, def: &str) -> Vec<&'a PartDef> {
        let mut out: Vec<&PartDef> = self.parts.get(def).copied().into_iter().collect();
        let mut next = 0;
        while let Some(p) = out.get(next).copied() {
            let bases = p.specializes.iter().map(|b| last_bare(b));
            for base in bases.filter_map(|b| self.parts.get(b)) {
                if !out.iter().any(|p| p.name == base.name) {
                    out.push(base);
                }
            }
            next += 1;
        }
        out
    }
}

/// The definition of each requirement, by its own name.
fn types_by_name<'r>(
    usages: impl Iterator<Item = &'r RequirementUsage>,
) -> BTreeMap<&'r str, &'r str> {
    let typed = usages.filter_map(|r| Some((r.name.as_str(), last_bare(r.type_name.as_ref()?))));
    typed.collect()
}

fn name_of(u: &PartUsage) -> Option<&str> {
    let redefined = || u.redefines.first().map(|r| last_bare(r));
    u.name.as_deref().or_else(redefined)
}

fn action_of(p: &PerformAction) -> Option<String> {
    let action = p.action_type.as_deref().map(last_bare);
    action.or(p.name.as_deref()).map(str::to_string)
}

pub(super) fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
    }
}
