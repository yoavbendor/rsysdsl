//! The products x usages table, the product features and the products (`rsysdsl product-matrix`).

use serde::{Deserialize, Serialize};
use std::fmt::Write;
use sysml_ir::names::last;
use sysml_ir::products::{Origin, PlIndex, ResolvedUsage};
use sysml_ir::{Model, PartDef, PlMark, PlRole};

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
