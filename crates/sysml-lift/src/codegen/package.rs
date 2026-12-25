//! A package as a Rust module.

use super::*;

/// What a member defines: its kind, and its name in SysML.
fn defined(m: &PackageMember) -> Option<(&'static str, &str)> {
    Some(match m {
        PackageMember::Package(p) => ("package", &p.name),
        PackageMember::PartDef(d) => ("part_def", &d.name),
        PackageMember::PortDef(d) => ("port_def", &d.name),
        PackageMember::ItemDef(d) => ("item_def", &d.name),
        PackageMember::EnumDef(d) => ("enum_def", &d.name),
        PackageMember::InterfaceDef(d) => ("interface_def", &d.name),
        PackageMember::ConnectionDef(d) => ("connection_def", &d.name),
        PackageMember::FlowDef(d) => ("flow_def", &d.name),
        PackageMember::AttributeDef(d) => ("attribute_def", &d.name),
        PackageMember::ActionDef(d) => ("action_def", &d.name),
        PackageMember::StateDef(d) => ("state_def", &d.name),
        PackageMember::CalcDef(d) => ("calc_def", &d.name),
        PackageMember::RequirementDef(d) => ("requirement_def", &d.name),
        PackageMember::RequirementUsage(u) => ("requirement", &u.name),
        PackageMember::VerificationDef(d) => ("verification_def", &d.name),
        PackageMember::AnalysisDef(d) => ("analysis_def", &d.name),
        PackageMember::AnalysisUsage(u) => ("analysis", &u.name),
        _ => return None,
    })
}

/// Its name in Rust: a type, or the module of a package.
fn rust_name((kind, name): (&str, &str)) -> String {
    match kind {
        "package" => to_snake_ident(name),
        _ => to_pascal_ident(name),
    }
}

pub(super) fn emit_rust_package(
    pkg: &Package,
    parent_mod_path: &str,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) {
    let module = to_snake_ident(&pkg.name);
    let path = match parent_mod_path {
        "" => module.clone(),
        parent => format!("{parent}::{module}"),
    };
    head(pkg, out);
    emit_package_links(pkg, cx.features, cx.dropped, out);
    let _ = writeln!(out, "pub mod {module} {{");
    let _ = writeln!(out, "    use sysml_dsl::prelude::*;");
    if cx.has_stubs {
        let _ = writeln!(out, "    use crate::external_stubs::*;");
    }

    // What the usages and nested definitions of this package may not be called.
    let mut taken: BTreeSet<String> = pkg
        .members
        .iter()
        .filter_map(defined)
        .map(rust_name)
        .collect();
    taken.extend(import_definitions(&path, &taken, cx.global_defs, out));
    taken.extend(cx.global_defs.values().map(|(_, ident, _)| ident.clone()));
    let taken_outside = std::mem::replace(&mut cx.taken, taken);

    let mut names = BTreeSet::new();
    for m in &pkg.members {
        match defined(m) {
            Some(d) if !names.insert(rust_name(d)) => {
                let why = "the package has something else of this name in Rust";
                drop_construct((d.0, d.1, &pkg.name), Some(why), cx.dropped, out);
            }
            _ => member(m, pkg, &path, cx, out),
        }
    }
    cx.taken = taken_outside;
    let _ = writeln!(out, "}}");
}

/// Documentation, `#[sysml::package]`, comments and imports.
fn head(pkg: &Package, out: &mut String) {
    emit_doc_comments(&pkg.doc, "", out);
    let library = if pkg.is_library { "library, " } else { "" };
    let name = escape_rust_str(&pkg.name);
    let _ = writeln!(out, "#[sysml::package({library}name = \"{name}\")]");
    for c in &pkg.comments {
        emit_comment(c, "", out);
    }
    for import in &pkg.imports {
        let names = match import.wildcard {
            ImportWildcard::None => "",
            ImportWildcard::Star => "::*",
            ImportWildcard::RecursiveStar => "::**",
        };
        let visibility = match import.visibility {
            Visibility::Private => "",
            Visibility::Public => "public ",
            Visibility::Protected => "protected ",
        };
        let target = escape_rust_str(&import.target);
        let _ = writeln!(out, "#[sysml::import(\"{visibility}{target}{names}\")]");
    }
}

/// Imports the definitions of the other packages, one by one: `*` is ambiguous when two modules
/// have the same name. Returns the names.
fn import_definitions(
    path: &str,
    own: &BTreeSet<String>,
    global_defs: &GlobalDefs,
    out: &mut String,
) -> BTreeSet<String> {
    let mut imported = BTreeSet::new();
    for (name, (module, ident, category)) in global_defs {
        if name.contains("::") {
            continue; // referred to by its path
        }
        let is_second = global_defs.len() > 1 && name.ends_with(&kind_key("", *category));
        let is_new = !is_second && module != path && !own.contains(ident);
        if is_new && imported.insert(ident.clone()) {
            let _ = writeln!(out, "    use crate::{module}::{ident};");
        }
    }
    out.push('\n');
    imported
}

