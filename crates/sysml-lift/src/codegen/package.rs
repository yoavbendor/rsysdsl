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
        PackageMember::ConcernDef(d) => ("concern_def", &d.name),
        PackageMember::RequirementUsage(u) => ("requirement", &u.name),
        PackageMember::VerificationDef(d) => ("verification_def", &d.name),
        PackageMember::MetadataDef(d) => ("metadata_def", &d.name),
        PackageMember::ViewUsage(v) => ("view", &v.name),
        PackageMember::ViewDef(v) => ("view_def", &v.name),
        PackageMember::CalcUsage(c) => ("calc", &c.name),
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
    emit_package_links(pkg, cx.features, out);
    let _ = writeln!(out, "pub mod {module} {{");
    let _ = writeln!(out, "    use sysml_dsl::prelude::*;");
    if cx.has_stubs {
        let _ = writeln!(out, "    use crate::external_stubs::*;");
    }

    // What the usages and nested definitions of this package may not be called.
    let own = pkg.members.iter().filter_map(defined).map(rust_name);
    let own: BTreeSet<String> = own.collect();
    let taken_outside = std::mem::replace(&mut cx.taken.here, own.clone());

    let (mut members, mut words) = (String::new(), BTreeSet::new());
    let mut names = BTreeSet::new();
    for m in &pkg.members {
        let start = members.len();
        match defined(m) {
            Some(d) if !names.insert(rust_name(d)) => {
                let why = "the package has something else of this name in Rust";
                drop_construct((d.0, d.1, &pkg.name), Some(why), cx.dropped, &mut members);
            }
            _ => member(m, pkg, &path, cx, &mut members),
        }
        // A package inside has imports of its own.
        if !matches!(m, PackageMember::Package(_)) {
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            words.extend(members[start..].split(|c| !is_word(c)).map(str::to_string));
        }
    }
    cx.taken.here = taken_outside;
    import_definitions(&path, &own, &words, cx.global_defs, out);
    out.push_str(&members);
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

/// Imports the definitions of the other packages that are in `words`, one by one: `*` is ambiguous
/// when two modules have the same name.
fn import_definitions(
    path: &str,
    own: &BTreeSet<String>,
    words: &BTreeSet<String>,
    global_defs: &GlobalDefs,
    out: &mut String,
) {
    let mut imported = BTreeSet::new();
    for (name, (module, ident, category)) in global_defs {
        if name.contains("::") || !words.contains(ident) {
            continue; // referred to by its path, or not at all
        }
        let is_second = global_defs.len() > 1 && name.ends_with(&kind_key("", *category));
        let is_new = !is_second && module != path && !own.contains(ident);
        if is_new && imported.insert(ident.clone()) {
            let _ = writeln!(out, "    use crate::{module}::{ident};");
        }
    }
    out.push('\n');
}

fn member(
    m: &PackageMember,
    pkg: &Package,
    path: &str,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) {
    let (enums, defs) = (&cx.features.enums, cx.global_defs);
    let (attributes, owner) = attributes_of(m, &pkg.name);
    report_attribute_gaps(attributes, owner, cx.dropped, out);
    match m {
        PackageMember::ItemDef(d) => emit_rust_item_def(d, enums, out),
        PackageMember::EnumDef(d) => emit_rust_enum_def(d, None, out),
        PackageMember::PortDef(d) => emit_rust_port_def(d, enums, out),
        PackageMember::InterfaceDef(d) => emit_rust_interface_def(d, enums, out),
        PackageMember::ConnectionDef(d) => emit_rust_connection_def(d, cx.types, enums, out),
        PackageMember::ActionDef(d) => emit_action(d, pkg, cx, out),
        PackageMember::StateDef(d) => emit_state(d, pkg, cx.behaviors, cx.dropped, out),
        PackageMember::RequirementDef(d) => requirement_def(d, false, cx, out),
        PackageMember::ConcernDef(d) => requirement_def(d, true, cx, out),
        PackageMember::RequirementUsage(u) => {
            specification(u, &to_pascal_ident(&u.name), None, cx, out);
        }
        PackageMember::VerificationDef(d) => verification(d, cx.features, defs, out),
        PackageMember::AttributeDef(d) => {
            emit_features_def(
                "attribute_def",
                d,
                &[],
                &to_pascal_ident(&d.name),
                enums,
                out,
            );
        }
        PackageMember::MetadataDef(d) => metadata_def(d, enums, out),
        PackageMember::ViewUsage(v) => view(v, out),
        PackageMember::ViewDef(v) => view_def(v, cx.types, out),
        PackageMember::CalcUsage(c) => emit_rust_calc_def(c, "usage", out),
        PackageMember::FlowDef(d) => flow_def(d, enums, out),
        PackageMember::AttributeUsage(a) => {
            emit_doc_comments(&a.doc, "    ", out);
            emit_rust_tbd_attrs(&a.tbd, "    ", out);
            out.push_str(&structure::constant(a, &attr_args(a), &mut cx.taken));
        }
        PackageMember::PartDef(p) => emit_part(p, PartForm::default(), cx, out),
        PackageMember::PartUsage(u) => part_usage(u, cx, out),
        // On the package itself, see `emit_package_links`.
        PackageMember::Satisfy(_)
        | PackageMember::NotSatisfy(_)
        | PackageMember::Derivation(_)
        | PackageMember::Allocation(_)
        | PackageMember::FlowUsage(_) => {}
        PackageMember::CalcDef(c) => calc_def(c, cx.behaviors, out),
        PackageMember::AnalysisDef(d) => emit_rust_analysis_def(d, out),
        PackageMember::AnalysisUsage(u) => emit_rust_analysis_usage(u, out),
        PackageMember::Package(sub) => {
            emit_rust_package(sub, path, cx, out);
            out.push('\n');
        }
    }
}

