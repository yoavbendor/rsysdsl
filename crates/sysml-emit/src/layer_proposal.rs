//! `rsysdsl layer`: a layering proposal for an existing mixed product model.
//!
//! Input: a model whose products are part definitions that share a base (usually listed by a
//! `variation part def`), with every product's parts and differences in one place. Output: what
//! the layered model (`#[sysml::module]` / `product_core` / `feature` / `product`, PATTERNS
//! Pattern 11) would hold:
//!
//! - **core**: part usages every product has;
//! - **module variants**: a core usage whose type differs between products, or whose type has a
//!   `variation` of its own (configuration choices such as battery packs);
//! - **feature candidates**: the other usages, grouped by the exact set of products that have them
//!   (usages that always come together form one candidate; a group of one product may also be a
//!   product-specific part);
//! - **product attributes**: the attributes each product sets itself, which tell products with the
//!   same hardware apart (PL008).
//!
//! It is a proposal: names are suggestions and nothing is rewritten.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sysml_ir::Model;

use crate::roles::RoleIndex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreSlot {
    pub usage: String,
    pub module: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleVariantCandidate {
    pub usage: String,
    pub module: String,
    /// `Type` per product where the product uses another type than `module`.
    pub by_product: BTreeMap<String, String>,
    /// Variants listed by a `variation` of `module` (a configuration choice, not fixed per product).
    pub from_variation: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureCandidate {
    pub name: String,
    pub products: Vec<String>,
    /// `usage: Type`
    pub parts: Vec<String>,
    /// True when only one product has these parts: a product feature or a product-specific part.
    pub single_product: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerProposal {
    /// Where the products came from (`variation X`, `--products`).
    pub source: String,
    pub products: Vec<String>,
    pub core: Vec<CoreSlot>,
    pub module_variants: Vec<ModuleVariantCandidate>,
    pub features: Vec<FeatureCandidate>,
    /// Attributes each product declares or redefines itself.
    pub product_attributes: BTreeMap<String, Vec<String>>,
}

fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in s.chars() {
        if c == '_' || c == '-' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The products: `explicit` if given, else the variants of the `variation` (named, or the one whose
/// variants carry the most parts).
pub fn find_products(
    model: &Model,
    explicit: &[String],
    variation: Option<&str>,
) -> Result<(Vec<String>, String), String> {
    let scoped = sysml_ir::scope::unique_names(model);
    let explicit = names_of(&scoped, explicit);
    let variation = variation.map(|v| scoped.name_of(v));
    let found = products_of(&scoped.model, &explicit, variation);
    let (products, source) = found.map_err(|e| scoped.readable(&e))?;
    let products = products.iter().map(|p| scoped.readable(p)).collect();
    Ok((products, scoped.readable(&source)))
}

fn names_of(scoped: &sysml_ir::scope::Scoped, names: &[String]) -> Vec<String> {
    let name = |n: &String| scoped.name_of(n).to_string();
    names.iter().map(name).collect()
}

fn products_of(
    model: &Model,
    explicit: &[String],
    variation: Option<&str>,
) -> Result<(Vec<String>, String), String> {
    let idx = RoleIndex::new(model);
    if !explicit.is_empty() {
        if let Some(missing) = explicit.iter().find(|p| idx.get(p).is_none()) {
            return Err(format!("no part definition `{missing}`"));
        }
        return Ok((explicit.to_vec(), "--products".into()));
    }
    let variations: Vec<_> = idx
        .defs()
        .filter(|d| d.is_variation && !d.variants.is_empty())
        .collect();
    let size = |v: &&&sysml_ir::PartDef| -> usize {
        v.variants
            .iter()
            .filter_map(|x| idx.get(&x.type_name))
            .map(|d| idx.effective_parts(d).len())
            .sum()
    };
    let chosen = match variation {
        Some(name) => variations
            .iter()
            .find(|v| v.name == name)
            .copied()
            .ok_or_else(|| {
                let names: Vec<_> = variations.iter().map(|v| v.name.as_str()).collect();
                format!("no variation `{name}`; variations: {}", names.join(", "))
            })?,
        None => variations.iter().max_by_key(size).copied().ok_or(
            "no `variation part def` lists the products: pass them with --products A,B,C"
                .to_string(),
        )?,
    };
    let products = chosen
        .variants
        .iter()
        .map(|v| v.type_name.clone())
        .collect();
    Ok((products, format!("variation {}", chosen.name)))
}

/// Each product's part usages (`usage -> type`), own and inherited, without the reference a product
/// may hold to its own base (`part base : ToolBase`).
fn usages(idx: &RoleIndex<'_>, product: &str) -> BTreeMap<String, String> {
    let Some(def) = idx.get(product) else {
        return BTreeMap::new();
    };
    let lineage: BTreeSet<String> = idx.lineage(def).iter().map(|d| d.name.clone()).collect();
    idx.effective_parts(def)
        .into_iter()
        .filter_map(|p| p.type_name.map(|t| (p.key, t)))
        .filter(|(_, t)| !lineage.contains(t))
        .collect()
}

fn own_attributes(idx: &RoleIndex<'_>, product: &str) -> Vec<String> {
    idx.get(product)
        .map(|d| {
            d.attributes
                .iter()
                .filter_map(|a| a.name.clone().or_else(|| a.redefines.first().cloned()))
                .collect()
        })
        .unwrap_or_default()
}

/// The proposal for `products` (from [`find_products`]).
pub fn propose_layers(model: &Model, products: &[String], source: &str) -> LayerProposal {
    let products = names_of(&sysml_ir::scope::unique_names(model), products);
    sysml_ir::scope::analyze(model, |model| layers(model, &products, source))
}

fn layers(model: &Model, products: &[String], source: &str) -> LayerProposal {
    let idx = RoleIndex::new(model);
    let per: BTreeMap<&String, BTreeMap<String, String>> =
        products.iter().map(|p| (p, usages(&idx, p))).collect();
    let all_keys: BTreeSet<&String> = per.values().flat_map(|m| m.keys()).collect();
    let mut core = Vec::new();
    let mut module_variants = Vec::new();
    let mut groups: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();
    for key in all_keys {
        let have: Vec<&String> = products
            .iter()
            .filter(|p| per[p].contains_key(key))
            .collect();
        if have.len() < products.len() {
            let parts = groups
                .entry(have.iter().map(|p| p.to_string()).collect())
                .or_default();
            parts.push(format!("{key}: {}", per[have[0]][key]));
            continue;
        }
        let mut count: BTreeMap<&String, usize> = BTreeMap::new();
        for p in products {
            *count.entry(&per[p][key]).or_default() += 1;
        }
        let module = count
            .iter()
            .max_by_key(|(_, n)| **n)
            .map(|(t, _)| (*t).clone())
            .unwrap_or_default();
        let by_product: BTreeMap<String, String> = products
            .iter()
            .filter(|p| per[p][key] != module)
            .map(|p| (p.clone(), per[p][key].clone()))
            .collect();
        let from_variation: Vec<String> = idx
            .defs()
            .filter(|d| d.is_variation && d.specializes.contains(&module))
            .flat_map(|d| d.variants.iter().map(|v| v.type_name.clone()))
            .collect();
        if !by_product.is_empty() || !from_variation.is_empty() {
            module_variants.push(ModuleVariantCandidate {
                usage: key.clone(),
                module: module.clone(),
                by_product,
                from_variation,
            });
        }
        core.push(CoreSlot {
            usage: key.clone(),
            module,
        });
    }
    let features = groups
        .into_iter()
        .map(|(products, parts)| {
            let first = parts[0].split(':').next().unwrap_or("x").to_string();
            FeatureCandidate {
                name: format!("Feat{}", pascal(&first)),
                single_product: products.len() == 1,
                products,
                parts,
            }
        })
        .collect();
    let product_attributes = products
        .iter()
        .map(|p| (p.clone(), own_attributes(&idx, p)))
        .collect();
    LayerProposal {
        source: source.to_string(),
        products: products.to_vec(),
        core,
        module_variants,
        features,
        product_attributes,
    }
}

/// The proposal as markdown, in the order a layered model is written.
pub fn layer_proposal_markdown(p: &LayerProposal) -> String {
    let mut s = format!("# Layering proposal\n\nProducts ({}): {}\n\n## Product core\n\n| Usage | Module |\n|---|---|\n", p.source, p.products.join(", "));
    for c in &p.core {
        s += &format!("| {} | {} |\n", c.usage, c.module);
    }
    s += "\n## Module variants\n\n";
    if p.module_variants.is_empty() {
        s += "None found.\n";
    }
    for v in &p.module_variants {
        s += &format!("- `{}: {}`", v.usage, v.module);
        if !v.by_product.is_empty() {
            let per: Vec<String> = v
                .by_product
                .iter()
                .map(|(p, t)| format!("{p} uses {t}"))
                .collect();
            s += &format!(": {}", per.join("; "));
        }
        if !v.from_variation.is_empty() {
            s += &format!(" (a variation lists {})", v.from_variation.join(", "));
        }
        s += "\n";
    }
    s += "\n## Product feature candidates\n\n| Candidate | Products | Parts |\n|---|---|---|\n";
    for f in &p.features {
        let one = if f.single_product {
            " (one product: a feature or a product-specific part)"
        } else {
            ""
        };
        s += &format!(
            "| {}{one} | {} | {} |\n",
            f.name,
            f.products.join(", "),
            f.parts.join(", ")
        );
    }
    s += "\n## Product attributes (what tells products apart besides hardware)\n\n";
    for (prod, attrs) in &p.product_attributes {
        s += &format!(
            "- {prod}: {}\n",
            if attrs.is_empty() {
                "none".to_string()
            } else {
                attrs.join(", ")
            }
        );
    }
    s
}
