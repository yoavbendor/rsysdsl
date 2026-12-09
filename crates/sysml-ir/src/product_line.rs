//! Product-line roles: modules -> product core + product features -> products.
//!
//! A product line is layered the way engineering and project management think about it:
//! a library of **modules** (and named module variants), one **product core** built from base
//! modules, **product features** (a capability with its requirements, delivered by optional
//! modules wired to the core) and **products** (the core + the product features they have +
//! the module variants they pick + any product-specific parts).
//!
//! Every role is carried in the `.sysml` as `@SysmlStdProductLine::PlElement { role = ...; }`
//! on the part definition, so `product-matrix`, `lint` and `view` work on `--files` input and
//! the lifter round-trips the roles. Base / optional / product-specific is a property of a
//! *usage* (where it lives), never of a module: one module can be used many times under
//! different names.

use serde::{Deserialize, Serialize};

use crate::ir::{AttributeUsage, Import, MetadataDef, Package, PackageMember};

/// Name of the library package defining [`PL_ELEMENT_DEF`]. It carries the `SysmlStd` prefix
/// so `emit --omit-std` leaves it out and `rsysdsl` re-attaches it.
pub const PRODUCT_LINE_PACKAGE: &str = "SysmlStdProductLine";
/// `metadata def` inside [`PRODUCT_LINE_PACKAGE`].
pub const PL_ELEMENT_DEF: &str = "PlElement";

/// The product-line role of a part definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlRole {
    /// A library module (`#[sysml::module]`).
    Module,
    /// A named variant of a module (`#[sysml::module(variant_of = M)]`), specializing it.
    ModuleVariant,
    /// The product core (`#[sysml::product_core]`): base-module usages shared by every product.
    Core,
    /// A product feature (`#[sysml::feature(core = C)]`): specializes the core, adds optional
    /// module usages and their wiring to the core.
    Feature,
    /// A named variant of a product feature (`#[sysml::feature(variant_of = F)]`).
    FeatureVariant,
    /// A product (`#[sysml::product(core = C, features(...))]`).
    Product,
}

impl PlRole {
    pub const ALL: [PlRole; 6] = [
        PlRole::Module,
        PlRole::ModuleVariant,
        PlRole::Core,
        PlRole::Feature,
        PlRole::FeatureVariant,
        PlRole::Product,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            PlRole::Module => "module",
            PlRole::ModuleVariant => "module_variant",
            PlRole::Core => "core",
            PlRole::Feature => "feature",
            PlRole::FeatureVariant => "feature_variant",
            PlRole::Product => "product",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }

    /// The two roles that are a variant of another element (`variantOf` is set).
    pub const fn is_variant(self) -> bool {
        matches!(self, PlRole::ModuleVariant | PlRole::FeatureVariant)
    }

    /// A product feature or a variant of one.
    pub const fn is_feature(self) -> bool {
        matches!(self, PlRole::Feature | PlRole::FeatureVariant)
    }

    /// A module or a variant of one.
    pub const fn is_module(self) -> bool {
        matches!(self, PlRole::Module | PlRole::ModuleVariant)
    }
}

/// `@SysmlStdProductLine::PlElement { role = "..."; variantOf = "..."; requires = "..."; excludes = "..."; }`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlMark {
    pub role: PlRole,
    /// For a variant: the module or product feature it is a variant of (unqualified name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_of: Option<String>,
    /// For a product feature: the product features a product must also have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// For a product feature: the product features a product must not also have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excludes: Vec<String>,
}

impl PlMark {
    pub fn new(role: PlRole) -> Self {
        Self {
            role,
            variant_of: None,
            requires: Vec::new(),
            excludes: Vec::new(),
        }
    }
}

/// `library package SysmlStdProductLine` defining the `PlElement` metadata.
pub fn product_line_metadata_package() -> Package {
    let attr = |name: &str| AttributeUsage {
        name: Some(name.to_string()),
        type_name: Some("String".to_string()),
        ..Default::default()
    };
    Package {
        name: PRODUCT_LINE_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "Product-line roles read by rsysdsl product-matrix, lint and view: modules (and module variants) build a product core; product features specialize the core with optional modules; a product specializes the core and the product features it has."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: PL_ELEMENT_DEF.to_string(),
            doc: Some(
                "role: module | module_variant | core | feature | feature_variant | product. variantOf: the module or product feature a variant specializes. requires / excludes: space-separated product feature names."
                    .to_string(),
            ),
            attributes: vec![
                attr("role"),
                attr("variantOf"),
                attr("requires"),
                attr("excludes"),
            ],
            ..Default::default()
        })],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_round_trip_through_their_names() {
        for r in PlRole::ALL {
            assert_eq!(PlRole::parse(r.as_str()), Some(r));
        }
        assert_eq!(PlRole::parse("platform"), None);
    }
}
