//! Product lines: modules -> product core + product features -> products.
//!
//! Reads the roles ([`PlMark`]) of a model and resolves every product to the usages it has and where
//! each comes from: the product core, a product feature (or a variant of one), or the product itself
//! (a product-specific part), and whether a module variant replaced the declared module (`adapt`).
//!
//! - [`product_slice`]: the model with only what one product uses (`emit --product`,
//!   `budget --product`, ...);
//! - [`with_product_variation`]: the classic SysML `variation` over the products, for tools and
//!   design-space operators that expect one (`emit --as-variation`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::names::last;
use crate::{
    Import, Model, Package, PackageMember, PartDef, PartUsage, PlMark, PlRole, VariantPart,
};

/// Where a usage of a product comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "layer", content = "feature", rename_all = "snake_case")]
pub enum Origin {
    /// Declared by the product core (a base-module usage).
    Core,
    /// Declared by this product feature (an optional-module usage).
    Feature(String),
    /// Declared by the product itself.
    ProductSpecific,
}

/// One usage a product has, after inheritance and redefinition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedUsage {
    pub name: String,
    /// The definition that declares the usage.
    pub declared_in: String,
    /// The type it was declared with (the module).
    pub module: String,
    /// The type it has in this product (a module variant when adapted).
    pub ty: String,
    pub origin: Origin,
    /// The definition whose redefinition gave `ty` (a product, or a product feature variant).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapted_in: Option<String>,
}

/// Part definitions of the model by simple name, with their package.
pub struct PlIndex<'a> {
    defs: BTreeMap<String, (&'a str, &'a PartDef)>,
    order: Vec<String>,
}

impl<'a> PlIndex<'a> {
    pub fn new(model: &'a Model) -> Self {
        fn walk<'a>(pkg: &'a Package, idx: &mut PlIndex<'a>) {
            for m in &pkg.members {
                match m {
                    PackageMember::Package(sub) => walk(sub, idx),
                    PackageMember::PartDef(d) => {
                        let entry = (pkg.name.as_str(), d);
                        let old = idx.defs.insert(d.name.clone(), entry);
                        if old.is_none() {
                            idx.order.push(d.name.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut idx = PlIndex {
            defs: BTreeMap::new(),
            order: Vec::new(),
        };
        for p in &model.packages {
            walk(p, &mut idx);
        }
        idx
    }

    pub fn get(&self, name: &str) -> Option<&'a PartDef> {
        self.defs.get(last(name)).map(|(_, d)| *d)
    }

    pub fn package_of(&self, name: &str) -> Option<&'a str> {
        self.defs.get(last(name)).map(|(p, _)| *p)
    }

    /// Every part definition.
    pub fn defs(&self) -> impl Iterator<Item = &'a PartDef> + '_ {
        self.defs.values().map(|(_, d)| *d)
    }

    pub fn role(&self, name: &str) -> Option<PlRole> {
        self.get(name).and_then(|d| d.pl.as_ref()).map(|m| m.role)
    }

    /// Definitions with `role`, in model order.
    pub fn with_role(&self, role: PlRole) -> Vec<&'a PartDef> {
        self.order
            .iter()
            .filter_map(|n| self.get(n))
            .filter(|d| d.pl.as_ref().is_some_and(|m| m.role == role))
            .collect()
    }

    /// `true` when the model has any product-line role.
    pub fn is_product_line(&self) -> bool {
        self.defs.values().any(|(_, d)| d.pl.is_some())
    }

    /// The product feature a variant (chain) is a variant of; itself for a product feature.
    pub fn root_feature(&self, name: &str) -> String {
        let mut cur = last(name).to_string();
        for _ in 0..32 {
            match self.get(&cur).and_then(|d| d.pl.as_ref()) {
                Some(PlMark {
                    role: PlRole::FeatureVariant,
                    variant_of: Some(p),
                    ..
                }) => cur = last(p).to_string(),
                _ => break,
            }
        }
        cur
    }

    /// The product features (and variants) a product specializes, in declaration order.
    pub fn selected_features(&self, product: &PartDef) -> Vec<String> {
        product
            .specializes
            .iter()
            .filter(|s| self.role(s).is_some_and(PlRole::is_feature))
            .map(|s| last(s).to_string())
            .collect()
    }

    /// The product core of a product / product feature (first core reached by specialization).
    pub fn core_of(&self, name: &str) -> Option<String> {
        let mut stack = vec![last(name).to_string()];
        let mut seen = BTreeSet::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n.clone()) {
                continue;
            }
            if self.role(&n) == Some(PlRole::Core) {
                return Some(n);
            }
            if let Some(d) = self.get(&n) {
                stack.extend(d.specializes.iter().rev().map(|s| last(s).to_string()));
            }
        }
        None
    }

