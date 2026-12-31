//! 1:1 Deterministic IR -> OMG SysML v2 textual notation emitter: the packages and what stands in them.

use std::collections::BTreeSet;

use sysml_ir::metadata::*;
use sysml_ir::names::escape_qualified;
use sysml_ir::*;

pub use sysml_ir::names::escape_sysml_name;

use crate::attributes::*;
use crate::behavior::{action_def, state_def};
use crate::requirements::*;
use crate::structure::*;
use crate::text::{definition, of_type, when, Text};

/// Emit a complete `Model` (one or more packages) into deterministic OMG SysML v2 text.
///
/// Requirement references in `satisfy` / `verify` that point into another package the owning
/// package does not import are emitted fully qualified (`satisfy OtherPkg::Req;`), so a
/// cross-package `#[sysml::satisfy]` resolves without a manual `#[sysml::import]`.
/// Packages using unqualified `ScalarValues` types (`Real`, `Integer`, `Boolean`, `String`)
/// get `private import ScalarValues::*;` automatically, and undefined `custom_unit` symbols
/// are declared in an auto-included `library package CustomUnitMetadata`.
pub fn emit_model(model: &Model) -> String {
    let text = joined(emit_packages_separately(model));
    sysml_ir::checked::marked(text, model.checked)
}

/// The packages of [`emit_packages_separately`] as one text.
pub(crate) fn joined(packages: Vec<(String, String)>) -> String {
    let texts: Vec<String> = packages.into_iter().map(|(_, text)| text).collect();
    texts.join("\n")
}

/// Each top-level package of the model as its own `.sysml` text, after the same preparation
/// [`emit_model`] does (qualified requirement references, auto-included metadata libraries):
/// `(package name, text)` in model order (`emit --split`).
pub fn emit_packages_separately(model: &Model) -> Vec<(String, String)> {
    let mut packages = model.packages.clone();
    add_role_packages(model, &mut packages);
    let mut out = emit_without_roles(&Model::new(packages));
    if uses_units(&out) {
        add_units_package(&mut out);
    }
    out
}

/// The same without the packages of `sysml-std` that define the roles and units in the text: with
/// `--omit-std` they are in the other half.
pub(crate) fn emit_without_roles(model: &Model) -> Vec<(String, String)> {
    let model = prepare_model(model);
    let text = |p: &Package| (p.name.clone(), emit_package(p));
    model.packages.iter().map(text).collect()
}

/// `true` when one of the texts has the `Unit` metadata in it.
pub(crate) fn uses_units(packages: &[(String, String)]) -> bool {
    let marker = format!(
        "@{}::{}",
        sysml_ir::UNITS_METADATA_PACKAGE,
        sysml_ir::UNIT_DEF
    );
    packages.iter().any(|(_, text)| text.contains(&marker))
}

/// Adds the definition of the `Unit` metadata, unless it is there.
pub(crate) fn add_units_package(packages: &mut Vec<(String, String)>) {
    let units = units_metadata_package();
    if packages.iter().all(|(name, _)| *name != units.name) {
        packages.push((units.name.clone(), emit_package(&units)));
    }
}

/// Adds to `packages` what defines the budget and product line roles of `model`, unless it is there.
pub(crate) fn add_role_packages(model: &Model, packages: &mut Vec<Package>) {
    if model_has_budget_roles(model) {
        add_library(packages, budget_metadata_package());
    }
    if model_has_pl_roles(model) {
        add_library(packages, sysml_ir::product_line_metadata_package());
    }
}

fn add_library(packages: &mut Vec<Package>, library: Package) {
    if packages.iter().all(|p| p.name != library.name) {
        packages.push(library);
    }
}

/// `model` with every reference as it is written, and with the definitions of the markers it uses,
/// so that no author can forget them.
fn prepare_model(model: &Model) -> Model {
    let mut model = crate::resolve::qualify_requirement_refs(model);
    crate::resolve::ensure_scalar_values_import(&mut model);
    let custom_units = crate::resolve::resolve_custom_units(&mut model);
    if !custom_units.is_empty() {
        add_library(
            &mut model.packages,
            custom_unit_metadata_package(&custom_units),
        );
    }
    if sysml_ir::tbd::model_has_tbd(&model) {
        add_library(&mut model.packages, tbd_metadata_package());
    }
    if sysml_ir::has_laws(&model.packages) {
        add_library(&mut model.packages, sysml_ir::laws_package());
    }
    model
}

