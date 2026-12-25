//! Attributes that say again what a base already says, or what a base should say.

use super::*;

type Parents = BTreeMap<String, Vec<String>>;

/// The parts of a model by name.
struct Parts<'a> {
    by_name: BTreeMap<&'a str, (&'a str, bool, &'a PartDef)>,
    parents: &'a Parents,
}

impl<'a> Parts<'a> {
    fn new(defs: &'a Definitions<'a>, parents: &'a Parents) -> Self {
        let parts = defs.parts.iter();
        let by_name = parts
            .map(|(package, is_lib, p)| (p.name.as_str(), (package.as_str(), *is_lib, *p)))
            .collect();
        Self { by_name, parents }
    }

    /// The part `name`, when the model defines it itself, and its package.
    fn own(&self, name: &str) -> Option<(&'a str, &'a PartDef)> {
        let (package, is_lib, p) = self.by_name.get(name)?;
        (!is_lib).then_some((*package, *p))
    }

    /// The attributes that a part gets from its bases, and those that a base redefines.
    fn inherited_names(&self, part: &str) -> BTreeSet<String> {
        let bases = ancestors(part, self.parents);
        let bases = bases.iter().filter_map(|b| self.by_name.get(b.as_str()));
        let attributes = bases.flat_map(|(_, _, p)| &p.attributes);
        attributes
            .flat_map(|a| a.name.iter().map(String::as_str).chain(redefined(a)))
            .map(str::to_string)
            .collect()
    }
}

fn redefined(a: &sysml_ir::AttributeUsage) -> impl Iterator<Item = &str> {
    a.redefines.iter().map(|r| last(r))
}

/// `renamed_inherited_attribute`: `powerSupplyMass` beside the inherited `mass`.
pub(super) fn renamed_attributes(defs: &Definitions<'_>, parents: &Parents) -> Vec<LintFinding> {
    let parts = Parts::new(defs, parents);
    let special = defs.own_parts().filter(|(_, p)| !p.specializes.is_empty());
    special
        .flat_map(|(package, p)| renamed_in(&parts, package, p))
        .collect()
}

fn renamed_in(parts: &Parts<'_>, package: &str, p: &PartDef) -> Vec<LintFinding> {
    let bases = ancestors(&p.name, parts.parents);
    let mut context: BTreeSet<String> = name_tokens(&p.name).into_iter().collect();
    context.extend(bases.iter().flat_map(|b| name_tokens(b)));
    let redefined: BTreeSet<&str> = p.attributes.iter().flat_map(redefined).collect();
    let mut inherited: BTreeMap<String, (&String, Option<String>)> = BTreeMap::new();
    for base in &bases {
        let own = parts.own(base).map(|(_, p)| new_attributes(p));
        for (name, unit) in own.into_iter().flatten() {
            inherited.entry(name).or_insert((base, unit));
        }
    }
    inherited.retain(|name, _| !redefined.contains(name.as_str()));
    let mut out = Vec::new();
    for (name, unit) in new_attributes(p) {
        let mut same_unit = inherited.iter().filter(|(_, (_, u))| *u == unit);
        let is_renamed = |old: &str| old != name && is_longer_name(&name, old, &context);
        if let Some((old, (base, _))) = same_unit.find(|(old, _)| is_renamed(old)) {
            out.push(renamed(
                package,
                &p.name,
                (&name, unit.as_deref()),
                (base, old),
            ));
        }
    }
    out
}

/// Whether `name` is `old` with words added that `context` already says.
fn is_longer_name(name: &str, old: &str, context: &BTreeSet<String>) -> bool {
    let (words, old) = (name_tokens(name), name_tokens(old));
    if old.is_empty() || old.len() >= words.len() {
        return false;
    }
    let Some(i) = words.windows(old.len()).position(|w| w == old) else {
        return false;
    };
    let mut added = words[..i].iter().chain(&words[i + old.len()..]);
    added.all(|w| context.contains(w))
}