    /// Every usage of `def` after inheritance (diamonds counted once) and redefinition, and the
    /// usage names that two different definitions declare (collisions, PL003).
    pub fn resolve(&self, def: &str) -> (Vec<ResolvedUsage>, Vec<(String, String, String)>) {
        let mut out = Vec::new();
        let mut collisions = Vec::new();
        self.resolve_into(last(def), &mut out, &mut collisions, &mut Vec::new());
        (out, collisions)
    }

    fn resolve_into(
        &self,
        name: &str,
        out: &mut Vec<ResolvedUsage>,
        collisions: &mut Vec<(String, String, String)>,
        stack: &mut Vec<String>,
    ) {
        let Some(d) = self.get(name) else { return };
        if stack.iter().any(|s| s == name) {
            return;
        }
        stack.push(name.to_string());
        for sp in &d.specializes {
            if self.get(sp).is_some_and(|p| p.pl.is_some()) {
                self.resolve_into(last(sp), out, collisions, stack);
            }
        }
        stack.pop();
        let origin = match d.pl.as_ref().map(|m| m.role) {
            Some(PlRole::Core) => Origin::Core,
            Some(PlRole::Feature | PlRole::FeatureVariant) => {
                Origin::Feature(self.root_feature(name))
            }
            _ => Origin::ProductSpecific,
        };
        for pu in d.parts.iter().filter(|u| !u.is_ref) {
            self.add_usage(d, pu, &origin, out, collisions);
        }
    }

    fn add_usage(
        &self,
        d: &PartDef,
        pu: &PartUsage,
        origin: &Origin,
        out: &mut Vec<ResolvedUsage>,
        collisions: &mut Vec<(String, String, String)>,
    ) {
        let ty = pu
            .type_names
            .first()
            .map(|t| last(t).to_string())
            .unwrap_or_default();
        if let Some(r) = pu.redefines.first() {
            if let Some(e) = out.iter_mut().find(|e| e.name == last(r)) {
                if !ty.is_empty() {
                    e.ty = ty;
                }
                e.adapted_in = Some(d.name.clone());
                return;
            }
        }
        let Some(name) = pu.name.clone().or_else(|| pu.redefines.first().cloned()) else {
            return;
        };
        if let Some(e) = out.iter().find(|e| e.name == name) {
            if e.declared_in != d.name {
                collisions.push((name, e.declared_in.clone(), d.name.clone()));
            }
            return;
        }
        out.push(ResolvedUsage {
            name,
            declared_in: d.name.clone(),
            module: ty.clone(),
            ty,
            origin: origin.clone(),
            adapted_in: None,
        });
    }
}

// ---------------------------------------------------------------------------------------------
// The model of one product, and the variation over all of them
// ---------------------------------------------------------------------------------------------

/// The part definitions `root` needs: its ancestors, the types of its usages (inherited ones
/// included), and theirs, transitively.
fn reachable(idx: &PlIndex<'_>, root: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![last(root).to_string()];
    fn usage_types(u: &PartUsage, stack: &mut Vec<String>) {
        stack.extend(u.type_names.iter().map(|t| last(t).to_string()));
        u.nested_parts.iter().for_each(|n| usage_types(n, stack));
    }
    while let Some(n) = stack.pop() {
        let Some(d) = idx.get(&n) else { continue };
        if !seen.insert(n) {
            continue;
        }
        stack.extend(d.specializes.iter().map(|s| last(s).to_string()));
        d.parts.iter().for_each(|u| usage_types(u, &mut stack));
        stack.extend(d.variants.iter().map(|v| last(&v.type_name).to_string()));
    }
    seen
}

