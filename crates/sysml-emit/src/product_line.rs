//! Product lines: modules -> product core + product features -> products.
//!
//! Reads the `@SysmlStdProductLine::PlElement` roles ([`sysml_ir::PlMark`]) of a model and
//! resolves every product to the usages it has and where each comes from: the product core,
//! a product feature (or a variant of one), or the product itself (a product-specific part),
//! and whether a module variant replaced the declared module (`adapt`). On top of that:
//!
//! - [`product_matrix`]: the products x usages table, the product features and the products
//!   (`rsysdsl product-matrix`);
//! - [`pl_lint_findings`]: rules PL001-PL008 (`rsysdsl lint`);
//! - [`product_slice`]: the model with only what one product uses (`emit --product`,
//!   `budget --product`, ...);
//! - [`with_product_variation`]: the classic SysML `variation` over the products, for tools and
//!   design-space operators that expect one (`emit --as-variation`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::last;
use sysml_ir::{
    Import, Model, Package, PackageMember, PartDef, PartUsage, PlMark, PlRole, VariantPart,
};

use crate::lint::{LintFinding, LintSeverity};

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

    fn package_of(&self, name: &str) -> Option<&'a str> {
        self.defs.get(last(name)).map(|(p, _)| *p)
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
// product-matrix
// ---------------------------------------------------------------------------------------------