/// The attributes of a definition that has no other features to look at, and its name.
fn attributes_of<'a>(m: &'a PackageMember, package: &'a str) -> (&'a [AttributeUsage], &'a str) {
    match m {
        PackageMember::PortDef(d) => (&d.attributes, &d.name),
        PackageMember::ItemDef(d) => (&d.attributes, &d.name),
        PackageMember::ActionDef(d) => (&d.params, &d.name),
        PackageMember::InterfaceDef(d) => (&d.attributes, &d.name),
        PackageMember::ConnectionDef(d) => (&d.attributes, &d.name),
        PackageMember::FlowDef(d) => (&d.attributes, &d.name),
        PackageMember::AttributeDef(d) => (&d.attributes, &d.name),
        PackageMember::MetadataDef(d) => (&d.attributes, &d.name),
        PackageMember::RequirementDef(d) | PackageMember::ConcernDef(d) => (&d.attributes, &d.name),
        PackageMember::AttributeUsage(a) => (std::slice::from_ref(a), package),
        _ => (&[], package),
    }
}

fn metadata_def(m: &MetadataDef, enums: &Enums<'_>, out: &mut String) {
    let args = [("short", &m.short_name), ("base_type", &m.base_type)];
    let args = args
        .iter()
        .filter_map(|(k, v)| Some(text(k, v.as_deref()?)));
    let args: Vec<String> = args.collect();
    let features = AttributeDef {
        name: m.name.clone(),
        is_abstract: m.is_abstract,
        doc: m.doc.clone(),
        specializes: m.specializes.clone(),
        attributes: m.attributes.clone(),
    };
    let name = to_pascal_ident(&m.name);
    emit_features_def("metadata_def", &features, &args, &name, enums, out);
}

/// `view name : Type;`
fn view(v: &ViewUsage, out: &mut String) {
    emit_doc_comments(&v.doc, "    ", out);
    let mut args = vec![text("name", &v.name)];
    args.extend(v.type_name.iter().map(|t| text("ty", t)));
    let _ = writeln!(out, "    #[sysml::view({})]", args.join(", "));
    let _ = writeln!(out, "    pub struct {};\n", to_pascal_ident(&v.name));
}

/// `view def Name :> Base;`
fn view_def(v: &ViewDef, types: &Types, out: &mut String) {
    emit_doc_comments(&v.doc, "    ", out);
    let mut args = vec!["def".to_string(), text("name", &v.name)];
    args.extend(v.is_abstract.then(|| "abstract".to_string()));
    let _ = writeln!(out, "    #[sysml::view({})]", args.join(", "));
    emit_rust_specializes(&v.specializes, types, out);
    let _ = writeln!(out, "    pub struct {};\n", to_pascal_ident(&v.name));
}

fn flow_def(f: &FlowDef, enums: &Enums<'_>, out: &mut String) {
    let features = AttributeDef {
        name: f.name.clone(),
        is_abstract: f.is_abstract,
        doc: f.doc.clone(),
        specializes: f.specializes.clone(),
        attributes: f.attributes.clone(),
    };
    emit_features_def(
        "flow_def",
        &features,
        &[],
        &to_pascal_ident(&f.name),
        enums,
        out,
    );
}

fn part_usage(u: &PartUsage, cx: &mut Context<'_, '_>, out: &mut String) {
    let redefined = u.redefines.first().map(String::as_str);
    let own = u.name.as_deref().or(redefined).unwrap_or("part");
    let name = cx.taken.free_name(to_pascal_ident(own));
    emit_usage("usage", u, &name, cx, out);
}

/// A function when it says more than one formula, else a declaration.
fn calc_def(c: &CalcDef, behaviors: &Behaviors<'_>, out: &mut String) {
    let runs = (behaviors.calls(c) || c.rate_of.is_some()) && c.short_name.is_none();
    match runs.then(|| behaviors.calc(c)) {
        Some(Ok(function)) => out.push_str(&function),
        _ => emit_rust_calc_def(c, "", out),
    }
}
