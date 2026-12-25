//! The rules for product lines, PL001-PL008 (`rsysdsl lint`).

use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::names::last;
use sysml_ir::products::{Origin, PlIndex};
use sysml_ir::{Model, PartDef, PartUsage, PlMark, PlRole, Severity};

use crate::finding::LintFinding;

fn finding(
    code: &str,
    sev: Severity,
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
    for d in idx.defs() {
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
            out.push(finding("PL001", Severity::Warning, idx, &m.name,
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
            out.push(finding("PL006", Severity::Warning, idx, &m.name,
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
            out.push(finding("PL002", Severity::Error, idx, &f.name,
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
                Severity::Warning,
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
            out.push(finding("PL003", Severity::Error, idx, &f.name,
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
            out.push(finding("PL003", Severity::Error, idx, &p.name,
                format!("usage `{name}` is declared by both `{a}` and `{b}` in product `{}`", p.name),
                "Rename one of the usages; product features selected together must not declare the same name."));
        }
        let specific: Vec<String> = us
            .iter()
            .filter(|u| u.origin == Origin::ProductSpecific)
            .map(|u| format!("{}: {}", u.name, u.ty))
            .collect();
        if !specific.is_empty() {
            out.push(finding("PL004", Severity::Info, idx, &p.name,
                format!("product-specific parts of `{}`: {}", p.name, specific.join(", ")),
                "Fine when only this product needs them; if several products do, make them a product feature."));
        }
        for pu in p.parts.iter().filter(|u| {
            !u.redefines.is_empty() && (!u.attributes.is_empty() || !u.nested_parts.is_empty())
        }) {
            out.push(finding("PL005", Severity::Warning, idx, &p.name,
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
            out.push(finding("PL008", Severity::Warning, idx, &p.name,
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
                Severity::Error,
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
                Severity::Error,
                idx,
                &p.name,
                format!("product `{}` selects `{f}`, which requires `{r}`", p.name),
                "Add the required product feature to the product.",
            ));
        }
        for x in exc.iter().filter(|x| names.contains(*x)) {
            out.push(finding(
                "PL007",
                Severity::Error,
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
