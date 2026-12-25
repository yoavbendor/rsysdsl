//! Definitions inside a part definition, for a language that has no such thing.

use std::collections::{BTreeMap, BTreeSet};

use super::{join, parent, replace_name, Names, Rename};
use crate::names::{last, owner_and_name};
use crate::scope_visit::{visit, Place};
use crate::{Model, Package, PackageMember};

/// Puts the definitions inside a part definition beside it, and every reference follows:
/// `Bulb` of `House::Lamp` becomes `House::LampBulb`.
///
/// They come in a package with the name of the part, next to it. So the full path of each is what
/// it is in SysML, and this package is dissolved.
pub fn move_inner_definitions(model: &mut Model) {
    let copy = model.clone();
    let names = Names::new(&copy);
    let moved = new_paths(&names);
    let mut ambiguous = Vec::new();
    visit(model, &mut |scope, place| {
        let mut rename = Rename {
            names: &names,
            renamed: &moved,
            ambiguous: &mut ambiguous,
            scope,
        };
        let new_scope = follow(&moved, scope);
        let mut new = |name: &str| Some(seen_from(&new_scope, rename.new_name(name)?));
        match place {
            Place::Definition(name) => {
                if let Some(path) = moved.get(&join(scope, name)) {
                    *name = last(path).to_string();
                }
            }
            Place::Reference(text) => replace_name(text, new),
            Place::Formula(f) => f.rename_definitions(&mut new),
        }
    });
    for p in &mut model.packages {
        dissolve(p);
    }
}

/// The new path of every definition that moves, alone or with the one it is in.
fn new_paths(names: &Names) -> BTreeMap<String, String> {
    let mut moved = BTreeMap::new();
    // In order: an owner comes before what is in it.
    for (path, _) in names.definitions() {
        let (scope, name) = owner_and_name(path).unwrap_or(("", path));
        let is_inner = |n: &super::Namespace| n.is_package && n.is_definition;
        let new = match names.all.get(scope).is_some_and(is_inner) {
            true => {
                let mut new = follow(&moved, scope) + name;
                while names.all.contains_key(&new) || moved.values().any(|m| *m == new) {
                    new.push('_');
                }
                new
            }
            false => follow(&moved, path),
        };
        if new != *path {
            moved.insert(path.clone(), new);
        }
    }
    moved
}

/// Where `path` is after the move: it, or what it is in, has moved.
fn follow(moved: &BTreeMap<String, String>, path: &str) -> String {
    let mut around = std::iter::successors(Some(path), |p| parent(p));
    let new = around.find_map(|p| Some(moved.get(p)?.clone() + &path[p.len()..]));
    new.unwrap_or_else(|| path.to_string())
}

/// `path` as one writes it in `scope`: without the packages that both are in.
fn seen_from(scope: &str, path: String) -> String {
    let mut around = std::iter::successors(Some(scope), |s| parent(s));
    let rest = around.find_map(|s| path.strip_prefix(s)?.strip_prefix("::"));
    rest.map(str::to_string).unwrap_or(path)
}

/// Replaces each package that has the name of a part next to it by its members.
fn dissolve(package: &mut Package) {
    let part = |m: &PackageMember| match m {
        PackageMember::PartDef(p) => Some(p.name.clone()),
        _ => None,
    };
    let parts: BTreeSet<String> = package.members.iter().filter_map(part).collect();
    for m in std::mem::take(&mut package.members) {
        match m {
            PackageMember::Package(p) if parts.contains(&p.name) => definitions(p, package),
            PackageMember::Package(mut p) => {
                dissolve(&mut p);
                package.members.push(PackageMember::Package(p));
            }
            other => package.members.push(other),
        }
    }
}

/// Puts all definitions of `inner`, at any depth, into `package`.
fn definitions(inner: Package, package: &mut Package) {
    for m in inner.members {
        match m {
            PackageMember::Package(p) => definitions(p, package),
            other => package.members.push(other),
        }
    }
}