/// Emit a single `Package` into deterministic OMG SysML v2 text.
pub fn emit_package(pkg: &Package) -> String {
    let mut text = Text::default();
    package(pkg, &mut text);
    text.finish()
}

fn package(pkg: &Package, t: &mut Text) {
    let library = when(pkg.is_library, "library ");
    let head = format!("{library}package {}", escape_sysml_name(&pkg.name));
    t.block(head, |t| {
        t.doc(&pkg.doc);
        pkg.comments.iter().for_each(|c| t.comment(c));
        pkg.imports.iter().for_each(|i| import(i, t));
        if !pkg.imports.is_empty() && !pkg.members.is_empty() {
            t.push("\n");
        }
        let usages = pkg.members.iter().filter_map(|m| match m {
            PackageMember::RequirementUsage(r) => Some(r.name.as_str()),
            _ => None,
        });
        let usages = usages.collect();
        for (i, m) in pkg.members.iter().enumerate() {
            t.push(when(i > 0, "\n"));
            member(m, &usages, t);
        }
    });
}

fn import(i: &Import, t: &mut Text) {
    let visibility = match i.visibility {
        Visibility::Public => "public",
        Visibility::Private => "private",
        Visibility::Protected => "protected",
    };
    let wildcard = match i.wildcard {
        ImportWildcard::None => "",
        ImportWildcard::Star => "::*",
        ImportWildcard::RecursiveStar => "::**",
    };
    let target = escape_qualified(&i.target);
    t.line(format!("{visibility} import {target}{wildcard};"));
}

/// `requirement_usages`: the names of those in the package.
fn member(member: &PackageMember, requirement_usages: &BTreeSet<&str>, t: &mut Text) {
    match member {
        PackageMember::Package(p) => package(p, t),
        PackageMember::PartDef(p) => part_def(p, t),
        PackageMember::PartUsage(p) => part_usage(p, t),
        PackageMember::PortDef(p) => port_def(p, t),
        PackageMember::InterfaceDef(i) => interface_def(i, t),
        PackageMember::ConnectionDef(c) => connection_def(c, t),
        PackageMember::ItemDef(i) => item_def(i, t),
        PackageMember::EnumDef(e) => enum_def(e, t),
        PackageMember::AttributeDef(a) => attribute_def(a, t),
        PackageMember::AttributeUsage(a) => attribute_usage(a, t),
        PackageMember::ActionDef(a) => action_def(a, t),
        PackageMember::StateDef(s) => state_def(s, t),
        PackageMember::RequirementDef(r) => requirement_def("requirement", r, t),
        PackageMember::ConcernDef(c) => requirement_def("concern", c, t),
        PackageMember::Derivation(d) => derivation(d, t),
        PackageMember::RequirementUsage(r) => requirement_usage(r, t),
        PackageMember::VerificationDef(v) => verification_def(v, requirement_usages, t),
        PackageMember::CalcDef(c) => calc("calc def", c, t),
        PackageMember::CalcUsage(c) => calc("calc", c, t),
        PackageMember::AnalysisDef(a) => analysis_def(a, t),
        PackageMember::AnalysisUsage(a) => analysis_usage(a, t),
        PackageMember::ViewUsage(v) => {
            let name = escape_sysml_name(&v.name);
            t.element(format!("view {name}{}", of_type(&v.type_name)), |t| {
                t.doc(&v.doc)
            });
        }
        PackageMember::ViewDef(v) => {
            let head = definition(v.is_abstract, "view", &v.name, &v.specializes);
            t.element(head, |t| t.doc(&v.doc));
        }
        PackageMember::MetadataDef(m) => metadata_def(m, t),
        PackageMember::Satisfy(s) => satisfy(s, None, t),
        PackageMember::NotSatisfy(s) => not_satisfy(s, None, t),
        PackageMember::FlowDef(f) => flow_def(f, t),
        PackageMember::FlowUsage(f) => flow_usage(f, t),
        PackageMember::Allocation(a) => allocation(a, t),
    }
}
