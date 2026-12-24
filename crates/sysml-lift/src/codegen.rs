//! IR -> idiomatic, compilable Rust DSL (`#[sysml::*]`) source code generator.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::*;

use crate::codegen_behavior::Behaviors;
use crate::codegen_safety as safety;
use crate::codegen_structure::{self as structure, Enums, Features, PartForm};

/// SysML name -> (Rust module path, Rust name, category) of every definition.
type GlobalDefs = BTreeMap<String, (String, String, DefCategory)>;

/// A construct the Rust DSL codegen could not carry: it is written as a
/// `// [sysml-lift] unsupported in Rust DSL` comment, so the generated Rust drops it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RustDropped {
    /// `attribute_def`, `enum_def`, `flow`, `binding`, `satisfy`, `state_machine`, `action_steps`,
    /// or another member of a package.
    pub kind: String,
    pub name: String,
    /// The package or part definition the construct sits in.
    pub owner: String,
    /// What in it has no Rust form, when only some constructs of the kind have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Write the comment for something that is lost, and report it.
fn drop_construct(
    (kind, name, owner): (&str, &str, &str),
    reason: Option<&str>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    let what = kind.replace('_', " ");
    let why = reason.map(|r| format!(" ({r})")).unwrap_or_default();
    let why = why.replace('\n', " ");
    let _ = writeln!(
        out,
        "    // [sysml-lift] unsupported in Rust DSL ({owner}): {what} {name}{why};"
    );
    dropped.push(RustDropped {
        kind: kind.to_string(),
        name: name.to_string(),
        owner: owner.to_string(),
        reason: reason.map(str::to_string),
    });
}

/// `#[sysml::satisfy]` has no place for the `r1` of `satisfy requirement r1 : Req;`.
fn report_satisfy_name(
    s: &sysml_ir::SatisfyStmt,
    owner: &str,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    if let Some(name) = &s.name {
        drop_construct(("satisfy_name", name, owner), None, dropped, out);
    }
}

/// Configuration options for generating Rust DSL source code from a lifted IR `Model`.
#[derive(Debug, Clone)]
pub struct CodegenOptions {
    /// Emit a `pub fn sysml_model() -> sysml_ir::Model` aggregator at the module root.
    pub emit_model_fn: bool,
    /// Emit a `main()` that prints the re-emitted `.sysml` text to stdout (useful for
    /// standalone `rustc` / `cargo run` round-trip verification).
    pub emit_main_emitter: bool,
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            emit_model_fn: true,
            emit_main_emitter: false,
        }
    }
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

pub(crate) fn to_snake_ident(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_lower_or_digit = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower_or_digit {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        } else {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            prev_lower_or_digit = false;
        }
    }
    let out = out.trim_matches('_').to_string();
    let mut ident = if out.is_empty() {
        "unnamed".to_string()
    } else if out.chars().next().unwrap().is_ascii_digit() {
        format!("_{out}")
    } else {
        out
    };
    if RUST_KEYWORDS.contains(&ident.as_str()) {
        ident.push('_');
    }
    ident
}

pub(crate) fn to_pascal_ident(raw: &str) -> String {
    let mut out = String::new();
    let mut upper_next = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper_next {
                out.push(ch.to_ascii_uppercase());
                upper_next = false;
            } else {
                out.push(ch);
            }
        } else {
            upper_next = true;
        }
    }
    let mut ident = if out.is_empty() {
        "Unnamed".to_string()
    } else if out.chars().next().unwrap().is_ascii_digit() {
        format!("N{out}")
    } else {
        out
    };
    if RUST_KEYWORDS.contains(&ident.as_str()) {
        ident.push('_');
    }
    ident
}