fn member(
    m: &PackageMember,
    pkg: &Package,
    path: &str,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) {
    let (enums, defs) = (&cx.features.enums, cx.global_defs);
    match m {
        PackageMember::ItemDef(d) => emit_rust_item_def(d, enums, out),
        PackageMember::EnumDef(d) => emit_rust_enum_def(d, None, out),
        PackageMember::PortDef(d) => emit_rust_port_def(d, enums, out),
        PackageMember::InterfaceDef(d) => emit_rust_interface_def(d, enums, out),
        PackageMember::ConnectionDef(d) => emit_rust_connection_def(d, cx.types, out),
        PackageMember::ActionDef(d) => emit_action(d, pkg, cx.behaviors, cx.dropped, out),
        PackageMember::StateDef(d) => emit_state(d, pkg, cx.behaviors, cx.dropped, out),
        PackageMember::RequirementDef(d) => emit_rust_requirement_def(d, enums, cx.dropped, out),
        PackageMember::RequirementUsage(u) => {
            for s in &u.satisfies {
                report_satisfy_name(s, &u.name, cx.dropped, out);
            }
            emit_rust_specification(u, defs, out);
        }
        PackageMember::VerificationDef(d) => emit_rust_verification_def(d, defs, out),
        PackageMember::AttributeDef(d) => {
            for a in &d.attributes {
                report_attribute_gap("attribute_detail", a, &d.name, cx.dropped, out);
            }
            emit_features_def("attribute_def", d, &to_pascal_ident(&d.name), enums, out);
        }
        PackageMember::FlowDef(d) => flow_def(d, enums, out),
        PackageMember::AttributeUsage(a) => {
            report_attribute_gap("attribute_usage", a, &pkg.name, cx.dropped, out);
            emit_doc_comments(&a.doc, "    ", out);
            emit_rust_tbd_attrs(&a.tbd, "    ", out);
            out.push_str(&structure::constant(a, &attr_args(a), &mut cx.taken));
        }
        PackageMember::PartDef(p) => emit_part(p, PartForm::default(), cx, out),
        PackageMember::PartUsage(u) => part_usage(u, cx, out),
        // On the package itself, see `emit_package_links`.
        PackageMember::Satisfy(_) | PackageMember::Allocation(_) | PackageMember::FlowUsage(_) => {}
        PackageMember::CalcDef(c) => calc_def(c, cx.behaviors, out),
        PackageMember::AnalysisDef(d) => emit_rust_analysis_def(d, out),
        PackageMember::AnalysisUsage(u) => emit_rust_analysis_usage(u, out),
        PackageMember::Package(sub) => {
            emit_rust_package(sub, path, cx, out);
            out.push('\n');
        }
        other => {
            let (kind, name) = member_name(other);
            drop_construct((kind, name, &pkg.name), None, cx.dropped, out);
        }
    }
}

fn report_attribute_gap(
    kind: &str,
    a: &AttributeUsage,
    owner: &str,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    if let Some(why) = structure::attribute_gap(a) {
        let name = a.name.as_deref().unwrap_or("");
        drop_construct((kind, name, owner), Some(why), dropped, out);
    }
}

fn flow_def(f: &FlowDef, enums: &Enums<'_>, out: &mut String) {
    let features = AttributeDef {
        name: f.name.clone(),
        is_abstract: f.is_abstract,
        doc: f.doc.clone(),
        specializes: f.specializes.clone(),
        attributes: f.attributes.clone(),
    };
    emit_features_def("flow_def", &features, &to_pascal_ident(&f.name), enums, out);
}

fn part_usage(u: &PartUsage, cx: &mut Context<'_, '_>, out: &mut String) {
    let redefined = u.redefines.first().map(String::as_str);
    let own = u.name.as_deref().or(redefined).unwrap_or("part");
    let name = structure::free_name(to_pascal_ident(own), &mut cx.taken);
    emit_usage("usage", u, &name, cx, out);
}

/// A function when it says more than one formula, else a declaration.
fn calc_def(c: &CalcDef, behaviors: &Behaviors<'_>, out: &mut String) {
    let runs = behaviors.calls(c) || c.rate_of.is_some();
    match runs.then(|| behaviors.calc(c)) {
        Some(Ok(function)) => out.push_str(&function),
        _ => emit_rust_calc_def(c, out),
    }
}
