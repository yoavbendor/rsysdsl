//! Which part satisfies which requirement, when a model says it of usages: `part theDrone : Drone`
//! satisfies `requirement maxMass : MaxMass`. The design space knows definitions only.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::last;
use sysml_ir::{
    AttributeUsage, Model, Package, PackageMember, PartDef, PartUsage, RequirementDef,
    RequirementUsage, SatisfyStmt,
};

use crate::roles::{attr_key, part_key};

/// A model in which definitions satisfy definitions.
pub(crate) struct Definitions {
    pub model: Model,
    /// `R-1 (Mass)` for each definition that stands for a requirement in use with its own values.
    pub copies: BTreeMap<String, String>,
}

/// `model` with a definition for each part usage that satisfies something, and for each
/// requirement usage with values of its own; every `satisfy` names the definition it means.
/// `None` if it is so already.
pub(crate) fn as_definitions(model: &Model) -> Option<Definitions> {
    let mut requirements = Requirements::default();
    model.packages.iter().for_each(|p| requirements.read(p));
    let mut model = model.clone();
    let mut parts = Parts::default();
    model.packages.iter().for_each(|p| parts.read(p));
    let mut is_changed = false;
    let mut copies = BTreeMap::new();
    for package in &mut model.packages {
        is_changed |= parts.put_into(package);
        is_changed |= requirements.name_in(package, &mut copies);
    }
    is_changed.then_some(Definitions { model, copies })
}

#[derive(Default)]
struct Requirements {
    defs: BTreeMap<String, RequirementDef>,
    usages: BTreeMap<String, RequirementUsage>,
    /// Those in another requirement: two can share a name.
    nested: BTreeMap<String, Vec<RequirementUsage>>,
}

impl Requirements {
    fn read(&mut self, package: &Package) {
        for member in &package.members {
            match member {
                PackageMember::Package(inner) => self.read(inner),
                PackageMember::RequirementDef(d) => {
                    self.defs.insert(d.name.clone(), d.clone());
                    self.read_nested(&d.nested_requirements);
                }
                PackageMember::RequirementUsage(u) => {
                    self.usages.insert(u.name.clone(), u.clone());
                    self.read_nested(&u.nested_requirements);
                }
                _ => {}
            }
        }
    }

    fn read_nested(&mut self, usages: &[RequirementUsage]) {
        for u in usages {
            let same_name = self.nested.entry(u.name.clone()).or_default();
            same_name.push(u.clone());
            self.read_nested(&u.nested_requirements);
        }
    }

    /// What a part means by `name`, its own first: a definition, and the one it is a copy of.
    fn meant(
        &self,
        part: &PartDef,
        name: &str,
    ) -> Option<(RequirementDef, Option<&RequirementDef>)> {
        let (u, name) = match part.requirements.iter().find(|u| u.name == name) {
            Some(own) => (own, format!("{}.{name}", part.name)),
            None if self.defs.contains_key(name) => return None,
            None => (self.in_use(name)?, name.to_string()),
        };
        let def = self.defs.get(last(u.type_name.as_deref()?))?;
        if u.attributes.is_empty() {
            return Some((def.clone(), None));
        }
        let mut copy = def.clone();
        let is_kept =
            |a: &AttributeUsage| !u.attributes.iter().any(|own| attr_key(own) == attr_key(a));
        copy.attributes.retain(is_kept);
        copy.attributes.extend(u.attributes.iter().cloned());
        // The name of the requirement stays its id in a report.
        copy.short_name.get_or_insert_with(|| def.name.clone());
        copy.name = name;
        Some((copy, Some(def)))
    }

    /// The requirement in use `name` that stands outside of all parts.
    fn in_use(&self, name: &str) -> Option<&RequirementUsage> {
        let nested = || match self.nested.get(name)?.as_slice() {
            [only] => Some(only),
            _ => None,
        };
        self.usages.get(name).or_else(nested)
    }