pub(crate) fn escape_rust_str(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

pub(crate) fn emit_doc_comments(doc: &Option<String>, indent: &str, out: &mut String) {
    if let Some(d) = doc {
        for line in d.lines() {
            let _ = writeln!(out, "{indent}/// {}", line.trim());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefCategory {
    Part,
    Port,
    Interface,
    Connection,
    Item,
    Enum,
    Action,
    State,
    Requirement,
}

/// Generate clean, compilable Rust DSL source code from a lifted `sysml_ir::Model`.
pub fn generate_rust_dsl(model: &Model, opts: &CodegenOptions) -> String {
    generate_rust_dsl_with_drops(model, opts).0
}

/// [`generate_rust_dsl`], also returning every construct the generated Rust drops.
pub fn generate_rust_dsl_with_drops(
    model: &Model,
    opts: &CodegenOptions,
) -> (String, Vec<RustDropped>) {
    let mut out = String::new();
    let mut dropped = Vec::new();
    let _ = writeln!(
        out,
        "// Auto-generated by `sysml-lift` from SysML v2 source."
    );
    let _ = writeln!(
        out,
        "#![allow(dead_code, unused_imports, non_camel_case_types, clippy::all)]"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "use sysml_dsl::prelude::*;");
    let _ = writeln!(out);

    // Index all known definitions across all lifted packages (including nested sub-packages):
    // sysml_name -> (full_rust_mod_path, rust_ident, category)
    let mut pkg_map: BTreeMap<String, String> = BTreeMap::new();
    let mut global_defs: BTreeMap<String, (String, String, DefCategory)> = BTreeMap::new();
    for pkg in &model.packages {
        index_package_defs(pkg, "", &mut pkg_map, &mut global_defs);
    }

    // Collect external base/reference types not defined in the lifted model so
    // generated code still compiles cleanly when lifting partial slices (e.g. OMG `StateAction`).
    let mut external_stubs: BTreeMap<String, DefCategory> = BTreeMap::new();
    for pkg in &model.packages {
        collect_external_refs(pkg, &global_defs, &mut external_stubs);
    }

    if !external_stubs.is_empty() {
        let _ = writeln!(
            out,
            "/// Standard library / external reference stubs for standalone compilation."
        );
        let _ = writeln!(out, "pub mod external_stubs {{");
        let _ = writeln!(out, "    use sysml_dsl::prelude::*;");
        for (name, cat) in &external_stubs {
            let rname = to_pascal_ident(name);
            let macro_attr = match cat {
                DefCategory::Part => "#[sysml::part(abstract)]",
                DefCategory::Port => "#[sysml::port]",
                DefCategory::Item => "#[sysml::item]",
                DefCategory::Action => "#[sysml::action(abstract)]",
                DefCategory::State => "#[sysml::state(abstract)]",
                DefCategory::Requirement => "#[sysml::requirement(abstract)]",
                _ => "#[sysml::part(abstract)]",
            };
            let _ = writeln!(out, "    {macro_attr}");
            if rname != *name {
                let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(name));
            }
            let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
            let _ = writeln!(out, "    pub struct {rname};");
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
    }

    let behaviors = Behaviors::new(model);
    let features = Features::new(model);
    for pkg in model
        .packages
        .iter()
        .filter(|p| !safety::is_metadata_package(p))
    {
        emit_rust_package(
            pkg,
            "",
            &pkg_map,
            &behaviors,
            &features,
            &global_defs,
            !external_stubs.is_empty(),
            &mut dropped,
            &mut out,
        );
        out.push('\n');
    }

    if opts.emit_model_fn {
        let _ = writeln!(
            out,
            "/// Builds the complete `sysml_ir::Model` from all lifted packages."
        );
        let _ = writeln!(out, "pub fn sysml_model() -> ::sysml_ir::Model {{");
        let _ = writeln!(out, "    ::sysml_ir::Model::new(vec![");
        for pkg in &model.packages {
            if safety::is_metadata_package(pkg) {
                let _ = writeln!(
                    out,
                    "        ::sysml_ir::{}(),",
                    safety::METADATA_PACKAGE_FN
                );
                continue;
            }
            let mod_name = to_snake_ident(&pkg.name);
            let _ = writeln!(out, "        {mod_name}::sysml_package(),");
        }
        let _ = writeln!(out, "    ])");
        let _ = writeln!(out, "}}");
    }

    if opts.emit_main_emitter {
        let _ = writeln!(out);
        let _ = writeln!(out, "fn main() {{");
        let _ = writeln!(
            out,
            "    let text = ::sysml_emit::emit_model(&sysml_model());"
        );
        let _ = writeln!(out, "    print!(\"{{text}}\");");
        let _ = writeln!(out, "}}");
    }

    (out, dropped)
}

/// The definitions that a part and the bodies of its parts refer to.
fn part_refs(p: &PartDef, check: &mut dyn FnMut(&str, DefCategory)) {
    p.specializes
        .iter()
        .for_each(|s| check(s, DefCategory::Part));
    for sub in &p.parts {
        part_refs(&PartDef::of_usage(sub, ""), check);
    }
    for port in &p.ports {
        check(&port.type_name, DefCategory::Port);
    }
    for it in &p.items {
        check(&it.type_name, DefCategory::Item);
    }
    for t in p.performs.iter().filter_map(|x| x.action_type.as_ref()) {
        check(t, DefCategory::Action);
    }
    for t in p.requirements.iter().filter_map(|r| r.type_name.as_ref()) {
        check(t, DefCategory::Requirement);
    }
    for t in p
        .exhibit_states
        .iter()
        .filter_map(|st| st.type_name.as_ref())
    {
        check(t, DefCategory::State);
    }
}

fn collect_external_refs(
    pkg: &Package,
    global_defs: &GlobalDefs,
    stubs: &mut BTreeMap<String, DefCategory>,
) {
    let mut check = |raw: &str, cat: DefCategory| {
        let simple = raw.rsplit("::").next().unwrap_or(raw).trim();
        if simple.is_empty()
            || matches!(
                simple,
                "Real" | "Integer" | "Boolean" | "String" | "RatioValue" | "Natural"
            )
        {
            return;
        }
        if !global_defs.contains_key(simple) {
            stubs.entry(simple.to_string()).or_insert(cat);
        }
    };

    for m in &pkg.members {
        match m {
            PackageMember::PartDef(p) => part_refs(p, &mut check),
            PackageMember::PartUsage(u) => part_refs(&PartDef::of_usage(u, ""), &mut check),
            PackageMember::PortDef(p) => {
                for s in &p.specializes {
                    check(s, DefCategory::Port);
                }
                for it in &p.items {
                    check(&it.type_name, DefCategory::Item);
                }
            }
            PackageMember::InterfaceDef(i) => {
                for e in &i.ends {
                    check(&e.type_name, DefCategory::Port);
                }
            }
            PackageMember::ActionDef(a) => {
                for s in &a.specializes {
                    check(s, DefCategory::Action);
                }
                for p in &a.params {
                    check(&p.type_name, DefCategory::Item);
                }
                for t in a.subactions.iter().filter_map(|s| s.type_name.as_ref()) {
                    check(t, DefCategory::Action);
                }
            }
            PackageMember::StateDef(s) => {
                for sp in &s.specializes {
                    check(sp, DefCategory::State);
                }
                if let Some(da) = &s.do_action {
                    for step in &da.steps {
                        if let Some(st) = &step.type_name {
                            check(st, DefCategory::Action);
                        }
                    }
                }
            }
            PackageMember::RequirementDef(r) => {
                for sp in &r.specializes {
                    check(sp, DefCategory::Requirement);
                }
                if let Some(subj) = &r.subject {
                    check(&subj.type_name, DefCategory::Part);
                }
            }
            PackageMember::RequirementUsage(ru) => {
                if let Some(subj) = &ru.subject {
                    check(&subj.type_name, DefCategory::Part);
                }
                for n in &ru.nested_requirements {
                    if let Some(rt) = &n.type_name {
                        check(rt, DefCategory::Requirement);
                    }
                }
            }
            PackageMember::VerificationDef(vd) => {
                if let Some(subj) = &vd.subject {
                    check(&subj.type_name, DefCategory::Part);
                }
                for v in &vd.verifies {
                    check(&v.requirement, DefCategory::Requirement);
                }
            }
            PackageMember::Package(_) => {}
            _ => {}
        }
    }
    drop(check);
    for m in &pkg.members {
        if let PackageMember::Package(sub) = m {
            collect_external_refs(sub, global_defs, stubs);
        }
    }
}

fn index_package_defs(
    pkg: &Package,
    parent_mod_path: &str,
    pkg_map: &mut BTreeMap<String, String>,
    global_defs: &mut BTreeMap<String, (String, String, DefCategory)>,
) {
    let mod_name = to_snake_ident(&pkg.name);
    let mod_path = if parent_mod_path.is_empty() {
        mod_name
    } else {
        format!("{parent_mod_path}::{mod_name}")
    };
    pkg_map.insert(pkg.name.clone(), mod_path.clone());
    for m in &pkg.members {
        match m {
            PackageMember::Package(sub) => {
                index_package_defs(sub, &mod_path, pkg_map, global_defs);
            }
            _ => {
                let entry = match m {
                    PackageMember::PartDef(p) => Some((&p.name, DefCategory::Part)),
                    PackageMember::PortDef(p) => Some((&p.name, DefCategory::Port)),
                    PackageMember::InterfaceDef(i) => Some((&i.name, DefCategory::Interface)),
                    PackageMember::ConnectionDef(c) => Some((&c.name, DefCategory::Connection)),
                    PackageMember::ItemDef(i) => Some((&i.name, DefCategory::Item)),
                    PackageMember::EnumDef(e) => Some((&e.name, DefCategory::Enum)),
                    PackageMember::ActionDef(a) => Some((&a.name, DefCategory::Action)),
                    PackageMember::StateDef(s) => Some((&s.name, DefCategory::State)),
                    PackageMember::RequirementDef(r) => Some((&r.name, DefCategory::Requirement)),
                    _ => None,
                };
                if let Some((sysml_name, cat)) = entry {
                    let def = (mod_path.clone(), to_pascal_ident(sysml_name), cat);
                    // Two packages may give one name to things of different kinds.
                    if global_defs.contains_key(sysml_name) {
                        global_defs.entry(kind_key(sysml_name, cat)).or_insert(def);
                    } else {
                        global_defs.insert(sysml_name.clone(), def);
                    }
                }
            }
        }
    }
}

fn emit_rust_package(
    pkg: &Package,
    parent_mod_path: &str,
    pkg_map: &BTreeMap<String, String>,
    behaviors: &Behaviors<'_>,
    features: &Features<'_>,
    global_defs: &GlobalDefs,
    has_stubs: bool,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    let mod_name = to_snake_ident(&pkg.name);
    let mod_path = if parent_mod_path.is_empty() {
        mod_name.clone()
    } else {
        format!("{parent_mod_path}::{mod_name}")
    };
    emit_doc_comments(&pkg.doc, "", out);
    if pkg.is_library {
        let _ = writeln!(
            out,
            "#[sysml::package(library, name = \"{}\")]",
            escape_rust_str(&pkg.name)
        );
    } else {
        let _ = writeln!(
            out,
            "#[sysml::package(name = \"{}\")]",
            escape_rust_str(&pkg.name)
        );
    }
    for c in &pkg.comments {
        if let Some(cname) = &c.name {
            let _ = writeln!(
                out,
                "#[sysml::comment(name = \"{}\", body = \"{}\")]",
                escape_rust_str(cname),
                escape_rust_str(&c.body)
            );
        } else {
            let _ = writeln!(out, "#[sysml::comment(\"{}\")]", escape_rust_str(&c.body));
        }
    }
    for imp in &pkg.imports {
        let suffix = match imp.wildcard {
            ImportWildcard::None => "",
            ImportWildcard::Star => "::*",
            ImportWildcard::RecursiveStar => "::**",
        };
        let visibility = match imp.visibility {
            Visibility::Private => "",
            Visibility::Public => "public ",
            Visibility::Protected => "protected ",
        };
        let _ = writeln!(
            out,
            "#[sysml::import(\"{visibility}{}{suffix}\")]",
            escape_rust_str(&imp.target)
        );
    }
    emit_package_links(pkg, features, dropped, out);
    let _ = writeln!(out, "pub mod {mod_name} {{");
    let _ = writeln!(out, "    use sysml_dsl::prelude::*;");
    if has_stubs {
        let _ = writeln!(out, "    use crate::external_stubs::*;");
    }

    // Collect local definition names first so cross-package imports never shadow or collide
    let mut pre_local: BTreeSet<String> = BTreeSet::new();
    for m in &pkg.members {
        match m {
            PackageMember::ItemDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::EnumDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::PortDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::InterfaceDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::ConnectionDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::ActionDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::StateDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::RequirementDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::RequirementUsage(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::VerificationDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::PartDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::AttributeDef(AttributeDef { name, .. })
            | PackageMember::FlowDef(FlowDef { name, .. }) => {
                pre_local.insert(to_pascal_ident(name));
            }
            PackageMember::CalcDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::AnalysisDef(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::AnalysisUsage(x) => {
                pre_local.insert(to_pascal_ident(&x.name));
            }
            PackageMember::Package(sub) => {
                pre_local.insert(to_snake_ident(&sub.name));
            }
            _ => {}
        }
    }

    // Import cross-package definitions explicitly by item name to avoid glob ambiguity across nested modules
    let mut imported_idents: BTreeSet<String> = BTreeSet::new();
    for (name, (target_mod, rident, cat)) in global_defs {
        let second = global_defs.len() > 1 && name.ends_with(&format!(" {cat:?}"));
        if !second
            && target_mod != &mod_path
            && !pre_local.contains(rident)
            && imported_idents.insert(rident.clone())
        {
            let _ = writeln!(out, "    use crate::{target_mod}::{rident};");
        }
    }
    out.push('\n');

    // What the usages and nested definitions of this package may not be called.
    let mut taken: BTreeSet<String> = pre_local.union(&imported_idents).cloned().collect();
    taken.extend(global_defs.values().map(|(_, rident, _)| rident.clone()));

    // Track local names in this package to avoid duplicate Rust struct/module definitions
    let mut local_names = BTreeSet::new();
    let mut local_mods = BTreeSet::new();
    for m in &pkg.members {
        match m {
            PackageMember::ItemDef(i) => {
                if local_names.insert(to_pascal_ident(&i.name)) {
                    emit_rust_item_def(i, &features.enums, out);
                }
            }
            PackageMember::EnumDef(e) => {
                if local_names.insert(to_pascal_ident(&e.name)) {
                    emit_rust_enum_def(e, None, out);
                }
            }
            PackageMember::PortDef(p) => {
                if local_names.insert(to_pascal_ident(&p.name)) {
                    emit_rust_port_def(p, &features.enums, out);
                }
            }
            PackageMember::InterfaceDef(i) => {
                if local_names.insert(to_pascal_ident(&i.name)) {
                    emit_rust_interface_def(i, &features.enums, out);
                }
            }
            PackageMember::ConnectionDef(c) => {
                if local_names.insert(to_pascal_ident(&c.name)) {
                    emit_rust_connection_def(c, out);
                }
            }
            PackageMember::ActionDef(a) => {
                if local_names.insert(to_pascal_ident(&a.name)) {
                    emit_action(a, pkg, behaviors, dropped, out);
                }
            }
            PackageMember::StateDef(s) => {
                if local_names.insert(to_pascal_ident(&s.name)) {
                    emit_state(s, pkg, behaviors, dropped, out);
                }
            }
            PackageMember::RequirementDef(r) => {
                if local_names.insert(to_pascal_ident(&r.name)) {
                    emit_rust_requirement_def(r, &features.enums, dropped, out);
                }
            }
            PackageMember::RequirementUsage(ru) => {
                if local_names.insert(to_pascal_ident(&ru.name)) {
                    for s in &ru.satisfies {
                        report_satisfy_name(s, &ru.name, dropped, out);
                    }
                    emit_rust_specification(ru, global_defs, out);
                }
            }
            PackageMember::VerificationDef(vd) => {
                if local_names.insert(to_pascal_ident(&vd.name)) {
                    emit_rust_verification_def(vd, global_defs, out);
                }
            }
            PackageMember::AttributeDef(d) => {
                if local_names.insert(to_pascal_ident(&d.name)) {
                    for a in &d.attributes {
                        if let Some(why) = structure::attribute_gap(a) {
                            let name = a.name.as_deref().unwrap_or("");
                            drop_construct(
                                ("attribute_detail", name, &d.name),
                                Some(why),
                                dropped,
                                out,
                            );
                        }
                    }
                    emit_features_def(
                        "attribute_def",
                        d,
                        &to_pascal_ident(&d.name),
                        &features.enums,
                        out,
                    );
                }
            }
            PackageMember::FlowDef(f) => {
                if local_names.insert(to_pascal_ident(&f.name)) {
                    let d = AttributeDef {
                        name: f.name.clone(),
                        is_abstract: f.is_abstract,
                        doc: f.doc.clone(),
                        specializes: f.specializes.clone(),
                        attributes: f.attributes.clone(),
                    };
                    emit_features_def(
                        "flow_def",
                        &d,
                        &to_pascal_ident(&f.name),
                        &features.enums,
                        out,
                    );
                }
            }
            PackageMember::AttributeUsage(a) => {
                if let Some(why) = structure::attribute_gap(a) {
                    let name = a.name.as_deref().unwrap_or("");
                    drop_construct(
                        ("attribute_usage", name, &pkg.name),
                        Some(why),
                        dropped,
                        out,
                    );
                }
                emit_doc_comments(&a.doc, "    ", out);
                emit_rust_tbd_attrs(&a.tbd, "    ", out);
                out.push_str(&structure::constant(a, &attr_args(a), &mut taken));
            }
            PackageMember::PartDef(p) => {
                if local_names.insert(to_pascal_ident(&p.name)) {
                    let mut cx = PartContext {
                        behaviors,
                        features,
                        global_defs,
                        taken: &mut taken,
                        dropped,
                    };
                    emit_part(p, PartForm::default(), &mut cx, out);
                }
            }
            PackageMember::PartUsage(u) => {
                let own = u
                    .name
                    .as_deref()
                    .or(u.redefines.first().map(|r| r.as_str()));
                let name = structure::free_name(to_pascal_ident(own.unwrap_or("part")), &mut taken);
                let mut cx = PartContext {
                    behaviors,
                    features,
                    global_defs,
                    taken: &mut taken,
                    dropped,
                };
                emit_usage("usage", u, &name, &mut cx, out);
            }
            // On the package itself, see above.
            PackageMember::Satisfy(_)
            | PackageMember::Allocation(_)
            | PackageMember::FlowUsage(_) => {}
            PackageMember::CalcDef(c) => {
                if local_names.insert(to_pascal_ident(&c.name)) {
                    match (behaviors.calls(c) || c.rate_of.is_some()).then(|| behaviors.calc(c)) {
                        Some(Ok(function)) => out.push_str(&function),
                        _ => emit_rust_calc_def(c, out),
                    }
                }
            }
            PackageMember::AnalysisDef(a) => {
                if local_names.insert(to_pascal_ident(&a.name)) {
                    emit_rust_analysis_def(a, out);
                }
            }
            PackageMember::AnalysisUsage(a) => {
                if local_names.insert(to_pascal_ident(&a.name)) {
                    emit_rust_analysis_usage(a, out);
                }
            }
            PackageMember::Package(sub) => {
                let sub_mod = to_snake_ident(&sub.name);
                if local_mods.insert(sub_mod) {
                    emit_rust_package(
                        sub,
                        &mod_path,
                        pkg_map,
                        behaviors,
                        features,
                        global_defs,
                        has_stubs,
                        dropped,
                        out,
                    );
                    out.push('\n');
                }
            }
            other => {
                let (kind, name) = member_name(other);
                drop_construct((kind, name, &pkg.name), None, dropped, out);
            }
        }
    }

    let _ = writeln!(out, "}}");
}

/// The kind and the name of a package member that the Rust DSL has no form for.
/// `satisfy`, `allocate` and flows of the package itself.
fn emit_package_links(
    pkg: &Package,
    features: &Features<'_>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    let text = |s: &str| format!("\"{}\"", escape_rust_str(s));
    for m in &pkg.members {
        let mut args = Vec::new();
        let kind = match m {
            PackageMember::Satisfy(s) => {
                report_satisfy_name(s, &pkg.name, dropped, out);
                args.push(format!("requirement = {}", text(&s.requirement)));
                args.extend(s.by.iter().map(|b| format!("by = {}", text(b))));
                args.extend(s.asserted.then(|| "assert".to_string()));
                "satisfy"
            }
            PackageMember::Allocation(a) => {
                args.extend(a.name.iter().map(|n| format!("name = {}", text(n))));
                args.push(format!("from = {}, to = {}", text(&a.from), text(&a.to)));
                "allocate"
            }
            PackageMember::FlowUsage(f) => {
                match features.flow(None, f) {
                    Ok(line) => out.push_str(&format!("{line}\n")),
                    Err(why) => {
                        let what = ("flow", f.name.as_deref().unwrap_or(""), pkg.name.as_str());
                        drop_construct(what, Some(why), dropped, out);
                    }
                }
                continue;
            }
            _ => continue,
        };
        let _ = writeln!(out, "#[sysml::{kind}({})]", args.join(", "));
    }
}

fn member_name(m: &PackageMember) -> (&'static str, &str) {
    match m {
        PackageMember::CalcUsage(c) => ("calc_usage", &c.name),
        PackageMember::ViewUsage(v) => ("view", &v.name),
        PackageMember::MetadataDef(d) => ("metadata_def", &d.name),
        _ => ("member", ""),
    }
}

/// An action definition: a function when it has steps that Rust can run, else a declaration.
fn emit_action(
    a: &ActionDef,
    pkg: &Package,
    behaviors: &Behaviors<'_>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    if !a.body.is_empty() {
        match behaviors.action(a) {
            Ok(function) => return out.push_str(&function),
            Err(why) => {
                let what = ("action_steps", a.name.as_str(), pkg.name.as_str());
                drop_construct(what, Some(&why), dropped, out);
            }
        }
    }
    for s in &a.subactions {
        if !is_plain_subaction(s) {
            let what = ("action_steps", s.name.as_str(), a.name.as_str());
            drop_construct(what, Some("steps written in place"), dropped, out);
        }
    }
    emit_rust_action_def(a, out);
}

fn is_plain_subaction(s: &ActionUsage) -> bool {
    s.references.is_none()
        && s.arguments.is_empty()
        && s.steps.is_empty()
        && s.body.is_empty()
        && s.doc.is_none()
}

/// A state definition: an enum when Rust can run it, else a declaration.
fn emit_state(
    s: &StateDef,
    pkg: &Package,
    behaviors: &Behaviors<'_>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    let why = match behaviors.state(s, false) {
        Ok(machine) => return out.push_str(&machine),
        Err(why) => why,
    };
    // `#[sysml::do_action]` holds a list of actions.
    let plain_do = |a: &ActionUsage| {
        a.references.is_none()
            && a.type_name.is_none()
            && a.arguments.is_empty()
            && a.body.is_empty()
    };
    let has_more = !s.states.is_empty()
        || !s.transitions.is_empty()
        || s.is_parallel
        || s.subject_type.is_some()
        || s.entry_action.is_some()
        || s.exit_action.is_some()
        || !s.do_action.as_ref().is_none_or(plain_do);
    if has_more {
        let what = ("state_machine", s.name.as_str(), pkg.name.as_str());
        drop_construct(what, Some(&why), dropped, out);
    }
    emit_rust_state_def(s, out);
}

/// `exhibit state x { ... }` in a part: the machine gets a Rust type of its own.
/// Returns the usage name and the type of each.
fn emit_inline_states(
    p: &PartDef,
    behaviors: &Behaviors<'_>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) -> Vec<(String, String)> {
    let mut types = Vec::new();
    for st in p.exhibit_states.iter().filter(|st| st.type_name.is_none()) {
        let name = format!("{}{}", to_pascal_ident(&p.name), to_pascal_ident(&st.name));
        let machine = StateDef {
            name: name.clone(),
            is_abstract: false,
            is_parallel: st.is_parallel,
            doc: st.doc.clone(),
            specializes: Vec::new(),
            subject_type: None,
            initial_state: st.initial_state.clone(),
            entry_action: st.entry_action.clone(),
            do_action: st.do_action.clone(),
            exit_action: st.exit_action.clone(),
            states: st.states.clone(),
            transitions: st.transitions.clone(),
            tbd: st.tbd.clone(),
        };
        match behaviors.state(&machine, true) {
            Ok(code) => {
                out.push_str(&code);
                types.push((st.name.clone(), name));
            }
            Err(why) => {
                let what = ("state_machine", st.name.as_str(), p.name.as_str());
                drop_construct(what, Some(&why), dropped, out);
            }
        }
    }
    types
}

fn emit_rust_verification_def(vd: &VerificationDef, global_defs: &GlobalDefs, out: &mut String) {
    let rname = to_pascal_ident(&vd.name);
    emit_doc_comments(&vd.doc, "    ", out);
    let _ = writeln!(out, "    #[sysml::verification]");
    if rname != vd.name {
        let _ = writeln!(
            out,
            "    #[sysml::name = \"{}\"]",
            escape_rust_str(&vd.name)
        );
    }
    for v in &vd.verifies {
        let rty = rust_type_as(DefCategory::Requirement, &v.requirement, global_defs);
        let _ = writeln!(out, "    #[sysml::verify(req = {rty})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {rname};");
    out.push('\n');
}

/// The key of a definition whose name something of another kind already has.
fn kind_key(name: &str, cat: DefCategory) -> String {
    format!("{name} {cat:?}")
}

/// [`rust_type_for_sysml`] for a definition of a known kind.
fn rust_type_as(cat: DefCategory, raw: &str, global_defs: &GlobalDefs) -> String {
    let simple = raw.rsplit("::").next().unwrap_or(raw).trim();
    if global_defs.get(simple).is_some_and(|d| d.2 != cat) {
        if let Some((module, ident, _)) = global_defs.get(&kind_key(simple, cat)) {
            return format!("crate::{module}::{ident}");
        }
    }
    rust_type_for_sysml(raw, global_defs)
}

fn rust_type_for_sysml(raw: &str, global_defs: &GlobalDefs) -> String {
    let simple = raw.rsplit("::").next().unwrap_or(raw).trim();
    match simple {
        "Real" | "RatioValue" => "f64".to_string(),
        "Integer" | "Natural" => "i64".to_string(),
        "Boolean" => "bool".to_string(),
        "String" => "String".to_string(),
        other => {
            if let Some((_, rident, _)) = global_defs.get(other) {
                rident.clone()
            } else {
                to_pascal_ident(other)
            }
        }
    }
}

fn emit_rust_item_def(i: &ItemDef, enums: &Enums<'_>, out: &mut String) {
    let rname = to_pascal_ident(&i.name);
    emit_doc_comments(&i.doc, "    ", out);
    if i.is_abstract {
        let _ = writeln!(out, "    #[sysml::item(abstract)]");
    } else {
        let _ = writeln!(out, "    #[sysml::item]");
    }
    emit_rust_tbd_attrs(&i.tbd, "    ", out);
    if rname != i.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&i.name));
    }
    if !i.specializes.is_empty() {
        let specs = i
            .specializes
            .iter()
            .map(|s| to_pascal_ident(s.rsplit("::").next().unwrap_or(s)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if i.attributes.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for a in &i.attributes {
            emit_rust_attr_field(a, enums, &mut used, out);
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

/// `attribute def` or `flow def`: `kind` is the macro, with its arguments.
fn emit_features_def(
    kind: &str,
    d: &AttributeDef,
    rname: &str,
    enums: &Enums<'_>,
    out: &mut String,
) {
    emit_doc_comments(&d.doc, "    ", out);
    let mut args: Vec<String> = Vec::new();
    let (kind, inline) = kind.split_once(' ').unwrap_or((kind, ""));
    args.extend((!inline.is_empty()).then(|| inline.to_string()));
    args.extend(d.is_abstract.then(|| "abstract".to_string()));
    let bases = d.specializes.iter();
    args.extend(bases.map(|b| format!("specializes = \"{}\"", escape_rust_str(b))));
    let args = if args.is_empty() {
        String::new()
    } else {
        format!("({})", args.join(", "))
    };
    let _ = writeln!(out, "    #[sysml::{kind}{args}]");
    if rname != d.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&d.name));
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {rname} {{");
    let mut used = BTreeSet::new();
    for a in &d.attributes {
        emit_rust_attr_field(a, enums, &mut used, out);
    }
    let _ = writeln!(out, "    }}\n");
}

/// Everything of a part besides its struct: its state machines, nested definitions, the bodies
/// of its parts, flows and bindings.
fn emit_part(p: &PartDef, mut form: PartForm, cx: &mut PartContext<'_, '_>, out: &mut String) {
    if p.is_variation {
        return emit_variation(p, cx, out);
    }
    let owner = form
        .rust_name
        .clone()
        .unwrap_or_else(|| to_pascal_ident(&p.name));
    let inline = emit_inline_states(p, cx.behaviors, cx.dropped, out);
    let mut nested = Vec::new();
    for ad in &p.attribute_defs {
        let name = structure::free_name(to_pascal_ident(&ad.name), cx.taken);
        emit_features_def("attribute_def inline", ad, &name, &cx.features.enums, out);
        nested.push(name);
    }
    for ed in &p.enum_defs {
        let name = structure::free_name(to_pascal_ident(&ed.name), cx.taken);
        emit_rust_enum_def(ed, Some(&name), out);
        nested.push(name);
    }
    if !nested.is_empty() {
        form.lines
            .push(format!("#[sysml::nested({})]", nested.join(", ")));
    }
    for (i, sub) in p.parts.iter().enumerate().filter(|(_, u)| u.has_body()) {
        let own = sub
            .name
            .as_deref()
            .or(sub.redefines.first().map(|r| r.as_str()));
        let name = format!("{owner}{}", to_pascal_ident(own.unwrap_or("part")));
        let name = structure::free_name(name, cx.taken);
        emit_usage("inline", sub, &name, cx, out);
        form.bodies.insert(i, name);
    }
    for f in &p.flows {
        match cx.features.flow(Some(p), f) {
            Ok(line) => form.lines.push(line),
            Err(why) => {
                let name = f.name.as_deref().unwrap_or("");
                drop_construct(("flow", name, &p.name), Some(why), cx.dropped, out);
            }
        }
    }
    form.lines
        .extend(p.allocations.iter().map(|a| cx.features.allocate(p, a)));
    form.lines
        .extend(p.bindings.iter().map(|b| cx.features.bind(p, b)));
    let (safety, gaps) = cx.features.safety.part(p);
    form.lines.extend(safety);
    for why in gaps {
        drop_construct(("safety_metadata", "", &p.name), Some(why), cx.dropped, out);
    }
    report_gaps(p, cx.dropped, out);
    emit_rust_part_def(p, &inline, &form, cx.features, cx.global_defs, out);
}

/// A part usage as a struct: `usage` for one in a package, `inline` for the body of a part.
fn emit_usage(
    form: &str,
    u: &PartUsage,
    name: &str,
    cx: &mut PartContext<'_, '_>,
    out: &mut String,
) {
    let body = PartDef::of_usage(u, u.name.as_deref().unwrap_or(name));
    let body = match form {
        "inline" => PartDef {
            name: name.to_string(),
            is_individual: false,
            doc: None,
            tbd: Vec::new(),
            ..body
        },
        _ => body,
    };
    let mut form = PartForm {
        rust_name: Some(name.to_string()),
        args: structure::usage_args(form, u),
        ..PartForm::default()
    };
    let portions: Vec<String> = u
        .portions
        .iter()
        .map(|p| emit_portion(p, name, cx, out))
        .collect();
    if !portions.is_empty() {
        form.lines
            .push(format!("#[sysml::portions({})]", portions.join(", ")));
    }
    emit_part(&body, form, cx, out);
}

/// A snapshot or time slice as a struct; returns its name.
fn emit_portion(
    p: &PortionUsage,
    owner: &str,
    cx: &mut PartContext<'_, '_>,
    out: &mut String,
) -> String {
    let usage = p.as_usage();
    let name = structure::free_name(format!("{owner}{}", to_pascal_ident(&p.name)), cx.taken);
    let kind = match p.kind {
        PortionKind::Snapshot => "snapshot",
        PortionKind::Timeslice => "timeslice",
    };
    let mut form = PartForm {
        rust_name: Some(name.clone()),
        args: structure::usage_args(kind, &usage),
        ..PartForm::default()
    };
    form.args.extend(p.is_then.then(|| "then".to_string()));
    let conditions = p.assert_constraints.iter();
    form.lines.extend(
        conditions.map(|c| format!("#[sysml::assert_constraint(\"{}\")]", escape_rust_str(c))),
    );
    let inner: Vec<String> = p
        .portions
        .iter()
        .map(|q| emit_portion(q, &name, cx, out))
        .collect();
    if !inner.is_empty() {
        form.lines
            .push(format!("#[sysml::portions({})]", inner.join(", ")));
    }
    emit_part(&PartDef::of_usage(&usage, &p.name), form, cx, out);
    name
}

/// The choices of a product line as an enum of parts.
fn emit_variation(p: &PartDef, cx: &mut PartContext<'_, '_>, out: &mut String) {
    let plain = PartDef {
        name: p.name.clone(),
        is_variation: true,
        doc: p.doc.clone(),
        tbd: p.tbd.clone(),
        specializes: p.specializes.clone(),
        variants: p.variants.clone(),
        ..PartDef::default()
    };
    if *p != plain || p.specializes.len() > 1 {
        let what = ("variation", p.name.as_str(), "");
        drop_construct(what, Some("more than a list of choices"), cx.dropped, out);
    }
    let part = |ty: &String| rust_type_as(DefCategory::Part, ty, cx.global_defs);
    emit_doc_comments(&p.doc, "    ", out);
    let of = p.specializes.first().map(|b| format!("(of = {})", part(b)));
    let _ = writeln!(out, "    #[sysml::variation{}]", of.unwrap_or_default());
    emit_rust_tbd_attrs(&p.tbd, "    ", out);
    let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&p.name));
    let _ = writeln!(out, "    #[derive(Debug, Clone)]");
    let _ = writeln!(out, "    pub enum {} {{", to_pascal_ident(&p.name));
    for v in &p.variants {
        emit_doc_comments(&v.doc, "        ", out);
        let _ = writeln!(
            out,
            "        #[sysml::name = \"{}\"]",
            escape_rust_str(&v.name)
        );
        let _ = writeln!(
            out,
            "        {}({}),",
            to_pascal_ident(&v.name),
            part(&v.type_name)
        );
    }
    let _ = writeln!(out, "    }}\n");
}

/// What the Rust form of a part's features leaves out.
fn report_gaps(p: &PartDef, dropped: &mut Vec<RustDropped>, out: &mut String) {
    for a in &p.attributes {
        if let Some(why) = structure::attribute_gap(a) {
            let name = a.name.as_deref().unwrap_or("");
            drop_construct(("attribute_detail", name, &p.name), Some(why), dropped, out);
        }
    }
    for x in p.performs.iter().filter(|x| !has_rust_perform(x)) {
        let name = x.name.as_deref().or(x.references.as_deref()).unwrap_or("");
        drop_construct(
            ("perform", name, &p.name),
            Some("neither typed nor a plain reference"),
            dropped,
            out,
        );
    }
    for x in p.performs.iter().filter(|x| x.detail.is_some()) {
        let name = x.name.as_deref().or(x.references.as_deref()).unwrap_or("");
        drop_construct(
            ("perform_detail", name, &p.name),
            Some("its arguments and steps"),
            dropped,
            out,
        );
    }
    for s in &p.satisfies {
        report_satisfy_name(s, &p.name, dropped, out);
    }
    for c in p
        .connections
        .iter()
        .filter(|c| c.from.is_none() || c.to.is_none() || !c.attributes.is_empty())
    {
        let name = c.name.as_deref().unwrap_or("");
        drop_construct(
            ("connection_detail", name, &p.name),
            Some("no ends, or values of its own"),
            dropped,
            out,
        );
    }
    for q in &p.ports {
        if let Some(why) = structure::port_gap(q) {
            drop_construct(("port_detail", &q.name, &p.name), Some(why), dropped, out);
        }
    }
}

fn has_rust_perform(x: &PerformAction) -> bool {
    let typed = x.name.is_some() && x.action_type.is_some() && x.references.is_none();
    let reference = x.name.is_none() && x.action_type.is_none() && x.references.is_some();
    reference || typed && x.redefines.is_empty()
}

/// What writing a part needs to know.
struct PartContext<'a, 'm> {
    behaviors: &'a Behaviors<'m>,
    features: &'a Features<'m>,
    global_defs: &'a GlobalDefs,
    /// Rust names in use in the module.
    taken: &'a mut BTreeSet<String>,
    dropped: &'a mut Vec<RustDropped>,
}

fn emit_rust_enum_def(e: &EnumDef, inline: Option<&str>, out: &mut String) {
    let rname = inline.map_or_else(|| to_pascal_ident(&e.name), str::to_string);
    emit_doc_comments(&e.doc, "    ", out);
    let args = if inline.is_some() { "(inline)" } else { "" };
    let _ = writeln!(out, "    #[sysml::enum_def{args}]");
    if rname != e.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&e.name));
    }
    let default = if e.variants.is_empty() {
        ""
    } else {
        ", Default"
    };
    let _ = writeln!(
        out,
        "    #[derive(Debug, Clone, Copy, PartialEq, Eq{default})]"
    );
    let _ = writeln!(out, "    pub enum {rname} {{");
    for (i, v) in e.variants.iter().enumerate() {
        let rv = to_pascal_ident(v);
        if i == 0 {
            let _ = writeln!(out, "        #[default]");
        }
        let _ = writeln!(out, "        #[sysml::name = \"{}\"]", escape_rust_str(v));
        let _ = writeln!(out, "        {rv},");
    }
    let _ = writeln!(out, "    }}");
    out.push('\n');
}

fn emit_rust_port_def(p: &PortDef, enums: &Enums<'_>, out: &mut String) {
    let rname = to_pascal_ident(&p.name);
    emit_doc_comments(&p.doc, "    ", out);
    let has_directed_item = p
        .items
        .iter()
        .any(|it| matches!(it.direction, Some(Direction::In | Direction::Out)));
    let mut args = Vec::new();
    args.extend(p.is_abstract.then_some("abstract"));
    args.extend((p.is_symmetric || !has_directed_item).then_some("symmetric"));
    if args.is_empty() {
        let _ = writeln!(out, "    #[sysml::port]");
    } else {
        let _ = writeln!(out, "    #[sysml::port({})]", args.join(", "));
    }
    emit_rust_tbd_attrs(&p.tbd, "    ", out);
    if rname != p.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&p.name));
    }
    if !p.specializes.is_empty() {
        let specs = p
            .specializes
            .iter()
            .map(|s| to_pascal_ident(s.rsplit("::").next().unwrap_or(s)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if p.items.is_empty() && p.attributes.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for it in &p.items {
            let fname = unique_ident(&to_snake_ident(&it.name), &mut used);
            match it.direction {
                Some(Direction::In) => {
                    let _ = writeln!(out, "        #[sysml::in_item]");
                }
                Some(Direction::Out) => {
                    let _ = writeln!(out, "        #[sysml::out]");
                }
                Some(Direction::InOut) => {
                    let _ = writeln!(out, "        #[sysml::inout]");
                }
                None => {}
            }
            let _ = writeln!(
                out,
                "        #[sysml::name = \"{}\"]",
                escape_rust_str(&it.name)
            );
            let rty = to_pascal_ident(it.type_name.rsplit("::").next().unwrap_or(&it.type_name));
            let _ = writeln!(out, "        pub {fname}: {rty},");
        }
        for a in &p.attributes {
            emit_rust_attr_field(a, enums, &mut used, out);
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_interface_def(i: &InterfaceDef, enums: &Enums<'_>, out: &mut String) {
    let rname = to_pascal_ident(&i.name);
    emit_doc_comments(&i.doc, "    ", out);
    if i.is_abstract || (i.ends.is_empty() && i.specializes.is_empty()) {
        let _ = writeln!(out, "    #[sysml::interface(abstract)]");
    } else if i.ends.len() == 2 && i.ends[0].type_name != i.ends[1].type_name {
        let _ = writeln!(out, "    #[sysml::interface(adapts)]");
    } else {
        let _ = writeln!(out, "    #[sysml::interface]");
    }
    emit_rust_tbd_attrs(&i.tbd, "    ", out);
    if rname != i.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&i.name));
    }
    if !i.specializes.is_empty() {
        let specs = i
            .specializes
            .iter()
            .map(|s| to_pascal_ident(s.rsplit("::").next().unwrap_or(s)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {rname} {{");
    let mut used = BTreeSet::new();
    for end in &i.ends {
        let fname = unique_ident(&to_snake_ident(&end.name), &mut used);
        let _ = writeln!(out, "        #[sysml::end]");
        let _ = writeln!(
            out,
            "        #[sysml::name = \"{}\"]",
            escape_rust_str(&end.name)
        );
        let base_ty = to_pascal_ident(end.type_name.rsplit("::").next().unwrap_or(&end.type_name));
        let rty = if end.conjugated {
            format!("Conjugated<{base_ty}>")
        } else {
            base_ty
        };
        let _ = writeln!(out, "        pub {fname}: {rty},");
    }
    for a in &i.attributes {
        emit_rust_attr_field(a, enums, &mut used, out);
    }
    let _ = writeln!(out, "    }}");
    out.push('\n');
}

fn emit_rust_connection_def(c: &ConnectionDef, out: &mut String) {
    let rname = to_pascal_ident(&c.name);
    emit_doc_comments(&c.doc, "    ", out);
    if c.is_abstract {
        let _ = writeln!(out, "    #[sysml::connection(abstract)]");
    } else {
        let _ = writeln!(out, "    #[sysml::connection]");
    }
    if rname != c.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&c.name));
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if c.ends.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for e in &c.ends {
            let fname = unique_ident(&to_snake_ident(&e.name), &mut used);
            let mut opts = vec![format!("kind = \"{}\"", escape_rust_str(&e.kind_keyword))];
            if let Some(m) = &e.multiplicity {
                opts.push(format!("mult = \"{}\"", m.render()));
            }
            for sub in &e.subsets {
                opts.push(format!("subsets = \"{}\"", escape_rust_str(sub)));
            }
            let _ = writeln!(out, "        #[sysml::end({})]", opts.join(", "));
            let _ = writeln!(
                out,
                "        #[sysml::name = \"{}\"]",
                escape_rust_str(&e.name)
            );
            let rty = to_pascal_ident(e.type_name.rsplit("::").next().unwrap_or(&e.type_name));
            let _ = writeln!(out, "        pub {fname}: {rty},");
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_action_def(a: &ActionDef, out: &mut String) {
    let rname = to_pascal_ident(&a.name);
    emit_doc_comments(&a.doc, "    ", out);
    if a.is_abstract {
        let _ = writeln!(out, "    #[sysml::action(abstract)]");
    } else {
        let _ = writeln!(out, "    #[sysml::action]");
    }
    if rname != a.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&a.name));
    }
    if !a.specializes.is_empty() {
        let specs = a
            .specializes
            .iter()
            .map(|s| to_pascal_ident(s.rsplit("::").next().unwrap_or(s)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    for step in &a.steps {
        if let Some(st) = &step.type_name {
            let sty = to_pascal_ident(st.rsplit("::").next().unwrap_or(st));
            let _ = writeln!(out, "    #[sysml::step({}: {sty})]", step.name);
        }
    }
    for s in &a.subactions {
        let mut opts = vec![format!("name = \"{}\"", escape_rust_str(&s.name))];
        if let Some(t) = &s.type_name {
            let ty = to_pascal_ident(t.rsplit("::").next().unwrap_or(t));
            opts.push(format!("action = {ty}"));
        }
        if let Some(m) = &s.multiplicity {
            opts.push(format!("mult = \"{}\"", m.render()));
        }
        for r in &s.redefines {
            opts.push(format!("redefines = \"{}\"", escape_rust_str(r)));
        }
        let _ = writeln!(out, "    #[sysml::subaction({})]", opts.join(", "));
    }
    for rf in &a.refinements {
        let _ = writeln!(
            out,
            "    #[sysml::refines(client = \"{}\", supplier = \"{}\")]",
            escape_rust_str(&rf.client),
            escape_rust_str(&rf.supplier)
        );
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if a.params.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for p in &a.params {
            let fname = unique_ident(&to_snake_ident(&p.name), &mut used);
            let dir_attr = match p.direction {
                Direction::In => "#[sysml::in_param]",
                Direction::Out => "#[sysml::out_param]",
                Direction::InOut => "#[sysml::inout_param]",
            };
            let _ = writeln!(out, "        {dir_attr}");
            let _ = writeln!(
                out,
                "        #[sysml::name = \"{}\"]",
                escape_rust_str(&p.name)
            );
            let rty = match p.type_name.as_str() {
                "Boolean" => "bool".to_string(),
                "Integer" => "i64".to_string(),
                "Real" => "f64".to_string(),
                "String" => "String".to_string(),
                other => to_pascal_ident(other.rsplit("::").next().unwrap_or(other)),
            };
            let _ = writeln!(out, "        pub {fname}: {rty},");
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_state_def(s: &StateDef, out: &mut String) {
    let rname = to_pascal_ident(&s.name);
    emit_doc_comments(&s.doc, "    ", out);
    if s.is_abstract {
        let _ = writeln!(out, "    #[sysml::state(abstract)]");
    } else {
        let _ = writeln!(out, "    #[sysml::state]");
    }
    emit_rust_tbd_attrs(&s.tbd, "    ", out);
    if rname != s.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&s.name));
    }
    if !s.specializes.is_empty() {
        let specs = s
            .specializes
            .iter()
            .map(|sp| to_pascal_ident(sp.rsplit("::").next().unwrap_or(sp)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    if let Some(da) = &s.do_action {
        let steps = da
            .steps
            .iter()
            .map(|st| {
                if let Some(ty) = &st.type_name {
                    let rty = to_pascal_ident(ty.rsplit("::").next().unwrap_or(ty));
                    format!("{}: {rty}", st.name)
                } else {
                    st.name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "    #[sysml::do_action(name = \"{}\", steps = [{steps}])]",
            escape_rust_str(&da.name)
        );
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {rname};");
    out.push('\n');
}

fn emit_rust_requirement_def(
    r: &RequirementDef,
    enums: &Enums<'_>,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    let rname = to_pascal_ident(&r.name);
    emit_doc_comments(&r.doc, "    ", out);
    let mut args = Vec::new();
    if r.is_abstract {
        args.push("abstract".to_string());
    }
    if let Some(short) = &r.short_name {
        args.push(format!("id = \"{}\"", escape_rust_str(short)));
    }
    if args.is_empty() {
        let _ = writeln!(out, "    #[sysml::requirement]");
    } else {
        let _ = writeln!(out, "    #[sysml::requirement({})]", args.join(", "));
    }
    emit_rust_tbd_attrs(&r.tbd, "    ", out);
    if rname != r.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&r.name));
    }
    if !r.specializes.is_empty() {
        let specs = r
            .specializes
            .iter()
            .map(|sp| to_pascal_ident(sp.rsplit("::").next().unwrap_or(sp)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    match r.safety_goal.as_ref().map(safety::goal) {
        Some(Ok(line)) => drop(writeln!(out, "    {line}")),
        Some(Err(why)) => drop_construct(
            ("safety_metadata", "SafetyGoal", &r.name),
            Some(why),
            dropped,
            out,
        ),
        None => {}
    }
    if let Some(rat) = &r.rationale {
        let _ = writeln!(out, "    #[sysml::rationale(\"{}\")]", escape_rust_str(rat));
    }
    if let Some(subj) = &r.subject {
        let st = to_pascal_ident(
            subj.type_name
                .rsplit("::")
                .next()
                .unwrap_or(&subj.type_name),
        );
        let _ = writeln!(
            out,
            "    #[sysml::subject(name = \"{}\", ty = {st})]",
            escape_rust_str(&subj.name)
        );
    }
    for c in &r.assume_constraints {
        let _ = writeln!(
            out,
            "    #[sysml::assume_constraint(\"{}\")]",
            escape_rust_str(c)
        );
    }
    for c in &r.require_constraints {
        let _ = writeln!(
            out,
            "    #[sysml::require_constraint(\"{}\")]",
            escape_rust_str(c)
        );
    }
    for rf in &r.refinements {
        let _ = writeln!(
            out,
            "    #[sysml::refines(client = \"{}\", supplier = \"{}\")]",
            escape_rust_str(&rf.client),
            escape_rust_str(&rf.supplier)
        );
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if r.attributes.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for a in &r.attributes {
            emit_rust_attr_field(a, enums, &mut used, out);
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_specification(ru: &RequirementUsage, global_defs: &GlobalDefs, out: &mut String) {
    let rname = to_pascal_ident(&ru.name);
    emit_doc_comments(&ru.doc, "    ", out);
    let _ = writeln!(
        out,
        "    #[sysml::specification(name = \"{}\")]",
        escape_rust_str(&ru.name)
    );
    if let Some(subj) = &ru.subject {
        let is_part = global_defs
            .get(subj.type_name.rsplit("::").next().unwrap_or(""))
            .is_none_or(|d| d.2 == DefCategory::Part);
        let st = match is_part {
            true => rust_type_for_sysml(&subj.type_name, global_defs),
            false => format!("\"{}\"", escape_rust_str(&subj.type_name)),
        };
        let _ = writeln!(
            out,
            "    #[sysml::subject(name = \"{}\", ty = {st})]",
            escape_rust_str(&subj.name)
        );
    }
    // Map nested requirement usage names -> their ReqDef types so `satisfy 'clr-R050' by ...`
    // can compile-time check against the actual RequirementDef struct!
    let mut nested_req_types: BTreeMap<String, String> = BTreeMap::new();
    for n in &ru.nested_requirements {
        if let Some(ty) = &n.type_name {
            nested_req_types.insert(
                n.name.clone(),
                rust_type_as(DefCategory::Requirement, ty, global_defs),
            );
        }
    }
    for sat in &ru.satisfies {
        let req_ty = nested_req_types
            .get(&sat.requirement)
            .cloned()
            .unwrap_or_else(|| {
                rust_type_as(DefCategory::Requirement, &sat.requirement, global_defs)
            });
        let mut parts = vec![
            format!("req = {req_ty}"),
            format!("requirement = \"{}\"", escape_rust_str(&sat.requirement)),
        ];
        if let Some(by) = &sat.by {
            parts.push(format!("by = \"{}\"", escape_rust_str(by)));
        }
        if sat.asserted {
            parts.push("assert".to_string());
        }
        let _ = writeln!(out, "    #[sysml::satisfy({})]", parts.join(", "));
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if ru.nested_requirements.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for n in &ru.nested_requirements {
            let fname = unique_ident(&to_snake_ident(&n.name), &mut used);
            let rty = n
                .type_name
                .as_deref()
                .map(|t| rust_type_as(DefCategory::Requirement, t, global_defs))
                .unwrap_or_else(|| "()".to_string());
            let _ = writeln!(
                out,
                "        #[sysml::requirement_ref(name = \"{}\")]",
                escape_rust_str(&n.name)
            );
            let _ = writeln!(out, "        pub {fname}: {rty},");
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

/// The product-line attribute of a part def and how many leading `specializes` entries it
/// implies (a module variant / product feature variant: its parent; a product feature: its
/// core; a product: its core and product features, core first as `rsysdsl` emits them).
fn rust_pl_attr(
    m: &sysml_ir::PlMark,
    specializes: &[String],
    flags: &[&str],
    global_defs: &GlobalDefs,
) -> (Option<String>, usize) {
    let ty = |s: &str| rust_type_for_sysml(s, global_defs);
    let simple = |s: &String| s.rsplit("::").next().unwrap_or(s).to_string();
    let mut args: Vec<String> = Vec::new();
    let list = |key: &str, v: &[String]| -> Option<String> {
        (!v.is_empty()).then(|| {
            format!(
                "{key}({})",
                v.iter().map(|n| ty(n)).collect::<Vec<_>>().join(", ")
            )
        })
    };
    let (name, implied) = match m.role {
        PlRole::Module | PlRole::ModuleVariant | PlRole::FeatureVariant => {
            let attr = if m.role == PlRole::FeatureVariant {
                "feature"
            } else {
                "module"
            };
            let parent = m.variant_of.as_ref().and_then(|v| {
                specializes
                    .iter()
                    .position(|s| simple(s) == *v)
                    .map(|i| (i, v))
            });
            match parent {
                // Only the leading entry can be implied (the attribute adds it first).
                Some((0, v)) => {
                    args.push(format!("variant_of = {}", ty(v)));
                    (attr, 1)
                }
                _ if m.role == PlRole::FeatureVariant => return (None, 0),
                _ => (attr, 0),
            }
        }
        PlRole::Core => ("product_core", 0),
        PlRole::Feature => {
            let Some(core) = specializes.first() else {
                return (None, 0);
            };
            args.push(format!("core = {}", ty(core)));
            args.extend(list("requires", &m.requires));
            args.extend(list("excludes", &m.excludes));
            ("feature", 1)
        }
        PlRole::Product => {
            let Some(core) = specializes.first() else {
                return (None, 0);
            };
            args.push(format!("core = {}", ty(core)));
            args.extend(list("features", &specializes[1..]));
            ("product", specializes.len())
        }
    };
    args.extend(flags.iter().map(|f| f.to_string()));
    let attr = if args.is_empty() {
        format!("#[sysml::{name}]")
    } else {
        format!("#[sysml::{name}({})]", args.join(", "))
    };
    (Some(attr), implied)
}

fn emit_rust_part_def(
    p: &PartDef,
    inline_states: &[(String, String)],
    form: &PartForm,
    features: &Features<'_>,
    global_defs: &GlobalDefs,
    out: &mut String,
) {
    let rname = form
        .rust_name
        .clone()
        .unwrap_or_else(|| to_pascal_ident(&p.name));
    emit_doc_comments(&p.doc, "    ", out);

    let mut part_flags: Vec<&str> = form.args.iter().map(String::as_str).collect();
    if p.is_abstract
        && !p.pl.as_ref().is_some_and(|m| {
            matches!(
                m.role,
                PlRole::Core | PlRole::Feature | PlRole::FeatureVariant
            )
        })
    {
        part_flags.push("abstract");
    }
    if p.is_individual {
        part_flags.push("individual");
    }
    // Product-line role: the attribute supplies the specializations its role implies.
    let (pl_attr, implied) = match &p.pl {
        Some(m) => rust_pl_attr(m, &p.specializes, &part_flags, global_defs),
        None => (None, 0),
    };
    if let Some(attr) = &pl_attr {
        let _ = writeln!(out, "    {attr}");
    } else if part_flags.is_empty() {
        let _ = writeln!(out, "    #[sysml::part]");
    } else {
        let _ = writeln!(out, "    #[sysml::part({})]", part_flags.join(", "));
    }
    emit_rust_tbd_attrs(&p.tbd, "    ", out);
    if rname != p.name {
        let _ = writeln!(out, "    #[sysml::name = \"{}\"]", escape_rust_str(&p.name));
    }
    if p.specializes.len() > implied {
        let specs = p
            .specializes
            .iter()
            .skip(implied)
            .map(|sp| rust_type_as(DefCategory::Part, sp, global_defs))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "    #[sysml::specializes({specs})]");
    }
    for line in &form.lines {
        let _ = writeln!(out, "    {line}");
    }
    for perf in &p.performs {
        if let (None, Some(path)) = (&perf.name, &perf.references) {
            let text = |s: &String| format!("\"{}\"", escape_rust_str(s));
            let mut args = vec![text(path)];
            args.extend(
                perf.redefines
                    .iter()
                    .map(|r| format!("redefines = {}", text(r))),
            );
            let _ = writeln!(out, "    #[sysml::perform({})]", args.join(", "));
        }
        if let (Some(pname), Some(atype)) = (&perf.name, &perf.action_type) {
            let rfield = to_snake_ident(pname);
            let ract = rust_type_as(DefCategory::Action, atype, global_defs);
            let _ = writeln!(
                out,
                "    #[sysml::perform({rfield}: {ract}, name = \"{}\")]",
                escape_rust_str(pname)
            );
        }
    }
    for sat in &p.satisfies {
        let req_ty = rust_type_as(DefCategory::Requirement, &sat.requirement, global_defs);
        let mut parts = vec![format!("req = {req_ty}")];
        if let Some(by) = &sat.by {
            parts.push(format!("by = \"{}\"", escape_rust_str(by)));
        }
        parts.extend(sat.asserted.then(|| "assert".to_string()));
        if !sat.bindings.is_empty() {
            let bindings: Vec<String> = sat
                .bindings
                .iter()
                .map(structure::requirement_binding)
                .collect();
            parts.push(format!("bind({})", bindings.join(", ")));
        }
        let _ = writeln!(out, "    #[sysml::satisfy({})]", parts.join(", "));
    }
    for v in &p.verifies {
        let req_ty = rust_type_as(DefCategory::Requirement, &v.requirement, global_defs);
        let by =
            v.by.iter()
                .map(|by| format!(", by = \"{}\"", escape_rust_str(by)));
        let _ = writeln!(
            out,
            "    #[sysml::verify(req = {req_ty}{})]",
            by.collect::<String>()
        );
    }
    for st in &p.exhibit_states {
        if let Some(sty) = &st.type_name {
            let rst = rust_type_as(DefCategory::State, sty, global_defs);
            let _ = writeln!(
                out,
                "    #[sysml::exhibit(name = \"{}\", state = {rst})]",
                escape_rust_str(&st.name)
            );
        } else if let Some((_, ty)) = inline_states.iter().find(|(n, _)| *n == st.name) {
            let _ = writeln!(
                out,
                "    #[sysml::exhibit(name = \"{}\", state = {ty}, inline)]",
                escape_rust_str(&st.name)
            );
        }
    }

    for c in &p.comments {
        if let Some(cname) = &c.name {
            let _ = writeln!(
                out,
                "    #[sysml::comment(name = \"{}\", body = \"{}\")]",
                escape_rust_str(cname),
                escape_rust_str(&c.body)
            );
        } else {
            let _ = writeln!(
                out,
                "    #[sysml::comment(\"{}\")]",
                escape_rust_str(&c.body)
            );
        }
    }
    for rf in &p.refinements {
        let _ = writeln!(
            out,
            "    #[sysml::refines(client = \"{}\", supplier = \"{}\")]",
            escape_rust_str(&rf.client),
            escape_rust_str(&rf.supplier)
        );
    }

    // Identify part fields emitted as `Vec<T>` (multiplicity) so `#[sysml::connect]` indexes `[0]`
    let mut vec_part_fields: BTreeSet<String> = BTreeSet::new();
    for sub in &p.parts {
        let is_many = sub
            .multiplicity
            .as_ref()
            .map(|m| m.upper == "*" || m.lower.is_some())
            .unwrap_or(false);
        if is_many && !sub.type_names.is_empty() {
            let base_field = sub
                .name
                .as_deref()
                .or_else(|| sub.redefines.first().map(|s| s.as_str()))
                .unwrap_or("part");
            vec_part_fields.insert(to_snake_ident(base_field));
        }
    }

    // A product feature / product reaches the core's (inherited) parts as `core.<path>`.
    let own_roots: BTreeSet<String> = p
        .parts
        .iter()
        .filter_map(|u| u.name.clone().or_else(|| u.redefines.first().cloned()))
        .chain(p.ports.iter().map(|pu| pu.name.clone()))
        .collect();
    let inherits_core = p.pl.as_ref().is_some_and(|m| {
        matches!(
            m.role,
            PlRole::Feature | PlRole::FeatureVariant | PlRole::Product
        )
    });
    let pl_root = |sysml: &str, rust: String| -> String {
        let root = sysml.split('.').next().unwrap_or("");
        if inherits_core && sysml.contains('.') && !own_roots.contains(root) {
            format!("core.{rust}")
        } else {
            rust
        }
    };
    // Emit `#[sysml::connect(...)]` for interface/connection usages with `from` & `to`
    for conn in &p.connections {
        if let (Some(from), Some(to)) = (&conn.from, &conn.to) {
            let end = |path: &str| {
                if inherits_core {
                    pl_root(
                        path,
                        sysml_chain_to_rust_chain_with_vecs(path, &vec_part_fields),
                    )
                } else {
                    features.end(p, path)
                }
            };
            let (from_rust, to_rust) = (end(from), end(to));
            let mut parts = Vec::new();
            if conn.kind == ConnectionKind::Interface {
                if let Some(ty) = &conn.type_name {
                    parts.push(format!(
                        "interface = {}",
                        rust_type_for_sysml(ty, global_defs)
                    ));
                } else {
                    parts.push("untyped = \"interface\"".to_string());
                }
            } else if let Some(ty) = &conn.type_name {
                parts.push(format!("connection = \"{}\"", escape_rust_str(ty)));
            }
            if let Some(cname) = &conn.name {
                parts.push(format!("name = \"{}\"", escape_rust_str(cname)));
            }
            parts.push(format!("from = {from_rust}"));
            parts.push(format!("to = {to_rust}"));
            parts.push(format!("from_sysml = \"{}\"", escape_rust_str(from)));
            parts.push(format!("to_sysml = \"{}\"", escape_rust_str(to)));
            if let Some(m) = conn.tbd.first() {
                parts.push(format!("tbd = \"{}\"", escape_rust_str(&m.reason)));
            }
            let _ = writeln!(out, "    #[sysml::connect({})]", parts.join(", "));
        }
    }

    let has_fields = !p.attributes.is_empty()
        || !p.parts.is_empty()
        || !p.ports.is_empty()
        || !p.items.is_empty()
        || !p.requirements.is_empty();

    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if !has_fields {
        let _ = writeln!(out, "    pub struct {rname};");
        out.push('\n');
        return;
    }

    let _ = writeln!(out, "    pub struct {rname} {{");
    let mut used = BTreeSet::new();
    for a in &p.attributes {
        let args = if features.hidden_redefinition(p, &a.redefines) {
            "sysml_only, "
        } else {
            ""
        };
        emit_attr_field_with(a, args, &features.enums, &mut used, out);
    }
    for (i, sub) in p.parts.iter().enumerate() {
        let body = form.bodies.get(&i);
        let base_field = sub
            .name
            .as_deref()
            .or_else(|| sub.redefines.first().map(|s| s.as_str()))
            .unwrap_or("part");
        let fname = unique_ident(&to_snake_ident(base_field), &mut used);
        let mut opts = Vec::new();
        if let Some(raw_name) = &sub.name {
            opts.push(format!("name = \"{}\"", escape_rust_str(raw_name)));
        } else {
            opts.push("anonymous".to_string());
        }
        if let Some(m) = &sub.multiplicity {
            opts.push(format!("mult = \"{}\"", m.render()));
        }
        if sub.is_ordered {
            opts.push("ordered".to_string());
        }
        if sub.is_individual {
            opts.push("individual".to_string());
        }
        if sub.is_ref {
            opts.push("ref".to_string());
            if sub.is_bare_ref {
                opts.push("bare_ref".to_string());
            }
        }
        // With a body these are on its struct.
        if body.is_none() {
            let quoted = |key: &str, s: &String| format!("{key} = \"{}\"", escape_rust_str(s));
            opts.extend(sub.subsets.iter().map(|s| quoted("subsets", s)));
            opts.extend(sub.redefines.iter().map(|r| quoted("redefines", r)));
            if features.hidden_redefinition(p, &sub.redefines) {
                opts.push("sysml_only".to_string());
            }
        }
        if let Some(def) = &sub.default_value {
            opts.push(format!("default = \"{}\"", escape_rust_str(def)));
            if sub.value_is_bound {
                opts.push("bound".to_string());
            }
        }
        let is_many = sub
            .multiplicity
            .as_ref()
            .map(|m| m.upper == "*" || m.lower.is_some())
            .unwrap_or(false);
        emit_doc_comments(&sub.doc, "        ", out);
        let rty = if let Some(body) = body {
            opts.push("body".to_string());
            if is_many {
                format!("Vec<{body}>")
            } else {
                body.clone()
            }
        } else if let Some(first_ty) = sub.type_names.first() {
            let mut base = rust_type_as(DefCategory::Part, first_ty, global_defs);
            if let Some(common) = features.variation_base(first_ty) {
                // A choice: the field has what all its variants share.
                opts.push(format!("variation = {base}"));
                base = rust_type_as(DefCategory::Part, common, global_defs);
            } else if sub.type_names.len() > 1 {
                opts.push(format!(
                    "ty = \"{}\"",
                    escape_rust_str(&sub.type_names.join(", "))
                ));
            } else if base != *first_ty {
                opts.push(format!("ty = \"{}\"", escape_rust_str(first_ty)));
            }
            if is_many {
                format!("Vec<{base}>")
            } else if base == rname {
                format!("Box<{base}>")
            } else {
                base
            }
        } else {
            opts.push("untyped".to_string());
            opts.push("ty = \"\"".to_string());
            if is_many {
                "Vec<()>".to_string()
            } else {
                "()".to_string()
            }
        };
        let _ = writeln!(out, "        #[sysml::part({})]", opts.join(", "));
        emit_rust_tbd_attrs(&sub.tbd, "        ", out);
        let _ = writeln!(out, "        pub {fname}: {rty},");
    }
    for port in &p.ports {
        let fname = unique_ident(&to_snake_ident(&port.name), &mut used);
        let mut popts = vec![format!("name = \"{}\"", escape_rust_str(&port.name))];
        let text = |key: &str, s: &String| format!("{key} = \"{}\"", escape_rust_str(s));
        popts.extend(port.redefines.iter().map(|r| text("redefines", r)));
        popts.extend(port.subsets.iter().map(|r| text("subsets", r)));
        popts.extend(port.multiplicity.iter().map(|m| text("mult", &m.render())));
        let rty = match features.port_type(p, port) {
            None => {
                popts.push("untyped".to_string());
                "()".to_string()
            }
            Some((ty, conjugated)) => {
                let base_ty = rust_type_for_sysml(&ty, global_defs);
                if conjugated {
                    format!("Conjugated<{base_ty}>")
                } else {
                    base_ty
                }
            }
        };
        emit_doc_comments(&port.doc, "        ", out);
        let _ = writeln!(out, "        #[sysml::port({})]", popts.join(", "));
        emit_rust_tbd_attrs(&port.tbd, "        ", out);
        let _ = writeln!(out, "        pub {fname}: {rty},");
    }
    for it in &p.items {
        let fname = unique_ident(&to_snake_ident(&it.name), &mut used);
        let mut iopts = vec![format!("name = \"{}\"", escape_rust_str(&it.name))];
        let rty = if it.type_name.trim().is_empty() {
            iopts.push("untyped".to_string());
            if it.multiplicity.is_some() {
                "Vec<()>".to_string()
            } else {
                "()".to_string()
            }
        } else {
            let base_ty = rust_type_for_sysml(&it.type_name, global_defs);
            if it.multiplicity.is_some() {
                format!("Vec<{base_ty}>")
            } else {
                base_ty
            }
        };
        for s in &it.subsets {
            iopts.push(format!("subsets = \"{}\"", escape_rust_str(s)));
        }
        emit_doc_comments(&it.doc, "        ", out);
        let _ = writeln!(out, "        #[sysml::item({})]", iopts.join(", "));
        let _ = writeln!(out, "        pub {fname}: {rty},");
    }
    for req in &p.requirements {
        let fname = unique_ident(&to_snake_ident(&req.name), &mut used);
        let mut opts = vec![format!("name = \"{}\"", escape_rust_str(&req.name))];
        if let Some(m) = &req.multiplicity {
            opts.push(format!("mult = \"{}\"", m.render()));
        }
        for s in &req.subsets {
            opts.push(format!("subsets = \"{}\"", escape_rust_str(s)));
        }
        let base_ty = req
            .type_name
            .as_deref()
            .map(|t| rust_type_as(DefCategory::Requirement, t, global_defs))
            .unwrap_or_else(|| "()".to_string());
        let rty = if req.multiplicity.is_some() {
            format!("Vec<{base_ty}>")
        } else {
            base_ty
        };
        emit_doc_comments(&req.doc, "        ", out);
        let _ = writeln!(
            out,
            "        #[sysml::requirement_ref({})]",
            opts.join(", ")
        );
        let _ = writeln!(out, "        pub {fname}: {rty},");
    }
    let _ = writeln!(out, "    }}");
    out.push('\n');
}

fn emit_rust_calc_def(c: &CalcDef, out: &mut String) {
    let rname = to_pascal_ident(&c.name);
    emit_doc_comments(&c.doc, "    ", out);
    let rate_of = c
        .rate_of
        .iter()
        .map(|f| format!(", rate_of = \"{}\"", escape_rust_str(f)));
    let _ = writeln!(
        out,
        "    #[sysml::calc(name = \"{}\"{})]",
        escape_rust_str(&c.name),
        rate_of.collect::<String>()
    );
    for loc in &c.locals {
        let _ = writeln!(
            out,
            "    #[sysml::local(name = \"{}\", expr = \"{}\")]",
            escape_rust_str(&loc.name),
            escape_rust_str(&loc.expr)
        );
    }
    let mut ret_opts = Vec::new();
    if !c.return_name.is_empty() {
        ret_opts.push(format!("name = \"{}\"", escape_rust_str(&c.return_name)));
    }
    if !c.return_type.is_empty() {
        ret_opts.push(format!("ty = \"{}\"", escape_rust_str(&c.return_type)));
    }
    if let Some(sub) = &c.return_subsets {
        ret_opts.push(format!("subsets = \"{}\"", escape_rust_str(sub)));
    }
    if !c.result_expr.is_empty() {
        ret_opts.push(format!("expr = \"{}\"", escape_rust_str(&c.result_expr)));
    }
    if !ret_opts.is_empty() {
        let _ = writeln!(out, "    #[sysml::return_expr({})]", ret_opts.join(", "));
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if c.params.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        let mut used = BTreeSet::new();
        for p in &c.params {
            let fname = unique_ident(&to_snake_ident(&p.name), &mut used);
            let mut opts = vec![format!("name = \"{}\"", escape_rust_str(&p.name))];
            if !p.type_name.is_empty() {
                opts.push(format!("ty = \"{}\"", escape_rust_str(&p.type_name)));
            }
            if let Some(sub) = &p.subsets {
                opts.push(format!("subsets = \"{}\"", escape_rust_str(sub)));
            }
            if let Some(mult) = &p.multiplicity {
                opts.push(format!("mult = \"{}\"", mult.render()));
            }
            let _ = writeln!(out, "        #[sysml::in_param({})]", opts.join(", "));
            let _ = writeln!(out, "        pub {fname}: f64,");
        }
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_analysis_params(params: &[AnalysisParam], out: &mut String) {
    let mut used = BTreeSet::new();
    for p in params {
        let fname = unique_ident(&to_snake_ident(&p.name), &mut used);
        let attr_name = match p.direction {
            Some(Direction::In) => "in_param",
            Some(Direction::Out) => "out_param",
            Some(Direction::InOut) => "inout_param",
            None => "attr",
        };
        let mut opts = vec![format!("name = \"{}\"", escape_rust_str(&p.name))];
        if let Some(ty) = &p.type_name {
            opts.push(format!("ty = \"{}\"", escape_rust_str(ty)));
        }
        for sub in &p.subsets {
            opts.push(format!("subsets = \"{}\"", escape_rust_str(sub)));
        }
        if let Some(mult) = &p.multiplicity {
            opts.push(format!("mult = \"{}\"", mult.render()));
        }
        if let Some(val) = &p.value {
            opts.push(format!("value = \"{}\"", escape_rust_str(val)));
        }
        if let Some(unit) = &p.unit {
            opts.push(format!("unit = \"{}\"", escape_rust_str(unit)));
            if !is_checked_si_unit(unit) {
                opts.push(format!("custom_unit = \"{LIFTED_CUSTOM_UNIT_REASON}\""));
            }
        }
        let _ = writeln!(out, "        #[sysml::{attr_name}({})]", opts.join(", "));
        let _ = writeln!(out, "        pub {fname}: f64,");
    }
}

fn emit_rust_analysis_def(a: &AnalysisDef, out: &mut String) {
    let rname = to_pascal_ident(&a.name);
    emit_doc_comments(&a.doc, "    ", out);
    let _ = writeln!(
        out,
        "    #[sysml::analysis(name = \"{}\")]",
        escape_rust_str(&a.name)
    );
    if let Some(subj) = &a.subject {
        let _ = writeln!(
            out,
            "    #[sysml::subject(name = \"{}\", ty = \"{}\")]",
            escape_rust_str(&subj.name),
            escape_rust_str(&subj.type_name)
        );
    }
    for c in &a.assert_constraints {
        let _ = writeln!(
            out,
            "    #[sysml::assert_constraint(\"{}\")]",
            escape_rust_str(c)
        );
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if a.params.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        emit_rust_analysis_params(&a.params, out);
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_analysis_usage(a: &AnalysisUsage, out: &mut String) {
    let rname = to_pascal_ident(&a.name);
    emit_doc_comments(&a.doc, "    ", out);
    if let Some(ty) = &a.type_name {
        let _ = writeln!(
            out,
            "    #[sysml::analysis(usage, name = \"{}\", ty = \"{}\")]",
            escape_rust_str(&a.name),
            escape_rust_str(ty)
        );
    } else {
        let _ = writeln!(
            out,
            "    #[sysml::analysis(usage, name = \"{}\")]",
            escape_rust_str(&a.name)
        );
    }
    if let Some(subj) = &a.subject {
        let _ = writeln!(
            out,
            "    #[sysml::subject(name = \"{}\", ty = \"{}\")]",
            escape_rust_str(&subj.name),
            escape_rust_str(&subj.type_name)
        );
    }
    for c in &a.assert_constraints {
        let _ = writeln!(
            out,
            "    #[sysml::assert_constraint(\"{}\")]",
            escape_rust_str(c)
        );
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if a.params.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};");
    } else {
        let _ = writeln!(out, "    pub struct {rname} {{");
        emit_rust_analysis_params(&a.params, out);
        let _ = writeln!(out, "    }}");
    }
    out.push('\n');
}

fn emit_rust_attr_field(
    a: &AttributeUsage,
    enums: &Enums<'_>,
    used: &mut BTreeSet<String>,
    out: &mut String,
) {
    emit_attr_field_with(a, "", enums, used, out);
}

/// The field of an attribute; `more` are further arguments of `#[sysml::attr(..)]`.
fn emit_attr_field_with(
    a: &AttributeUsage,
    more: &str,
    enums: &Enums<'_>,
    used: &mut BTreeSet<String>,
    out: &mut String,
) {
    let base_name = a
        .name
        .as_deref()
        .or_else(|| a.redefines.first().map(|s| s.as_str()))
        .or_else(|| a.subsets.first().map(|s| s.as_str()))
        .unwrap_or("attr");
    let fname = unique_ident(&to_snake_ident(base_name), used);
    let attr = attr_args(a).replacen("attr(", &format!("attr({more}"), 1);
    emit_doc_comments(&a.doc, "        ", out);
    emit_rust_tbd_attrs(&a.tbd, "        ", out);
    let ty = enums.attribute_type(a);
    let _ = writeln!(out, "        {attr}\n        pub {fname}: {ty},");
}

/// `#[sysml::attr(..)]` with all that is known of the attribute.
fn attr_args(a: &AttributeUsage) -> String {
    let mut opts = Vec::new();
    if a.is_keywordless {
        opts.push("keywordless".to_string());
    }
    if let Some(short) = &a.short_name {
        opts.push(format!("short_name = \"{}\"", escape_rust_str(short)));
    }
    if a.is_private {
        opts.push("private".to_string());
    }
    if a.is_nonunique {
        opts.push("nonunique".to_string());
    }
    if let Some(m) = &a.multiplicity {
        opts.push(format!("mult = \"{}\"", m.render()));
    }
    if let Some(n) = &a.name {
        opts.push(format!("name = \"{}\"", escape_rust_str(n)));
        if !a.redefines.is_empty() {
            opts.push("keep_name = \"true\"".to_string());
        }
    } else if !a.redefines.is_empty() {
        opts.push("anonymous".to_string());
    }
    if let Some(ty) = &a.type_name {
        opts.push(format!("ty = \"{}\"", escape_rust_str(ty)));
    }
    for sub in &a.subsets {
        opts.push(format!("subsets = \"{}\"", escape_rust_str(sub)));
    }
    for red in &a.redefines {
        opts.push(format!("redefines = \"{}\"", escape_rust_str(red)));
    }
    if let Some(val) = &a.value {
        match a.value_kind {
            ValueKind::Default => opts.push(format!("default = \"{}\"", escape_rust_str(val))),
            ValueKind::Initial => {
                opts.push("value_kind = \"initial\"".to_string());
                opts.push(format!("value = \"{}\"", escape_rust_str(val)));
            }
            ValueKind::DefaultInitial => {
                opts.push("value_kind = \"default_initial\"".to_string());
                opts.push(format!("value = \"{}\"", escape_rust_str(val)));
            }
            ValueKind::Bound => opts.push(format!("value = \"{}\"", escape_rust_str(val))),
        }
    }
    if a.is_evidence {
        opts.push("evidence".to_string());
    }
    if let Some(role) = a.budget_role {
        opts.push(format!("budget = \"{}\"", role.as_str()));
    }
    if a.budget_aggregate {
        opts.push("budget_aggregate".to_string());
    }
    let mark = |k: TbdKind| a.tbd.iter().find(|m| m.kind == k);
    if let Some(unit) = &a.unit {
        opts.push(format!("unit = \"{}\"", escape_rust_str(unit)));
        if !is_checked_si_unit(unit) {
            let reason = mark(TbdKind::CustomUnit)
                .map(|m| m.reason.as_str())
                .unwrap_or(LIFTED_CUSTOM_UNIT_REASON);
            opts.push(format!("custom_unit = \"{}\"", escape_rust_str(reason)));
        }
    } else if let Some(m) = mark(TbdKind::Unit) {
        opts.push(format!("tbd_unit = \"{}\"", escape_rust_str(&m.reason)));
    } else if lifted_attr_needs_dimensionless(a) {
        // SysML `Real` / `Integer` values without a unit are pure numbers.
        opts.push("dimensionless".to_string());
    }
    if let Some(m) = mark(TbdKind::Value) {
        opts.push(format!("tbd_value = \"{}\"", escape_rust_str(&m.reason)));
    }
    if let Some(m) = a.tbd.iter().find(|m| m.kind != TbdKind::Element) {
        if let Some(o) = &m.owner {
            opts.push(format!("tbd_owner = \"{}\"", escape_rust_str(o)));
        }
        opts.push(format!("tbd_resolve_by = \"{}\"", m.resolve_by.as_str()));
    }
    if opts.is_empty() {
        "#[sysml::attr]".to_string()
    } else {
        format!("#[sysml::attr({})]", opts.join(", "))
    }
}

fn sysml_chain_to_rust_chain_with_vecs(chain: &str, vec_fields: &BTreeSet<String>) -> String {
    let mut segs: Vec<String> = chain.split('.').map(to_snake_ident).collect();
    if segs.len() >= 2 && vec_fields.contains(&segs[0]) {
        segs[0] = format!("{}[0]", segs[0]);
    }
    segs.join(".")
}

fn unique_ident(base: &str, used: &mut BTreeSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut i = 2usize;
    loop {
        let cand = format!("{base}_{i}");
        if used.insert(cand.clone()) {
            return cand;
        }
        i += 1;
    }
}

/// `#[sysml::tbd(reason = "...", owner = "...", resolve_by = "...")]` for each element TBD.
pub(crate) fn emit_rust_tbd_attrs(marks: &[TbdMark], indent: &str, out: &mut String) {
    for m in marks.iter().filter(|m| m.kind == TbdKind::Element) {
        let mut args = vec![format!("reason = \"{}\"", escape_rust_str(&m.reason))];
        if let Some(o) = &m.owner {
            args.push(format!("owner = \"{}\"", escape_rust_str(o)));
        }
        args.push(format!("resolve_by = \"{}\"", m.resolve_by.as_str()));
        let _ = writeln!(out, "{indent}#[sysml::tbd({})]", args.join(", "));
    }
}

/// Reason recorded on lifted attributes whose unit is outside the checked SI table.
const LIFTED_CUSTOM_UNIT_REASON: &str = "unit defined in source corpus";

/// A lifted numeric attribute without a unit (and without a SysML type or ISQ subsetting that
/// carries one) must say `dimensionless` to satisfy the DSL's unit-declaration rule.
fn lifted_attr_needs_dimensionless(a: &AttributeUsage) -> bool {
    if a.subsets.iter().any(|s| s.contains("ISQ::")) {
        return false;
    }
    match a.type_name.as_deref() {
        None => true,
        Some(t) => matches!(
            t.rsplit("::").next().unwrap_or(t),
            "Real" | "Integer" | "Natural" | "Rational" | "Number" | "Positive" | "NumericalValue"
        ),
    }
}

/// `true` if `unit` is accepted by the DSL's closed, OMG-resolvable SI unit table. Otherwise the
/// lifted attribute is marked `custom_unit` (a unit defined by the source model or another
/// library, e.g. `'%'`, `kN`, `SI::kg`), which opts out of the compile-time unit/dimension checks.
fn is_checked_si_unit(unit: &str) -> bool {
    matches!(
        sysml_core::units::check_unit(unit),
        sysml_core::units::UnitCheck::Ok(_)
    )
}