/// The model with only what `product` uses: the part definitions of the product line's
/// packages that `product` does not reach are dropped (other products, unselected product
/// features, unused modules and variants) with the state machines whose subject they are, packages left empty are dropped with the imports
/// of them. Other packages (libraries, sysml-std) are kept whole.
pub fn product_slice(model: &Model, product: &str) -> Result<Model, String> {
    let scoped = crate::scope::unique_names(model);
    let sliced = slice(&scoped.model, scoped.name_of(product));
    sliced
        .map(|m| Model {
            checked: model.checked,
            ..scoped.as_written(m)
        })
        .map_err(|e| scoped.readable(&e))
}

fn slice(model: &Model, product: &str) -> Result<Model, String> {
    let idx = PlIndex::new(model);
    if idx.role(product) != Some(PlRole::Product) {
        let known: Vec<String> = idx
            .with_role(PlRole::Product)
            .iter()
            .map(|p| p.name.clone())
            .collect();
        return Err(format!(
            "`{product}` is not a product of this model (products: {})",
            if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            }
        ));
    }
    let keep = reachable(&idx, product);
    let pl_pkgs: BTreeSet<String> = idx
        .defs
        .values()
        .filter(|(_, d)| d.pl.is_some())
        .map(|(p, _)| p.to_string())
        .collect();
    let mut dropped = BTreeSet::new();
    let mut packages = Vec::new();
    for pkg in &model.packages {
        if !pl_pkgs.contains(&pkg.name) {
            packages.push(pkg.clone());
            continue;
        }
        let mut p = pkg.clone();
        p.members.retain(|m| match m {
            PackageMember::PartDef(d) => keep.contains(&d.name),
            // A state machine goes with its subject: one on a module the product lacks is dropped.
            PackageMember::StateDef(s) => s
                .subject_type
                .as_deref()
                .map(last)
                .is_none_or(|t| keep.contains(t) || idx.get(t).is_none_or(|d| d.pl.is_none())),
            _ => true,
        });
        let had_parts = pkg
            .members
            .iter()
            .any(|m| matches!(m, PackageMember::PartDef(_)));
        let has_parts = p
            .members
            .iter()
            .any(|m| matches!(m, PackageMember::PartDef(_)));
        let only_parts = pkg
            .members
            .iter()
            .all(|m| matches!(m, PackageMember::PartDef(_)));
        if had_parts && !has_parts && only_parts {
            dropped.insert(p.name.clone());
        } else {
            packages.push(p);
        }
    }
    let gone: BTreeSet<String> = idx
        .defs
        .iter()
        .filter(|(n, (_, d))| d.pl.is_some() && !keep.contains(*n))
        .map(|(n, _)| n.to_string())
        .collect();
    drop_dependents(&model.packages, &mut packages, &pl_pkgs, gone, &mut dropped);
    for p in &mut packages {
        p.imports
            .retain(|i| !dropped.contains(simple_pkg(&i.target)));
    }
    Ok(Model::new(packages))
}

/// The types a part definition is built on: what it specializes and the types of its usages.
fn part_def_types(d: &PartDef) -> Vec<String> {
    fn usage(u: &PartUsage, out: &mut Vec<String>) {
        out.extend(u.type_names.iter().map(|t| last(t).to_string()));
        u.nested_parts.iter().for_each(|n| usage(n, out));
    }
    let mut out: Vec<String> = d.specializes.iter().map(|s| last(s).to_string()).collect();
    d.parts.iter().for_each(|u| usage(u, &mut out));
    out
}