fn renamed(
    package: &str,
    part: &str,
    (name, unit): (&str, Option<&str>),
    (base, old): (&str, &str),
) -> LintFinding {
    let in_unit = unit.map(|u| format!(" [{u}]")).unwrap_or_default();
    LintFinding {
        code: "renamed_inherited_attribute".to_string(),
        severity: Severity::Warning,
        package: package.to_string(),
        element: format!("{part}.{name}"),
        message: format!(
            "`{part}` declares `{name}` beside the inherited `{base}::{old}` (same unit{in_unit}): the part now carries two values for one property."
        ),
        suggestion: format!(
            "Redefine the inherited attribute instead of adding a renamed copy: `#[sysml::attr(redefines = \"{old}\", default = ..., unit = \"{}\")] pub {}: ...` (or `tbd_value = \"reason\"` when the source gives no value for `{part}`).",
            unit.unwrap_or("..."),
            to_snake(name)
        ),
    }
}

/// `repeated_sibling_attribute`: one that several specializations declare and their base does not.
pub(super) fn repeated_attributes(defs: &Definitions<'_>, parents: &Parents) -> Vec<LintFinding> {
    let parts = Parts::new(defs, parents);
    let mut children: Parents = BTreeMap::new();
    for (child, bases) in parents.iter().filter(|(c, _)| parts.own(c).is_some()) {
        for base in bases {
            children
                .entry(base.clone())
                .or_default()
                .push(child.clone());
        }
    }
    let several = children.iter().filter(|(_, c)| c.len() > 1);
    several
        .filter_map(|(base, branches)| {
            let (package, def) = parts.own(base)?;
            // Products of a product line state their own values (a destination) on purpose.
            let own = def.pl.is_none().then_some(def)?;
            let mut known = parts.inherited_names(base);
            known.extend(own.attributes.iter().filter_map(|a| a.name.clone()));
            let (names, owners) = repeated(&parts, &children, branches, &known);
            (!names.is_empty()).then(|| repeated_finding(package, base, &names, &owners))
        })
        .collect()
}

/// The attributes that two or more `branches` declare, and the parts that do.
fn repeated(
    parts: &Parts<'_>,
    children: &Parents,
    branches: &[String],
    known: &BTreeSet<String>,
) -> (Vec<String>, BTreeSet<String>) {
    // By name and unit: the branch, and the part itself.
    let mut declared: BTreeMap<_, Vec<(&String, String)>> = BTreeMap::new();
    for branch in branches {
        for member in subtree(children, branch) {
            let own = parts.own(&member).map(|(_, p)| new_attributes(p));
            for attribute in own.into_iter().flatten() {
                let list = declared.entry(attribute).or_default();
                list.push((branch, member.clone()));
            }
        }
    }
    let (mut names, mut owners) = (Vec::new(), BTreeSet::new());
    for ((name, _), list) in declared {
        let in_branches: BTreeSet<_> = list.iter().map(|(branch, _)| *branch).collect();
        if in_branches.len() > 1 && !known.contains(&name) {
            names.push(name);
            owners.extend(list.into_iter().map(|(_, member)| member));
        }
    }
    (names, owners)
}

/// `root` and everything that specializes it, directly or through others.
fn subtree(children: &Parents, root: &str) -> Vec<String> {
    let mut out = vec![root.to_string()];
    let mut next = 0;
    while let Some(cur) = out.get(next) {
        for child in children.get(cur).into_iter().flatten() {
            if !out.contains(child) {
                out.push(child.clone());
            }
        }
        next += 1;
    }
    out
}

fn repeated_finding(
    package: &str,
    base: &str,
    names: &[String],
    owners: &BTreeSet<String>,
) -> LintFinding {
    let shown: Vec<String> = names.iter().take(8).map(|n| format!("`{n}`")).collect();
    let more = match names.len().saturating_sub(8) {
        0 => String::new(),
        more => format!(" (+{more} more)"),
    };
    let owners: Vec<&str> = owners.iter().map(String::as_str).collect();
    LintFinding {
        code: "repeated_sibling_attribute".to_string(),
        severity: Severity::Warning,
        package: package.to_string(),
        element: base.to_string(),
        message: format!(
            "{} attribute(s) are declared separately in {} specializations of `{base}` but not on `{base}`: {}{more}.",
            names.len(),
            owners.join(", "),
            shown.join(", ")
        ),
        suggestion: format!(
            "Declare each once on `{base}` (`#[sysml::attr(default = ..., unit = \"...\")]`, or `tbd_value = \"varies by variant\"`) and give each specialization `#[sysml::attr(redefines = \"{}\", default = ..., unit = \"...\")]` with its own value.",
            names[0]
        ),
    }
}
