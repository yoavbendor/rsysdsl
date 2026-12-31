//! What a requirement says of its subject: `require mass <= 42.0 [kg]` of `req MaxMass on Drone` is
//! about the `mass` that every `Drone` has. SysML names whose value it is: `theDrone.mass`.

use std::collections::{BTreeMap, BTreeSet};

use sysml_ir::names::last;
use sysml_ir::{
    AttributeUsage, Formula, Model, Package, PackageMember, RequirementDef, SubjectDecl,
};

use crate::check_types::SymIndex;
use crate::sysml_text::{lower_first, rewritten};
use crate::wasm_expr::names_in;

/// `on Drone`: SysML calls it `theDrone`. A part often has a `drone`, which `by drone` would no
/// longer mean if the requirement had one too.
pub(crate) fn subject(ty: &str) -> SubjectDecl {
    SubjectDecl {
        name: format!("the{}", last(ty)),
        type_name: ty.to_string(),
    }
}

/// `drone.mass` in a condition on a `Drone` is `subject.mass`.
pub(crate) fn condition(text: &str, ty: Option<&String>) -> Formula {
    let Some(name) = ty.map(|ty| lower_first(last(ty))) else {
        return Formula::from(text);
    };
    Formula::from(rewritten(text, |path, _| match path.split_once('.') {
        Some((first, rest)) if first == name => format!("subject.{rest}"),
        _ => path.into(),
    }))
}

/// The names that a formula can use for the subject, each with its type: `theDrone`, `Drone` and
/// `subject`.
pub(crate) fn names_of(subject: &Option<SubjectDecl>) -> Vec<(&str, &str)> {
    let Some(s) = subject else { return Vec::new() };
    let ty = last(&s.type_name);
    [&s.name, ty, "subject"].map(|name| (name, ty)).to_vec()
}

/// The same, and the actors of a requirement.
pub(crate) fn names_in_requirement(r: &RequirementDef) -> Vec<(&str, &str)> {
    let actors = r.involved.actors.iter();
    let actors = actors.map(|a| (a.name.as_str(), last(&a.type_name)));
    names_of(&r.subject).into_iter().chain(actors).collect()
}

/// Whether a condition of `r` is about a value of its subject.
pub(crate) fn reads_subject(idx: &SymIndex<'_>, r: &RequirementDef) -> bool {
    let names = names_of(&r.subject);
    let Some((_, ty)) = names.first() else {
        return false;
    };
    let own = |name: &str| r.attributes.iter().any(|a| a.known_as() == Some(name));
    let conditions = r.require_constraints.iter().chain(&r.assume_constraints);
    let mut paths = Vec::new();
    let trees = conditions.filter_map(|c| c.tree().ok());
    trees.for_each(|tree| names_in(tree, &mut paths));
    paths.iter().any(|path| {
        let inner = match &path[..] {
            [first, rest @ ..] if !rest.is_empty() && names.iter().any(|(n, _)| n == first) => rest,
            all => all,
        };
        !own(&path[0]) && idx.value_unit(ty, inner).is_some()
    })
}

/// The features of each definition, and what it specializes.
#[derive(Default)]
struct Features<'a>(BTreeMap<&'a str, (BTreeSet<&'a str>, &'a [String])>);

impl<'a> Features<'a> {
    fn read(&mut self, package: &'a Package) {
        let named = |a: &'a [AttributeUsage]| a.iter().filter_map(AttributeUsage::known_as);
        for member in &package.members {
            let (name, features, bases) = match member {
                PackageMember::Package(inner) => {
                    self.read(inner);
                    continue;
                }
                PackageMember::PartDef(d) => {
                    let parts = d.parts.iter().filter_map(|p| p.name.as_deref());
                    let all = named(&d.attributes).chain(parts);
                    (&d.name, all.collect(), &d.specializes)
                }
                PackageMember::ItemDef(d) => {
                    (&d.name, named(&d.attributes).collect(), &d.specializes)
                }
                PackageMember::RequirementDef(d) => {
                    (&d.name, named(&d.attributes).collect(), &d.specializes)
                }
                _ => continue,
            };
            self.0.insert(name, (features, bases));
        }
    }

    /// Whether `name` or what it specializes has `feature`.
    fn has(&self, name: &str, feature: &str) -> bool {
        let mut names = vec![name];
        let mut seen = BTreeSet::new();
        while let Some(name) = names.pop() {
            let Some((features, bases)) = self.0.get(name).filter(|_| seen.insert(name)) else {
                continue;
            };
            if features.contains(feature) {
                return true;
            }
            names.extend(bases.iter().map(|b| last(b)));
        }
        false
    }
}

/// In the conditions of each requirement `mass` becomes `theDrone.mass`, if it is not the
/// requirement's own.
pub(crate) fn name_the_subjects(model: &mut Model) {
    let before = model.clone();
    let mut features = Features::default();
    before.packages.iter().for_each(|p| features.read(p));
    model
        .packages
        .iter_mut()
        .for_each(|p| in_package(p, &features));
}

fn in_package(package: &mut Package, features: &Features) {
    for member in &mut package.members {
        match member {
            PackageMember::Package(inner) => in_package(inner, features),
            PackageMember::RequirementDef(r) => {
                let Some(subject) = &r.subject else { continue };
                let actors = &r.involved.actors;
                let is_own = |name: &str| {
                    features.has(&r.name, name) || actors.iter().any(|a| a.name == name)
                };
                let conditions = r.require_constraints.iter_mut();
                for f in conditions.chain(&mut r.assume_constraints) {
                    name_the_subject(f, subject, features, is_own);
                }
            }
            PackageMember::VerificationDef(v) => {
                if let (Some(f), Some(subject)) = (&mut v.pass_if, &v.subject) {
                    name_the_subject(f, subject, features, |_| false);
                }
            }
            _ => {}
        }
    }
}

fn name_the_subject(
    f: &mut Formula,
    subject: &SubjectDecl,
    features: &Features,
    is_own: impl Fn(&str) -> bool,
) {
    let (name, ty) = (&subject.name, last(&subject.type_name));
    let text = rewritten(f, |path, is_call| {
        let (first, rest) = path.split_once('.').unwrap_or((path, ""));
        match first {
            _ if is_call || path.contains("::") || is_own(first) => path.into(),
            _ if !rest.is_empty() && (first == "subject" || first == ty) => {
                format!("{name}.{rest}")
            }
            _ if features.has(ty, first) => format!("{name}.{path}"),
            _ => path.into(),
        }
    });
    if text != f.as_str() {
        *f = Formula::from(text);
    }
}