    /// Every `satisfy maxMass` in `package` becomes `satisfy MaxMass`, or that of a copy of
    /// `MaxMass` with the values of `maxMass`.
    fn name_in(&self, package: &mut Package, copies: &mut BTreeMap<String, String>) -> bool {
        let (mut new, mut is_changed) = (Vec::new(), false);
        for member in &mut package.members {
            match member {
                PackageMember::Package(inner) => is_changed |= self.name_in(inner, copies),
                PackageMember::PartDef(part) => {
                    for i in 0..part.satisfies.len() {
                        let name = last(&part.satisfies[i].requirement);
                        let Some((def, copied)) = self.meant(part, name) else {
                            continue;
                        };
                        is_changed = true;
                        part.satisfies[i].requirement.clone_from(&def.name);
                        let Some(copied) = copied else { continue };
                        let copied = requirement_label(copied);
                        if copies.insert(def.name.clone(), copied).is_none() {
                            new.push(PackageMember::RequirementDef(def));
                        }
                    }
                }
                _ => {}
            }
        }
        package.members.extend(new);
        is_changed
    }
}

/// `R-1 (Mass)`, as in the lists of requirements.
pub(crate) fn requirement_label(r: &RequirementDef) -> String {
    let id = r.short_name.as_ref().unwrap_or(&r.name);
    format!("{id} ({})", r.name)
}

/// Part usages with what they satisfy, by the names from the package on: `["theDrone"]`.
#[derive(Default)]
struct Parts {
    defs: BTreeSet<String>,
    /// `satisfy maxMass by theDrone;` outside of a part.
    said_outside: Vec<SatisfyStmt>,
}

impl Parts {
    fn read(&mut self, package: &Package) {
        for member in &package.members {
            match member {
                PackageMember::Package(inner) => self.read(inner),
                PackageMember::PartDef(d) => drop(self.defs.insert(d.name.clone())),
                PackageMember::Satisfy(s) => self.said_outside.push(s.clone()),
                PackageMember::RequirementUsage(r) => self.said_by(r),
                _ => {}
            }
        }
    }

    fn said_by(&mut self, r: &RequirementUsage) {
        self.said_outside.extend(r.satisfies.iter().cloned());
        r.nested_requirements.iter().for_each(|r| self.said_by(r));
    }

    fn put_into(&self, package: &mut Package) -> bool {
        let (mut new, mut is_changed) = (Vec::new(), false);
        for member in &mut package.members {
            match member {
                PackageMember::Package(inner) => is_changed |= self.put_into(inner),
                PackageMember::PartUsage(u) => self.definition(u, "", &mut new),
                PackageMember::PartDef(d) => {
                    let owner = format!("{}.", d.name);
                    d.parts
                        .iter()
                        .for_each(|u| self.definition(u, &owner, &mut new));
                    let before = d.satisfies.len();
                    d.satisfies.extend(self.said_of(&d.name));
                    is_changed |= d.satisfies.len() > before;
                }
                _ => {}
            }
        }
        is_changed |= !new.is_empty();
        package
            .members
            .extend(new.into_iter().map(PackageMember::PartDef));
        is_changed
    }

    /// What is said outside of the part or the part definition `name` that it satisfies.
    fn said_of<'s>(&'s self, name: &'s str) -> impl Iterator<Item = SatisfyStmt> + 's {
        self.said_outside.iter().filter_map(move |s| {
            let by = s.by.as_deref().unwrap_or_default();
            let (first, rest) = by.split_once('.').unwrap_or((by, ""));
            (last(first) == name).then(|| SatisfyStmt {
                by: (!rest.is_empty()).then(|| rest.to_string()),
                ..s.clone()
            })
        })
    }

    /// Adds `u` and the parts in it that satisfy something.
    fn definition(&self, u: &PartUsage, owner: &str, out: &mut Vec<PartDef>) {
        let Some(key) = part_key(u) else { return };
        let path = format!("{owner}{key}");
        let mut satisfies = u.satisfies.clone();
        if owner.is_empty() {
            satisfies.extend(self.said_of(&key));
        }
        if !satisfies.is_empty() {
            let is_taken = self.defs.contains(&path);
            out.push(PartDef {
                name: if is_taken {
                    format!("part {path}")
                } else {
                    path.clone()
                },
                specializes: u.type_names.clone(),
                attributes: u.attributes.clone(),
                parts: u.nested_parts.clone(),
                requirements: u.requirements.clone(),
                satisfies,
                ..Default::default()
            });
        }
        let nested = u.nested_parts.iter();
        nested.for_each(|n| self.definition(n, &format!("{path}."), out));
    }
}
