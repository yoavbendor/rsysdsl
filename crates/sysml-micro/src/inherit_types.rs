//! An attribute that redefines another and says no type has the type of the other.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::last;
use sysml_ir::{AttributeUsage, Package, PackageMember};

/// What a definition specializes, and the types of its own attributes.
struct Typed {
    bases: Vec<String>,
    types: BTreeMap<String, String>,
}

/// Write the type of every attribute that has none yet: that of what it redefines, or `Real`.
/// A number stays `Real`, also if it redefines an `Integer`.
pub(crate) fn inherit_types(pkgs: &mut [Package]) {
    let (mut all, mut open) = (BTreeMap::new(), false);
    for p in pkgs.iter_mut() {
        each_definition(p, &mut |name, bases, attrs| {
            let typed =
                |a: &AttributeUsage| Some((a.known_as()?.to_string(), a.type_name.clone()?));
            open |= attrs.iter().any(|a| a.type_name.is_none());
            let types = attrs.iter().filter_map(typed).collect();
            let bases = bases.to_vec();
            all.insert(name.to_string(), Typed { bases, types });
        });
    }
    if !open {
        return;
    }
    for p in pkgs {
        each_definition(p, &mut |_, bases, attrs| {
            for a in attrs.iter_mut().filter(|a| a.type_name.is_none()) {
                let found = a.known_as().and_then(|n| inherited(&all, bases, n));
                let found = found.filter(|t| *t != "Integer").unwrap_or("Real");
                a.type_name = Some(found.to_string());
            }
        });
    }
}

/// The type of `attr` in the nearest of `bases` that says one.
fn inherited<'a>(
    all: &'a BTreeMap<String, Typed>,
    bases: &[String],
    attr: &str,
) -> Option<&'a str> {
    let mut next: Vec<&str> = bases.iter().map(|b| last(b)).collect();
    let mut seen = BTreeSet::new();
    while !next.is_empty() {
        let mut above = Vec::new();
        for name in next {
            let Some(def) = all.get(name).filter(|_| seen.insert(name.to_string())) else {
                continue;
            };
            if let Some(found) = def.types.get(attr) {
                return Some(found);
            }
            above.extend(def.bases.iter().map(|b| last(b)));
        }
        next = above;
    }
    None
}

fn each_definition(p: &mut Package, f: &mut impl FnMut(&str, &[String], &mut [AttributeUsage])) {
    for m in &mut p.members {
        match m {
            PackageMember::Package(sub) => each_definition(sub, f),
            PackageMember::PartDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::ItemDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::PortDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::RequirementDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::InterfaceDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::ConnectionDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::FlowDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::AttributeDef(d) => f(&d.name, &d.specializes, &mut d.attributes),
            PackageMember::MetadataDef(d) => f(&d.name, &[], &mut d.attributes),
            _ => {}
        }
    }
}