/// One row of the matrix: a usage declared by the core, a product feature or a product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixRow {
    pub usage: String,
    pub module: String,
    /// `core`, the product feature's name, or `product-specific`.
    pub layer: String,
    /// One cell per product (same order as [`ProductMatrix::products`]): `core`, the selected
    /// product feature, `specific`, `-`, with `-> <variant>` when a module variant replaced the
    /// module.
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureRow {
    pub feature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_of: Option<String>,
    /// `usage: Module` for every optional-module usage it adds or adapts.
    pub modules: Vec<String>,
    pub requires: Vec<String>,
    pub excludes: Vec<String>,
    /// Requirements the product feature satisfies.
    pub requirements: Vec<String>,
    pub products: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductRow {
    pub product: String,
    pub features: Vec<String>,
    /// `usage -> Variant` for every module variant the product picks (directly or through a
    /// product feature variant).
    pub adaptations: Vec<String>,
    /// `usage: Type` for every product-specific part.
    pub product_specific: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductMatrix {
    pub core: Option<String>,
    pub products: Vec<String>,
    pub rows: Vec<MatrixRow>,
    pub features: Vec<FeatureRow>,
    pub product_rows: Vec<ProductRow>,
}

fn cell(idx: &PlIndex<'_>, product: &PartDef, u: &ResolvedUsage) -> String {
    let base = match &u.origin {
        Origin::Core => "core".to_string(),
        Origin::Feature(root) => idx
            .selected_features(product)
            .into_iter()
            .find(|f| idx.root_feature(f) == *root)
            .unwrap_or_else(|| root.clone()),
        Origin::ProductSpecific => "specific".to_string(),
    };
    if u.ty != u.module {
        format!("{base} -> {}", u.ty)
    } else {
        base
    }
}

fn layer_label(o: &Origin) -> String {
    match o {
        Origin::Core => "core".to_string(),
        Origin::Feature(f) => f.clone(),
        Origin::ProductSpecific => "product-specific".to_string(),
    }
}

/// The products x usages matrix, the product features and the products of a product line.
pub fn product_matrix(model: &Model) -> ProductMatrix {
    sysml_ir::scope::analyze(model, matrix)
}

fn matrix(model: &Model) -> ProductMatrix {
    let idx = PlIndex::new(model);
    let products = idx.with_role(PlRole::Product);
    let resolved: Vec<Vec<ResolvedUsage>> =
        products.iter().map(|p| idx.resolve(&p.name).0).collect();
    // Rows: core usages, then each product feature's, then product-specific ones.
    let mut keys: Vec<(Origin, String, String, String)> = Vec::new();
    let mut push_key = |u: &ResolvedUsage| {
        let k = (
            u.origin.clone(),
            u.declared_in.clone(),
            u.name.clone(),
            u.module.clone(),
        );
        if !keys.contains(&k) {
            keys.push(k);
        }
    };
    if let Some(core) = idx.with_role(PlRole::Core).first() {
        idx.resolve(&core.name).0.iter().for_each(&mut push_key);
    }
    for f in idx.with_role(PlRole::Feature) {
        idx.resolve(&f.name)
            .0
            .iter()
            .filter(|u| u.origin != Origin::Core)
            .for_each(&mut push_key);
    }
    resolved.iter().flatten().for_each(&mut push_key);
    keys.sort_by_key(|k| match &k.0 {
        Origin::Core => 0,
        Origin::Feature(_) => 1,
        Origin::ProductSpecific => 2,
    });
    let rows = keys
        .iter()
        .map(|(origin, declared_in, name, module)| MatrixRow {
            usage: name.clone(),
            module: module.clone(),
            layer: layer_label(origin),
            cells: products
                .iter()
                .zip(&resolved)
                .map(|(p, us)| {
                    us.iter()
                        .find(|u| u.name == *name && u.declared_in == *declared_in)
                        .map(|u| cell(&idx, p, u))
                        .unwrap_or_else(|| "-".to_string())
                })
                .collect(),
        })
        .collect();
    ProductMatrix {
        core: idx.with_role(PlRole::Core).first().map(|c| c.name.clone()),
        products: products.iter().map(|p| p.name.clone()).collect(),
        rows,
        features: feature_rows(&idx, &products),
        product_rows: products
            .iter()
            .zip(&resolved)
            .map(|(p, us)| product_row(&idx, p, us))
            .collect(),
    }
}

fn feature_rows(idx: &PlIndex<'_>, products: &[&PartDef]) -> Vec<FeatureRow> {
    let mut feats = idx.with_role(PlRole::Feature);
    feats.extend(idx.with_role(PlRole::FeatureVariant));
    feats
        .into_iter()
        .map(|f| {
            let m = f.pl.clone().unwrap_or_else(|| PlMark::new(PlRole::Feature));
            FeatureRow {
                feature: f.name.clone(),
                variant_of: m.variant_of.clone(),
                modules: idx
                    .resolve(&f.name)
                    .0
                    .iter()
                    .filter(|u| u.origin != Origin::Core || u.adapted_in.is_some())
                    .map(|u| format!("{}: {}", u.name, u.ty))
                    .collect(),
                requires: m.requires,
                excludes: m.excludes,
                requirements: f
                    .satisfies
                    .iter()
                    .map(|s| last(&s.requirement).to_string())
                    .collect(),
                products: products
                    .iter()
                    .filter(|p| idx.selected_features(p).contains(&f.name))
                    .map(|p| p.name.clone())
                    .collect(),
            }
        })
        .collect()
}

fn product_row(idx: &PlIndex<'_>, p: &PartDef, us: &[ResolvedUsage]) -> ProductRow {
    ProductRow {
        product: p.name.clone(),
        features: idx.selected_features(p),
        adaptations: us
            .iter()
            .filter(|u| u.ty != u.module)
            .map(|u| format!("{} -> {}", u.name, u.ty))
            .collect(),
        product_specific: us
            .iter()
            .filter(|u| u.origin == Origin::ProductSpecific)
            .map(|u| format!("{}: {}", u.name, u.ty))
            .collect(),
    }
}

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|")
}

/// Markdown rendering of [`product_matrix`].
pub fn product_matrix_markdown(m: &ProductMatrix) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Product line{}\n",
        m.core
            .as_ref()
            .map(|c| format!(": {c}"))
            .unwrap_or_default()
    );
    if m.products.is_empty() {
        let _ = writeln!(out, "No product (`@SysmlStdProductLine::PlElement {{ role = \"product\"; }}`) in this model.");
        return out;
    }
    let _ = writeln!(out, "## Products x usages\n");
    let _ = writeln!(
        out,
        "| Usage | Module | Layer | {} |",
        m.products.join(" | ")
    );
    let _ = writeln!(out, "|---|---|---|{}", "---|".repeat(m.products.len()));
    for r in &m.rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            md_escape(&r.usage),
            md_escape(&r.module),
            md_escape(&r.layer),
            r.cells
                .iter()
                .map(|c| md_escape(c))
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }
    let _ = writeln!(out, "\n## Product features\n");
    let _ = writeln!(out, "| Product feature | Variant of | Modules | Requires | Excludes | Requirements | Products |");
    let _ = writeln!(out, "|---|---|---|---|---|---|---|");
    for f in &m.features {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            f.feature,
            f.variant_of.as_deref().unwrap_or(""),
            f.modules.join(", "),
            f.requires.join(", "),
            f.excludes.join(", "),
            f.requirements.join(", "),
            f.products.join(", ")
        );
    }
    let _ = writeln!(out, "\n## Products\n");
    let _ = writeln!(
        out,
        "| Product | Product features | Module variants | Product-specific parts |"
    );
    let _ = writeln!(out, "|---|---|---|---|");
    for p in &m.product_rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            p.product,
            p.features.join(", "),
            p.adaptations.join(", "),
            p.product_specific.join(", ")
        );
    }
    out
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// RFC-4180 CSV of the products x usages table.
pub fn product_matrix_csv(m: &ProductMatrix) -> String {
    let mut out = String::new();
    let mut head = vec![
        "usage".to_string(),
        "module".to_string(),
        "layer".to_string(),
    ];
    head.extend(m.products.iter().cloned());
    let _ = writeln!(
        out,
        "{}",
        head.iter()
            .map(|h| csv_field(h))
            .collect::<Vec<_>>()
            .join(",")
    );
    for r in &m.rows {
        let mut cols = vec![r.usage.clone(), r.module.clone(), r.layer.clone()];
        cols.extend(r.cells.iter().cloned());
        let _ = writeln!(
            out,
            "{}",
            cols.iter()
                .map(|c| csv_field(c))
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    out
}

// ---------------------------------------------------------------------------------------------
// lint: PL001-PL008
// ---------------------------------------------------------------------------------------------

fn finding(
    code: &str,
    sev: LintSeverity,
    idx: &PlIndex<'_>,
    element: &str,
    message: String,
    suggestion: &str,
) -> LintFinding {
    LintFinding {
        code: code.to_string(),
        severity: sev,
        package: idx.package_of(element).unwrap_or("").to_string(),
        element: element.to_string(),
        message,
        suggestion: suggestion.to_string(),
    }
}

/// Every part-usage type and specialization target among the product line's definitions.
fn used_types(idx: &PlIndex<'_>) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    fn usage_types(u: &PartUsage, used: &mut BTreeSet<String>) {
        used.extend(u.type_names.iter().map(|t| last(t).to_string()));
        u.nested_parts.iter().for_each(|n| usage_types(n, used));
    }
    for (_, d) in idx.defs.values() {
        d.parts.iter().for_each(|u| usage_types(u, &mut used));
        used.extend(d.specializes.iter().map(|s| last(s).to_string()));
        used.extend(d.variants.iter().map(|v| last(&v.type_name).to_string()));
    }
    used
}

/// Product-line rules PL001-PL008 (empty for a model without product-line roles).
pub fn pl_lint_findings(model: &Model) -> Vec<LintFinding> {
    sysml_ir::scope::analyze(model, lint_findings)
}

fn lint_findings(model: &Model) -> Vec<LintFinding> {
    let idx = PlIndex::new(model);
    if !idx.is_product_line() {
        return Vec::new();
    }
    let mut out = Vec::new();
    lint_modules(&idx, &mut out);
    lint_features(&idx, &mut out);
    lint_products(&idx, &mut out);
    out
}

fn lint_modules(idx: &PlIndex<'_>, out: &mut Vec<LintFinding>) {
    let used = used_types(idx);
    let mut modules = idx.with_role(PlRole::Module);
    modules.extend(idx.with_role(PlRole::ModuleVariant));
    for m in modules {
        if !used.contains(&m.name) {
            out.push(finding("PL001", LintSeverity::Warning, idx, &m.name,
                format!("module `{}` is not used by the product core, a product feature, a product or a module variant", m.name),
                "Use it (a part usage in the core, a product feature or a product), or remove it from the module library."));
        }
        let is_variant =
            m.pl.as_ref()
                .is_some_and(|p| p.role == PlRole::ModuleVariant);
        let changes = !m.attributes.is_empty()
            || !m.parts.is_empty()
            || !m.ports.is_empty()
            || !m.items.is_empty();
        if is_variant && !changes {
            out.push(finding("PL006", LintSeverity::Warning, idx, &m.name,
                format!("module variant `{}` changes nothing of `{}`", m.name, m.pl.as_ref().and_then(|p| p.variant_of.clone()).unwrap_or_default()),
                "Redefine what differs (`#[sysml::attr(redefines = ...)]`, `#[sysml::part(redefines)]`). If the module has no attribute for it (a processor type, a supplier), add an enum attribute to the module and redefine it in the variant: `#[sysml::attr(redefines = \"processor\", default = Processor::B)]`. If nothing differs, use the module itself."));
        }
    }
}

fn lint_features(idx: &PlIndex<'_>, out: &mut Vec<LintFinding>) {
    let products = idx.with_role(PlRole::Product);
    let selected: BTreeSet<String> = products
        .iter()
        .flat_map(|p| idx.selected_features(p))
        .collect();
    let mut feats = idx.with_role(PlRole::Feature);
    feats.extend(idx.with_role(PlRole::FeatureVariant));
    for f in feats {
        let (us, collisions) = idx.resolve(&f.name);
        let adds_module = us
            .iter()
            .any(|u| u.origin != Origin::Core || u.adapted_in.as_deref() == Some(&f.name));
        // A capability feature (a lunar landing, a mission mode) adds no module of its own: it
        // `requires` the features that deliver the hardware and carries what it is (attributes,
        // performed actions, satisfied requirements).
        let is_capability = f.pl.as_ref().is_some_and(|m| !m.requires.is_empty())
            && (!f.attributes.is_empty() || !f.performs.is_empty() || !f.satisfies.is_empty());
        if !adds_module && !is_capability {
            out.push(finding("PL002", LintSeverity::Error, idx, &f.name,
                format!("product feature `{}` adds no module", f.name),
                "A product feature is delivered by optional modules: add their part usages (and their wiring to the core). A capability that only needs other features' modules `requires(...)` them and says what it is (an attribute, a `perform`, a `satisfy`)."));
        }
        let parent_selected = |n: &str| {
            idx.with_role(PlRole::FeatureVariant).iter().any(|v| {
                v.pl.as_ref().and_then(|m| m.variant_of.as_deref()) == Some(n)
                    && selected.contains(&v.name)
            })
        };
        if !selected.contains(&f.name) && !parent_selected(&f.name) {
            out.push(finding(
                "PL002",
                LintSeverity::Warning,
                idx,
                &f.name,
                format!(
                    "no product has product feature `{}` (or a variant of it)",
                    f.name
                ),
                "Add it to a product's `features(...)`, or remove it.",
            ));
        }
        for (name, a, b) in collisions {
            out.push(finding("PL003", LintSeverity::Error, idx, &f.name,
                format!("usage `{name}` is declared by both `{a}` and `{b}`: two parts would collide"),
                "Give each usage its own name (a module may be used many times under different names), or redefine (`adapt`) the existing one."));
        }
    }
}

fn lint_products(idx: &PlIndex<'_>, out: &mut Vec<LintFinding>) {
    let mut shapes: BTreeMap<String, String> = BTreeMap::new();
    for p in idx.with_role(PlRole::Product) {
        let (us, collisions) = idx.resolve(&p.name);
        for (name, a, b) in collisions {
            out.push(finding("PL003", LintSeverity::Error, idx, &p.name,
                format!("usage `{name}` is declared by both `{a}` and `{b}` in product `{}`", p.name),
                "Rename one of the usages; product features selected together must not declare the same name."));
        }
        let specific: Vec<String> = us
            .iter()
            .filter(|u| u.origin == Origin::ProductSpecific)
            .map(|u| format!("{}: {}", u.name, u.ty))
            .collect();
        if !specific.is_empty() {
            out.push(finding("PL004", LintSeverity::Info, idx, &p.name,
                format!("product-specific parts of `{}`: {}", p.name, specific.join(", ")),
                "Fine when only this product needs them; if several products do, make them a product feature."));
        }
        for pu in p.parts.iter().filter(|u| {
            !u.redefines.is_empty() && (!u.attributes.is_empty() || !u.nested_parts.is_empty())
        }) {
            out.push(finding("PL005", LintSeverity::Warning, idx, &p.name,
                format!("product `{}` changes the inside of `{}` in place", p.name, pu.redefines[0]),
                "Make the change a module variant in the module library (`#[sysml::module(variant_of = ...)]`) and pick it with `adapt(...)`."));
        }
        lint_selection(idx, p, out);
        // A product is told apart by its parts and by what it states itself: its own attribute
        // values (a destination, a mission profile) and the requirements it satisfies.
        let mut shape: Vec<String> = us.iter().map(|u| format!("{}:{}", u.name, u.ty)).collect();
        shape.extend(p.attributes.iter().map(|a| {
            let name = a
                .name
                .clone()
                .or_else(|| a.redefines.first().cloned())
                .unwrap_or_default();
            format!("attr {name}={}", a.value.clone().unwrap_or_default())
        }));
        shape.extend(
            p.satisfies
                .iter()
                .map(|s| format!("satisfy {}", s.requirement)),
        );
        shape.sort();
        let key = shape.join(",");
        if let Some(other) = shapes.get(&key) {
            out.push(finding("PL008", LintSeverity::Warning, idx, &p.name,
                format!("products `{other}` and `{}` have the same parts, attribute values and satisfied requirements", p.name),
                "Merge them, or model what tells them apart: a product feature, a module variant, a product-specific part, or (same hardware, different use) the product's own attributes (`#[sysml::attr]`, e.g. a destination) and the requirements it satisfies."));
        } else {
            shapes.insert(key, p.name.clone());
        }
    }
}

/// PL007: the same rules `rustc` checks for `#[sysml::product]`, on any `.sysml` input.
fn lint_selection(idx: &PlIndex<'_>, p: &PartDef, out: &mut Vec<LintFinding>) {
    let feats = idx.selected_features(p);
    let mut names: BTreeSet<String> = feats.iter().cloned().collect();
    names.extend(feats.iter().map(|f| idx.root_feature(f)));
    let core = idx.core_of(&p.name);
    for f in &feats {
        if idx.core_of(f) != core {
            out.push(finding(
                "PL007",
                LintSeverity::Error,
                idx,
                &p.name,
                format!(
                    "product `{}` selects `{f}`, a product feature of another product core",
                    p.name
                ),
                "A product's features must specialize the product's own core.",
            ));
        }
        let Some(m) = idx.get(f).and_then(|d| d.pl.clone()) else {
            continue;
        };
        let (req, exc) = effective_rules(idx, f, &m);
        for r in req.iter().filter(|r| !names.contains(*r)) {
            out.push(finding(
                "PL007",
                LintSeverity::Error,
                idx,
                &p.name,
                format!("product `{}` selects `{f}`, which requires `{r}`", p.name),
                "Add the required product feature to the product.",
            ));
        }
        for x in exc.iter().filter(|x| names.contains(*x)) {
            out.push(finding(
                "PL007",
                LintSeverity::Error,
                idx,
                &p.name,
                format!(
                    "product `{}` selects `{f}` together with `{x}`, which it excludes",
                    p.name
                ),
                "Drop one of the two product features.",
            ));
        }
    }
}

/// A product feature variant without its own `requires`/`excludes` inherits its parent's.
fn effective_rules(idx: &PlIndex<'_>, f: &str, m: &PlMark) -> (Vec<String>, Vec<String>) {
    let parent = m
        .variant_of
        .as_ref()
        .and_then(|v| idx.get(v))
        .and_then(|d| d.pl.clone());
    let pick = |own: &Vec<String>, inh: Option<Vec<String>>| {
        if own.is_empty() {
            inh.unwrap_or_default()
        } else {
            own.clone()
        }
    };
    let _ = f;
    (
        pick(&m.requires, parent.as_ref().map(|p| p.requires.clone())),
        pick(&m.excludes, parent.as_ref().map(|p| p.excludes.clone())),
    )
}

// ---------------------------------------------------------------------------------------------
// product slice and the generated variation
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
    let scoped = sysml_ir::scope::unique_names(model);
    let sliced = slice(&scoped.model, scoped.name_of(product));
    sliced
        .map(|m| scoped.as_written(m))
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
    let scoped = sysml_ir::scope::unique_names(model);
    product_variation(&scoped.model).map(|m| scoped.as_written(m))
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
