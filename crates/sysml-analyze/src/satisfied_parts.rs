//! Which part satisfies which requirement, when a model says it of usages: `part theDrone : Drone`
//! satisfies `requirement maxMass : MaxMass`. The design space knows definitions only.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::last;
use sysml_ir::{
    Model, Package, PackageMember, PartDef, PartUsage, RequirementDef, RequirementUsage,
    SatisfyStmt,
};

use crate::roles::{attr_key, part_key};

/// `model` with a definition for each part usage that satisfies something, and for each
/// requirement usage with values of its own; every `satisfy` names the definition it means.
/// `None` if it is so already.
pub(crate) fn as_definitions(model: &Model) -> Option<Model> {
    let mut requirements = Requirements::default();
    model.packages.iter().for_each(|p| requirements.read(p));
    let mut model = model.clone();
    let mut parts = Parts::default();
    model.packages.iter().for_each(|p| parts.read(p));
    let mut is_changed = false;
    for package in &mut model.packages {
        is_changed |= requirements.put_into(package);
        is_changed |= parts.put_into(package);
        is_changed |= requirements.name_in(package);
    }
    is_changed.then_some(model)
}

#[derive(Default)]
struct Requirements {
    defs: BTreeMap<String, RequirementDef>,
    usages: BTreeMap<String, RequirementUsage>,
}

impl Requirements {
    fn read(&mut self, package: &Package) {
        for member in &package.members {
            match member {
                PackageMember::Package(inner) => self.read(inner),
                PackageMember::RequirementDef(d) => {
                    self.defs.insert(d.name.clone(), d.clone());
                }
                PackageMember::RequirementUsage(u) => {
                    self.usages.insert(u.name.clone(), u.clone());
                }
                _ => {}
            }
        }
    }

    /// The definition of the usage `u`.
    fn def_of(&self, u: &RequirementUsage) -> Option<&RequirementDef> {
        self.defs.get(last(u.type_name.as_deref()?))
    }

    /// The usages in `package` that change a value, as definitions.
    fn put_into(&self, package: &mut Package) -> bool {
        let (mut new, mut is_changed) = (Vec::new(), false);
        for member in &mut package.members {
            match member {
                PackageMember::Package(inner) => is_changed |= self.put_into(inner),
                PackageMember::RequirementUsage(u) if !u.attributes.is_empty() => {
                    let Some(def) = self.def_of(u) else { continue };
                    let mut def = def.clone();
                    let is_kept =
                        |key: Option<String>| !u.attributes.iter().any(|a| attr_key(a) == key);
                    let kept = std::mem::take(&mut def.attributes).into_iter();
                    let kept = kept.filter(|a| is_kept(attr_key(a)));
                    def.attributes = u.attributes.iter().cloned().chain(kept).collect();
                    def.name.clone_from(&u.name);
                    new.push(PackageMember::RequirementDef(def));
                }
                _ => {}
            }
        }
        is_changed |= !new.is_empty();
        package.members.extend(new);
        is_changed
    }

    /// `satisfy maxMass` becomes `satisfy MaxMass` in all parts of `package`.
    fn name_in(&self, package: &mut Package) -> bool {
        let mut is_changed = false;
        for member in &mut package.members {
            match member {
                PackageMember::Package(inner) => is_changed |= self.name_in(inner),
                PackageMember::PartDef(part) => {
                    for s in &mut part.satisfies {
                        let Some(usage) = self.usages.get(last(&s.requirement)) else {
                            continue;
                        };
                        let is_def = self.defs.contains_key(last(&s.requirement));
                        let is_plain = !is_def && usage.attributes.is_empty();
                        let def = self.def_of(usage).filter(|_| is_plain);
                        if let Some(def) = def {
                            s.requirement.clone_from(&def.name);
                            is_changed = true;
                        }
                    }
                }
                _ => {}
            }
        }
        is_changed
    }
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
                satisfies,
                ..Default::default()
            });
        }
        let nested = u.nested_parts.iter();
        nested.for_each(|n| self.definition(n, &format!("{path}."), out));
    }
}