/// Outside the product line's packages, drops what only the dropped part definitions `gone` gave a reason
/// to be: a part definition built on one of them (a mission context around another product), then a
/// requirement every satisfier of which is gone (it concerns parts this product lacks; one with no
/// satisfier stays, as in the full model), the verifications and satisfy statements of such a
/// requirement, and a package this leaves empty (named in `dropped`, so its imports go too).
fn drop_dependents(
    full: &[Package],
    packages: &mut Vec<Package>,
    pl_pkgs: &BTreeSet<String>,
    mut gone: BTreeSet<String>,
    dropped: &mut BTreeSet<String>,
) {
    // every part definition of the full model: the satisfiers of a requirement include the dropped ones
    let parts = |pkgs: &[Package]| -> Vec<PartDef> {
        pkgs.iter()
            .flat_map(|p| p.members.iter())
            .filter_map(|m| match m {
                PackageMember::PartDef(d) => Some(d.clone()),
                _ => None,
            })
            .collect()
    };
    let all = parts(full);
    loop {
        let more: Vec<String> = all
            .iter()
            .filter(|d| {
                !gone.contains(&d.name) && part_def_types(d).iter().any(|t| gone.contains(t))
            })
            .map(|d| d.name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        gone.extend(more);
    }
    let mut satisfiers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for d in &all {
        for s in &d.satisfies {
            satisfiers
                .entry(last(&s.requirement).to_string())
                .or_default()
                .push(d.name.clone());
        }
    }
    let gone_reqs: BTreeSet<String> = satisfiers
        .iter()
        .filter(|(_, by)| by.iter().all(|b| gone.contains(b)))
        .map(|(r, _)| r.clone())
        .collect();
    let req_gone = |r: &str| gone_reqs.contains(last(r));
    packages.retain_mut(|p| {
        if pl_pkgs.contains(&p.name) {
            return true;
        }
        let before = p.members.len();
        p.members.retain(|m| match m {
            PackageMember::PartDef(d) => !gone.contains(&d.name),
            PackageMember::RequirementDef(r) => !gone_reqs.contains(&r.name),
            PackageMember::VerificationDef(v) => {
                v.verifies.is_empty() || !v.verifies.iter().all(|s| req_gone(&s.requirement))
            }
            PackageMember::Satisfy(s) => !req_gone(&s.requirement),
            _ => true,
        });
        for m in &mut p.members {
            if let PackageMember::PartDef(d) = m {
                d.satisfies.retain(|s| !req_gone(&s.requirement));
                d.verifies.retain(|s| !req_gone(&s.requirement));
            }
        }
        if before > 0 && p.members.is_empty() {
            dropped.insert(p.name.clone());
            return false;
        }
        true
    });
}

fn simple_pkg(target: &str) -> &str {
    target.split("::").next().unwrap_or(target)
}

/// Adds `package <Core>ProductLine` with `variation part def <Core>Products` (one variant per
/// product) and a context `part def <Core>ProductChoice { part product : <Core>Products; }`, so
/// tools and the design-space operators (`refute`, `trade-study`) see the products as one
/// SysML variation.
pub fn with_product_variation(model: &Model) -> Result<Model, String> {
    let scoped = crate::scope::unique_names(model);
    product_variation(&scoped.model).map(|m| Model {
        checked: model.checked,
        ..scoped.as_written(m)
    })
}

fn product_variation(model: &Model) -> Result<Model, String> {
    let idx = PlIndex::new(model);
    let products = idx.with_role(PlRole::Product);
    if products.is_empty() {
        return Err("no product (`role = \"product\"`) in this model".to_string());
    }
    let core = idx
        .with_role(PlRole::Core)
        .first()
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "Line".to_string());
    let mut imports: Vec<Import> = Vec::new();
    for p in &products {
        if let Some(pkg) = idx.package_of(&p.name) {
            if !imports.iter().any(|i| i.target == pkg) {
                imports.push(Import::private_star(pkg));
            }
        }
    }
    if let Some(pkg) = idx.package_of(&core) {
        if !imports.iter().any(|i| i.target == pkg) {
            imports.push(Import::private_star(pkg));
        }
    }
    let variation = PartDef {
        name: format!("{core}Products"),
        is_variation: true,
        specializes: vec![core.clone()],
        doc: Some(format!("The products of the {core} product line as one SysML variation (generated by `emit --as-variation`).")),
        variants: products
            .iter()
            .map(|p| VariantPart { name: lower_first(&p.name), type_name: p.name.clone(), doc: None })
            .collect(),
        ..Default::default()
    };
    let context = PartDef {
        name: format!("{core}ProductChoice"),
        doc: Some("Design-space context: one product of the line.".to_string()),
        parts: vec![PartUsage {
            name: Some("product".to_string()),
            type_names: vec![format!("{core}Products")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut out = model.clone();
    out.packages.push(Package {
        name: format!("{core}ProductLine"),
        imports,
        members: vec![
            PackageMember::PartDef(variation),
            PackageMember::PartDef(context),
        ],
        ..Default::default()
    });
    Ok(out)
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
