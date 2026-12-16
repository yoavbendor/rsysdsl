//! 1:1 Deterministic IR -> OMG SysML v2 textual notation emitter.

use std::fmt::Write;
use sysml_ir::*;

/// SysML v2 reserved keywords that must be single-quoted if used as an identifier.
const SYSML_KEYWORDS: &[&str] = &[
    "about",
    "abstract",
    "accept",
    "action",
    "actor",
    "after",
    "alias",
    "all",
    "allocate",
    "allocation",
    "analysis",
    "and",
    "as",
    "assert",
    "assign",
    "assume",
    "at",
    "attribute",
    "bind",
    "binding",
    "by",
    "calc",
    "case",
    "comment",
    "concern",
    "connect",
    "connection",
    "constraint",
    "decide",
    "def",
    "default",
    "defined",
    "dependency",
    "derived",
    "do",
    "doc",
    "else",
    "end",
    "entry",
    "enum",
    "event",
    "exhibit",
    "exit",
    "expose",
    "false",
    "filter",
    "first",
    "flow",
    "for",
    "fork",
    "frame",
    "from",
    "hastype",
    "if",
    "implies",
    "import",
    "in",
    "include",
    "individual",
    "inout",
    "interface",
    "istype",
    "item",
    "join",
    "language",
    "library",
    "locale",
    "loop",
    "merge",
    "message",
    "meta",
    "metadata",
    "nonunique",
    "not",
    "null",
    "objective",
    "occurrence",
    "of",
    "or",
    "ordered",
    "out",
    "package",
    "parallel",
    "part",
    "perform",
    "port",
    "private",
    "protected",
    "public",
    "redefines",
    "ref",
    "references",
    "render",
    "rendering",
    "rep",
    "require",
    "requirement",
    "return",
    "satisfy",
    "send",
    "snapshot",
    "specializes",
    "stakeholder",
    "standard",
    "state",
    "subject",
    "subsets",
    "succession",
    "terminate",
    "then",
    "timeslice",
    "to",
    "transition",
    "true",
    "until",
    "use",
    "variant",
    "variation",
    "verification",
    "verify",
    "via",
    "view",
    "viewpoint",
    "when",
    "while",
    "xor",
];

/// Escape a single SysML v2 identifier using OMG KerML restricted-name rules
/// when it is not a plain identifier or collides with a reserved keyword.
pub fn escape_sysml_name(name: &str) -> String {
    if name.starts_with('\'') && name.ends_with('\'') && name.len() >= 2 {
        return name.to_string();
    }
    let is_basic = !name.is_empty()
        && name
            .chars()
            .next()
            .map(|c| c.is_ascii_alphabetic() || c == '_')
            .unwrap_or(false)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !SYSML_KEYWORDS.contains(&name);
    if is_basic {
        name.to_string()
    } else {
        let mut out = String::with_capacity(name.len() + 2);
        out.push('\'');
        for c in name.chars() {
            match c {
                '\'' => out.push_str("\\'"),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    }
}

/// Format a qualified name or dot-separated feature chain, escaping individual segments as needed.
fn format_ref(s: &str) -> String {
    if s.contains('.') {
        s.split('.')
            .map(format_qualified)
            .collect::<Vec<_>>()
            .join(".")
    } else {
        format_qualified(s)
    }
}

fn format_qualified(s: &str) -> String {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("$::") {
        format!("$::{}", format_qualified(rest))
    } else {
        trimmed
            .split("::")
            .map(|seg| escape_sysml_name(seg.trim()))
            .collect::<Vec<_>>()
            .join("::")
    }
}

/// The value in front of a `[unit]` suffix. The suffix binds tighter than any operator, so
/// `a / b [s]` reads as `a / (b [s])`: a compound expression is wrapped, `(a / b) [s]`.
/// A number or a single (dotted) name is written as is.
fn unit_operand(val: &str) -> std::borrow::Cow<'_, str> {
    let v = val.trim();
    let simple = v.parse::<f64>().is_ok()
        || v.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '\''))
        || is_one_group(v);
    if simple {
        std::borrow::Cow::Borrowed(val)
    } else {
        std::borrow::Cow::Owned(format!("({v})"))
    }
}

/// `(...)` whose opening parenthesis closes at the end (not `(a) + (b)`).
fn is_one_group(v: &str) -> bool {
    if !(v.starts_with('(') && v.ends_with(')')) {
        return false;
    }
    let mut depth = 0i32;
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 < v.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// Format a SysML v2 unit bracket expression, e.g. `kg` -> `[kg]`, `m/s` -> `[m/s]`,
/// `m^3/s` -> `[m^3/s]`, `J/(kg*K)` -> `[J/(kg*K)]`, `°C` -> `['°C']`, `W/°C` -> `[W/'°C']`.
///
/// Composite units are emitted as unquoted KerML operator expressions over the OMG `SI::*`
/// unit atoms (`*`, `/`, `^`, parentheses), so each atom resolves against the standard library;
/// only atoms that are not plain identifiers (e.g. `°C`, `Ω`) are quoted individually.
fn format_unit(unit: &str) -> String {
    let u = unit.trim();
    if u.starts_with('\'') && u.ends_with('\'') {
        return format!("[{u}]");
    }
    if u.contains("::") {
        return format!("[{}]", format_qualified(u));
    }
    let is_delim = |c: char| matches!(c, '/' | '*' | '^' | '(' | ')');
    let is_operator_expr = u.chars().any(is_delim)
        && u
            .split(is_delim)
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .all(|a| {
                a.chars().all(|c| c.is_ascii_digit() || c == '-')
                    || a.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '\'')
            });
    if sysml_core::units::parse_unit(u).is_none() && !is_operator_expr {
        // Model-defined / foreign unit name (e.g. `pound-force per square inch (psi)`):
        // emit it as one (quoted if needed) name reference. Operator expressions over unit
        // atoms the core table does not know (e.g. `bit/s`, `B/s`) are emitted atom-wise below.
        return format!("[{}]", escape_sysml_name(u));
    }
    let mut out = String::with_capacity(u.len() + 4);
    out.push('[');
    let mut atom = String::new();
    let flush = |atom: &mut String, out: &mut String| {
        if atom.is_empty() {
            return;
        }
        if atom.chars().all(|c| c.is_ascii_digit() || c == '-') {
            out.push_str(atom);
        } else {
            out.push_str(&escape_sysml_name(atom));
        }
        atom.clear();
    };
    for c in u.chars() {
        if c == ' ' {
            continue;
        }
        if is_delim(c) {
            flush(&mut atom, &mut out);
            out.push(c);
        } else {
            atom.push(c);
        }
    }
    flush(&mut atom, &mut out);
    out.push(']');
    out
}

fn sanitize_doc(doc: &str) -> String {
    doc.replace("*/", "* /")
}

/// Emit a complete `Model` (one or more packages) into deterministic OMG SysML v2 text.
///
/// Requirement references in `satisfy` / `verify` that point into another package the owning
/// package does not import are emitted fully qualified (`satisfy OtherPkg::Req;`), so a
/// cross-package `#[sysml::satisfy]` resolves without a manual `#[sysml::import]`.
/// Packages using unqualified `ScalarValues` types (`Real`, `Integer`, `Boolean`, `String`)
/// get `private import ScalarValues::*;` automatically, and undefined `custom_unit` symbols
/// are declared in an auto-included `library package CustomUnitMetadata`.
pub fn emit_model(model: &Model) -> String {
    emit_model_with(model, true)
}

/// [`emit_model`]; `auto_budget_pkg = false` leaves the `SysmlStdBudget` metadata package out
/// even when attributes carry budget roles (used for the model half of an `--omit-std` split,
/// whose std half carries the package).
pub(crate) fn emit_model_with(model: &Model, auto_budget_pkg: bool) -> String {
    let model = prepare_model(model, auto_budget_pkg);
    let mut out = String::new();
    for (i, pkg) in model.packages.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        emit_package_into(pkg, 0, &mut out);
    }
    if auto_budget_pkg && needs_units_package(&model, &out) {
        out.push('\n');
        emit_package_into(&units_metadata_package(), 0, &mut out);
    }
    out
}

/// `true` when `text` uses the `Unit` metadata and `model` does not define its package.
pub(crate) fn needs_units_package(model: &Model, text: &str) -> bool {
    text.contains(&units_marker())
        && !model
            .packages
            .iter()
            .any(|p| p.name == sysml_ir::UNITS_METADATA_PACKAGE)
}

fn units_marker() -> String {
    format!("@{}::{}", sysml_ir::UNITS_METADATA_PACKAGE, sysml_ir::UNIT_DEF)
}

/// `library package SysmlStdUnits` defining the `Unit` metadata that carries the unit of an
/// attribute with no value. [`emit_model`] appends it whenever the emitted text uses it.
pub fn units_metadata_package() -> Package {
    Package {
        name: sysml_ir::UNITS_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "The unit of an attribute that has no value yet: a value is written `= 2.0 [kg]`, an attribute still to be designed carries `@SysmlStdUnits::Unit { symbol = \"kg\"; }`."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: sysml_ir::UNIT_DEF.to_string(),
            doc: Some("symbol: the unit as rsysdsl writes it in a `[unit]` suffix (kg, m/s, J/(kg*K)).".to_string()),
            attributes: vec![AttributeUsage {
                name: Some("symbol".to_string()),
                type_name: Some("String".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        })],
    }
}

/// Each top-level package of the model as its own `.sysml` text, after the same preparation
/// [`emit_model`] does (qualified requirement references, auto-included metadata libraries):
/// `(package name, text)` in model order (`emit --split`).
pub fn emit_packages_separately(model: &Model) -> Vec<(String, String)> {
    let model = prepare_model(model, true);
    let mut out: Vec<(String, String)> = model
        .packages
        .iter()
        .map(|p| (p.name.clone(), emit_package(p)))
        .collect();
    let marker = units_marker();
    if out.iter().any(|(_, t)| t.contains(&marker))
        && !model.packages.iter().any(|p| p.name == sysml_ir::UNITS_METADATA_PACKAGE)
    {
        let pkg = units_metadata_package();
        out.push((pkg.name.clone(), emit_package(&pkg)));
    }
    out
}

fn prepare_model(model: &Model, auto_budget_pkg: bool) -> Model {
    let mut model = crate::resolve::qualify_requirement_refs(model);
    if auto_budget_pkg
        && model_has_budget_roles(&model)
        && !model
            .packages
            .iter()
            .any(|p| p.name == BUDGET_METADATA_PACKAGE)
    {
        model.packages.push(budget_metadata_package());
    }
    if auto_budget_pkg
        && model_has_pl_roles(&model)
        && !model
            .packages
            .iter()
            .any(|p| p.name == sysml_ir::PRODUCT_LINE_PACKAGE)
    {
        model.packages.push(sysml_ir::product_line_metadata_package());
    }
    crate::resolve::ensure_scalar_values_import(&mut model);
    let custom_units = crate::resolve::resolve_custom_units(&mut model);
    if !custom_units.is_empty()
        && !model
            .packages
            .iter()
            .any(|p| p.name == CUSTOM_UNIT_METADATA_PACKAGE)
    {
        model
            .packages
            .push(custom_unit_metadata_package(&custom_units));
    }
    // TBD markers reference `TbdMetadata::TBD`: include its definition so authors cannot forget it.
    if crate::tbd::model_has_tbd(&model)
        && !model
            .packages
            .iter()
            .any(|p| p.name == TBD_METADATA_PACKAGE)
    {
        model.packages.push(tbd_metadata_package());
    }
    model
}

/// Emit a single `Package` into deterministic OMG SysML v2 text.
pub fn emit_package(pkg: &Package) -> String {
    let mut out = String::new();
    emit_package_into(pkg, 0, &mut out);
    out
}

fn indent(level: usize) -> String {
    "    ".repeat(level)
}

fn emit_doc(doc: &Option<String>, level: usize, out: &mut String) {
    if let Some(d) = doc {
        let ind = indent(level);
        let clean = sanitize_doc(d.trim());
        if clean.contains('\n') {
            let _ = writeln!(out, "{ind}doc /*");
            for line in clean.lines() {
                let _ = writeln!(out, "{ind}    {}", line.trim());
            }
            let _ = writeln!(out, "{ind}*/");
        } else {
            let _ = writeln!(out, "{ind}doc /* {clean} */");
        }
    }
}

fn emit_comment(c: &Comment, level: usize, out: &mut String) {
    let ind = indent(level);
    let clean = sanitize_doc(c.body.trim());
    match &c.name {
        Some(name) => {
            let _ = writeln!(
                out,
                "{ind}comment {} /* {clean} */",
                escape_sysml_name(name)
            );
        }
        None => {
            let _ = writeln!(out, "{ind}comment /* {clean} */");
        }
    }
}

fn emit_package_into(pkg: &Package, level: usize, out: &mut String) {
    let ind = indent(level);
    let lib_prefix = if pkg.is_library { "library " } else { "" };
    let _ = writeln!(
        out,
        "{ind}{lib_prefix}package {} {{",
        escape_sysml_name(&pkg.name)
    );
    emit_doc(&pkg.doc, level + 1, out);
    for c in &pkg.comments {
        emit_comment(c, level + 1, out);
    }

    if !pkg.imports.is_empty() {
        for imp in &pkg.imports {
            let vis = match imp.visibility {
                Visibility::Public => "public ",
                Visibility::Private => "private ",
                Visibility::Protected => "protected ",
            };
            let suffix = match imp.wildcard {
                ImportWildcard::None => "",
                ImportWildcard::Star => "::*",
                ImportWildcard::RecursiveStar => "::**",
            };
            let _ = writeln!(
                out,
                "{}{vis}import {}{suffix};",
                indent(level + 1),
                format_qualified(&imp.target)
            );
        }
        if !pkg.members.is_empty() {
            out.push('\n');
        }
    }

    let req_usages: std::collections::BTreeSet<&str> = pkg
        .members
        .iter()
        .filter_map(|m| match m {
            PackageMember::RequirementUsage(r) => Some(r.name.as_str()),
            _ => None,
        })
        .collect();

    for (i, member) in pkg.members.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        emit_member(member, &req_usages, level + 1, out);
    }

    let _ = writeln!(out, "{ind}}}");
}

fn emit_member(
    member: &PackageMember,
    req_usages: &std::collections::BTreeSet<&str>,
    level: usize,
    out: &mut String,
) {
    match member {
        PackageMember::Package(p) => emit_package_into(p, level, out),
        PackageMember::PartDef(p) => emit_part_def(p, level, out),
        PackageMember::PartUsage(p) => emit_part_usage(p, level, out),
        PackageMember::PortDef(p) => emit_port_def(p, level, out),
        PackageMember::InterfaceDef(i) => emit_interface_def(i, level, out),
        PackageMember::ConnectionDef(c) => emit_connection_def(c, level, out),
        PackageMember::ItemDef(i) => emit_item_def(i, level, out),
        PackageMember::EnumDef(e) => emit_enum_def(e, level, out),
        PackageMember::AttributeDef(a) => emit_attribute_def(a, level, out),
        PackageMember::AttributeUsage(a) => emit_attribute_usage(a, level, out),
        PackageMember::ActionDef(a) => emit_action_def(a, level, out),
        PackageMember::StateDef(s) => emit_state_def(s, level, out),
        PackageMember::RequirementDef(r) => emit_requirement_def(r, level, out),
        PackageMember::RequirementUsage(r) => emit_requirement_usage(r, level, out),
        PackageMember::VerificationDef(v) => emit_verification_def(v, req_usages, level, out),
        PackageMember::CalcDef(c) => emit_calc(c, true, level, out),
        PackageMember::CalcUsage(c) => emit_calc(c, false, level, out),
        PackageMember::AnalysisDef(a) => emit_analysis_def(a, level, out),
        PackageMember::AnalysisUsage(a) => emit_analysis_usage(a, level, out),
        PackageMember::ViewUsage(v) => emit_view_usage(v, level, out),
        PackageMember::MetadataDef(m) => emit_metadata_def(m, level, out),
        PackageMember::Satisfy(s) => emit_satisfy(s, level, out),
        PackageMember::FlowDef(f) => emit_flow_def(f, level, out),
        PackageMember::FlowUsage(f) => emit_flow_usage(f, level, out),
        PackageMember::Allocation(a) => emit_allocation(a, level, out),
    }
}

fn emit_specializes(specs: &[String], out: &mut String) {
    if !specs.is_empty() {
        let joined = specs
            .iter()
            .map(|s| format_qualified(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
}

fn emit_attribute_def(a: &AttributeDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if a.is_abstract { "abstract " } else { "" };
    let _ = write!(
        out,
        "{ind}{abs}attribute def {}",
        escape_sysml_name(&a.name)
    );
    emit_specializes(&a.specializes, out);
    if a.doc.is_some() || !a.attributes.is_empty() {
        let _ = writeln!(out, " {{");
        emit_doc(&a.doc, level + 1, out);
        for sub in &a.attributes {
            emit_attribute_usage(sub, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    } else {
        let _ = writeln!(out, ";");
    }
}

fn emit_attribute_usage(a: &AttributeUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let priv_kw = if a.is_private { "private " } else { "" };
    let mut need_space = false;
    if a.is_keywordless {
        let _ = write!(out, "{ind}{priv_kw}");
    } else {
        let _ = write!(out, "{ind}{priv_kw}attribute");
        need_space = true;
    }
    if let Some(short) = &a.short_name {
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, "<{}>", escape_sysml_name(short));
        need_space = true;
    }
    if let Some(name) = &a.name {
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, "{}", escape_sysml_name(name));
        need_space = true;
    }
    if let Some(ty) = &a.type_name {
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, ": {}", format_qualified(ty));
        need_space = true;
    }
    if let Some(mult) = &a.multiplicity {
        if need_space && a.type_name.is_none() {
            out.push(' ');
        }
        let _ = write!(out, "{}", mult.render());
        need_space = true;
    }
    if a.is_nonunique {
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, "nonunique");
        need_space = true;
    }
    if !a.subsets.is_empty() {
        let joined = a
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, ":> {joined}");
        need_space = true;
    }
    if !a.redefines.is_empty() {
        let joined = a
            .redefines
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        if need_space {
            out.push(' ');
        }
        let _ = write!(out, ":>> {joined}");
    }
    if let Some(val) = &a.value {
        let op = match a.value_kind {
            ValueKind::Bound => " = ",
            ValueKind::Initial => " := ",
            ValueKind::Default => " default ",
            ValueKind::DefaultInitial => " default := ",
        };
        match &a.unit {
            Some(unit) => {
                let _ = write!(out, "{op}{} {}", unit_operand(val), format_unit(unit));
            }
            None => {
                let _ = write!(out, "{op}{val}");
            }
        }
    }
    let doc = if a.is_evidence {
        let base = "measured value supplied by a verification case; any model value is a placeholder, not evidence";
        Some(match &a.doc {
            Some(d) => format!("{} {}", sysml_ir::EVIDENCE_DOC_TAG, d.trim()),
            None => format!("{} {base}", sysml_ir::EVIDENCE_DOC_TAG),
        })
    } else {
        a.doc.clone()
    };
    // No value means no `[unit]` suffix: the unit travels as metadata instead.
    let unit_only = a.value.is_none().then_some(a.unit.as_deref()).flatten();
    if doc.is_some()
        || !a.nested_attributes.is_empty()
        || !a.tbd.is_empty()
        || a.budget_role.is_some()
        || a.budget_aggregate
        || unit_only.is_some()
    {
        let _ = writeln!(out, " {{");
        emit_doc(&doc, level + 1, out);
        emit_tbd(&a.tbd, level + 1, out);
        if let Some(unit) = unit_only {
            let _ = writeln!(
                out,
                "{}@{}::{} {{ symbol = \"{}\"; }}",
                indent(level + 1),
                sysml_ir::UNITS_METADATA_PACKAGE,
                sysml_ir::UNIT_DEF,
                tbd_str(unit)
            );
        }
        if let Some(role) = a.budget_role {
            let _ = writeln!(
                out,
                "{}@{}::{} {{ role = \"{}\";{} }}",
                indent(level + 1),
                BUDGET_METADATA_PACKAGE,
                BUDGET_ROLE_DEF,
                role.as_str(),
                if a.budget_aggregate {
                    " aggregate = true;"
                } else {
                    ""
                }
            );
        }
        for sub in &a.nested_attributes {
            emit_attribute_usage(sub, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    } else {
        let _ = writeln!(out, ";");
    }
}

fn emit_item_def(item: &ItemDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if item.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}item def {}", escape_sysml_name(&item.name));
    emit_specializes(&item.specializes, out);
    if item.doc.is_none() && item.attributes.is_empty() && item.tbd.is_empty() {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&item.doc, level + 1, out);
        emit_tbd(&item.tbd, level + 1, out);
        for a in &item.attributes {
            emit_attribute_usage(a, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_enum_def(e: &EnumDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = writeln!(out, "{ind}enum def {} {{", escape_sysml_name(&e.name));
    emit_doc(&e.doc, level + 1, out);
    for v in &e.variants {
        let _ = writeln!(out, "{}enum {};", indent(level + 1), escape_sysml_name(v));
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_directed_item(it: &DirectedItem, level: usize, out: &mut String) {
    let ind = indent(level);
    let dir = match it.direction {
        Some(Direction::In) => "in ",
        Some(Direction::Out) => "out ",
        Some(Direction::InOut) => "inout ",
        None => "",
    };
    let mult = it
        .multiplicity
        .as_ref()
        .map(|m| m.render())
        .unwrap_or_default();
    let same_name_redef = it.redefines.len() == 1 && it.redefines[0] == it.name;
    if same_name_redef {
        // `out item :>> reading : NarrowerReading;` (redefines the inherited `reading`).
        let _ = write!(
            out,
            "{ind}{dir}item :>> {}{mult}",
            escape_sysml_name(&it.name),
        );
    } else {
        let _ = write!(out, "{ind}{dir}item {}{mult}", escape_sysml_name(&it.name),);
    }
    if !it.type_name.is_empty() {
        let _ = write!(out, " : {}", format_qualified(&it.type_name));
    }
    if !same_name_redef && !it.redefines.is_empty() {
        let joined = it
            .redefines
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :>> {joined}");
    }
    if !it.subsets.is_empty() {
        let joined = it
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
    if it.doc.is_some() {
        let _ = writeln!(out, " {{");
        emit_doc(&it.doc, level + 1, out);
        let _ = writeln!(out, "{ind}}}");
    } else {
        let _ = writeln!(out, ";");
    }
}

fn emit_port_def(p: &PortDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if p.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}port def {}", escape_sysml_name(&p.name));
    emit_specializes(&p.specializes, out);
    if p.doc.is_none() && p.items.is_empty() && p.attributes.is_empty() && p.tbd.is_empty() {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&p.doc, level + 1, out);
        emit_tbd(&p.tbd, level + 1, out);
        for it in &p.items {
            emit_directed_item(it, level + 1, out);
        }
        for a in &p.attributes {
            emit_attribute_usage(a, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_port_usage(p: &PortUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let conj = if p.conjugated { "~" } else { "" };
    let mult = p
        .multiplicity
        .as_ref()
        .map(|m| m.render())
        .unwrap_or_default();
    if !p.redefines.is_empty() {
        let joined = p
            .redefines
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        if p.redefines.len() == 1 && p.redefines[0] == p.name {
            let _ = write!(out, "{ind}port{mult} :>> {joined}");
        } else if p.type_name.is_empty() {
            let _ = write!(
                out,
                "{ind}port {}{mult} :>> {joined}",
                escape_sysml_name(&p.name),
            );
        } else {
            let _ = write!(
                out,
                "{ind}port {}{mult} : {conj}{} :>> {joined}",
                escape_sysml_name(&p.name),
                format_qualified(&p.type_name)
            );
        }
    } else if p.type_name.is_empty() {
        let _ = write!(out, "{ind}port {}{mult}", escape_sysml_name(&p.name));
    } else {
        let _ = write!(
            out,
            "{ind}port {}{mult} : {conj}{}",
            escape_sysml_name(&p.name),
            format_qualified(&p.type_name)
        );
    }
    if !p.subsets.is_empty() {
        let joined = p
            .subsets
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
    emit_attr_body(&p.doc, &p.tbd, &p.attributes, level, out);
}

fn emit_interface_def(i: &InterfaceDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if i.is_abstract { "abstract " } else { "" };
    let _ = write!(
        out,
        "{ind}{abs}interface def {}",
        escape_sysml_name(&i.name)
    );
    emit_specializes(&i.specializes, out);
    if i.doc.is_none() && i.attributes.is_empty() && i.ends.is_empty() && i.tbd.is_empty() {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&i.doc, level + 1, out);
    emit_tbd(&i.tbd, level + 1, out);
    for a in &i.attributes {
        emit_attribute_usage(a, level + 1, out);
    }
    for end in &i.ends {
        let conj = if end.conjugated { "~" } else { "" };
        let mult = end
            .multiplicity
            .as_ref()
            .map(|m| m.render())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{}end {}{mult} : {conj}{};",
            indent(level + 1),
            escape_sysml_name(&end.name),
            format_qualified(&end.type_name)
        );
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_connection_def(c: &ConnectionDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if c.is_abstract { "abstract " } else { "" };
    let _ = write!(
        out,
        "{ind}{abs}connection def {}",
        escape_sysml_name(&c.name)
    );
    emit_specializes(&c.specializes, out);
    if c.doc.is_none() && c.ends.is_empty() {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&c.doc, level + 1, out);
        for end in &c.ends {
            let ref_kw = if end.is_ref { "ref " } else { "" };
            let mult = end
                .multiplicity
                .as_ref()
                .map(|m| m.render())
                .unwrap_or_default();
            let _ = write!(
                out,
                "{}{ref_kw}{} {}{mult} : {}",
                indent(level + 1),
                end.kind_keyword,
                escape_sysml_name(&end.name),
                format_qualified(&end.type_name)
            );
            emit_specializes(&end.subsets, out);
            let _ = writeln!(out, ";");
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_connection_usage(c: &ConnectionUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if c.is_abstract { "abstract " } else { "" };
    let kw = match c.kind {
        ConnectionKind::Connection => "connection",
        ConnectionKind::Interface => "interface",
    };
    let _ = write!(out, "{ind}{abs}{kw}");
    if let Some(name) = &c.name {
        let _ = write!(out, " {}", escape_sysml_name(name));
    }
    if let Some(mult) = &c.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if let Some(ty) = &c.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    if !c.subsets.is_empty() {
        let joined = c
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
    if let (Some(from), Some(to)) = (&c.from, &c.to) {
        let _ = write!(out, " connect {} to {}", format_ref(from), format_ref(to));
    }
    emit_attr_body(&c.doc, &c.tbd, &c.attributes, level, out);
}

fn emit_perform_action(p: &PerformAction, level: usize, out: &mut String) {
    let ind = indent(level);
    if let Some(ref_target) = &p.references {
        let _ = write!(out, "{ind}perform {}", format_ref(ref_target));
        if !p.redefines.is_empty() {
            let joined = p
                .redefines
                .iter()
                .map(|r| format_ref(r))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(out, " :>> {joined}");
        }
        let _ = writeln!(out, ";");
    } else {
        let _ = write!(out, "{ind}perform action");
        if let Some(name) = &p.name {
            let _ = write!(out, " {}", escape_sysml_name(name));
        }
        if let Some(ty) = &p.action_type {
            let _ = write!(out, " : {}", format_qualified(ty));
        }
        let _ = writeln!(out, ";");
    }
}

fn emit_part_usage(p: &PartUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let ind_kw = if p.is_individual { "individual " } else { "" };
    if p.is_ref && p.is_bare_ref {
        let _ = write!(out, "{ind}{ind_kw}ref");
    } else {
        let ref_kw = if p.is_ref { "ref " } else { "" };
        let _ = write!(out, "{ind}{ind_kw}{ref_kw}part");
    }
    if let Some(name) = &p.name {
        let _ = write!(out, " {}", escape_sysml_name(name));
    }
    if let Some(mult) = &p.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if p.is_ordered {
        let _ = write!(out, " ordered");
    }
    if !p.type_names.is_empty() {
        let joined = p
            .type_names
            .iter()
            .map(|t| format_qualified(t))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " : {joined}");
    }
    if !p.subsets.is_empty() {
        let joined = p
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
    if !p.redefines.is_empty() {
        let joined = p
            .redefines
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :>> {joined}");
    }
    if let Some(def) = &p.default_value {
        if p.value_is_bound {
            let _ = write!(out, " = {def}");
        } else {
            let _ = write!(out, " default {def}");
        }
    }
    let has_body = p.doc.is_some()
        || !p.allocations.is_empty()
        || !p.satisfies.is_empty()
        || !p.attributes.is_empty()
        || !p.nested_parts.is_empty()
        || !p.ports.is_empty()
        || !p.items.is_empty()
        || !p.performs.is_empty()
        || !p.connections.is_empty()
        || !p.requirements.is_empty()
        || !p.portions.is_empty()
        || !p.tbd.is_empty()
        || !p.flows.is_empty()
        || !p.bindings.is_empty()
        || !p.comments.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&p.doc, level + 1, out);
        for c in &p.comments {
            emit_comment(c, level + 1, out);
        }
        emit_tbd(&p.tbd, level + 1, out);
        for a in &p.attributes {
            emit_attribute_usage(a, level + 1, out);
        }
        for sub in &p.nested_parts {
            emit_part_usage(sub, level + 1, out);
        }
        for port in &p.ports {
            emit_port_usage(port, level + 1, out);
        }
        for it in &p.items {
            emit_directed_item(it, level + 1, out);
        }
        for perf in &p.performs {
            emit_perform_action(perf, level + 1, out);
        }
        for conn in &p.connections {
            emit_connection_usage(conn, level + 1, out);
        }
        for fl in &p.flows {
            emit_flow_usage(fl, level + 1, out);
        }
        for b in &p.bindings {
            emit_binding_usage(b, level + 1, out);
        }
        for req in &p.requirements {
            emit_requirement_usage(req, level + 1, out);
        }
        for portion in &p.portions {
            emit_portion_usage(portion, level + 1, out);
        }
        for alloc in &p.allocations {
            emit_allocation(alloc, level + 1, out);
        }
        for sat in &p.satisfies {
            emit_satisfy(sat, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_flow_usage(f: &FlowUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}");
    if f.is_abstract {
        let _ = write!(out, "abstract ");
    }
    for m in &f.metadata {
        let _ = write!(out, "#{} ", format_qualified(m));
    }
    let _ = write!(out, "flow");
    if let Some(name) = &f.name {
        let _ = write!(out, " {}", escape_sysml_name(name));
    }
    if let Some(ty) = &f.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    if let Some(mult) = &f.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if f.is_nonunique {
        let _ = write!(out, " nonunique");
    }
    if let Some(ty) = &f.item_type {
        let _ = write!(out, " of {}", format_qualified(ty));
    }
    if let (Some(from), Some(to)) = (&f.from, &f.to) {
        let _ = write!(out, " from {} to {}", format_ref(from), format_ref(to));
    }
    emit_attr_body(&f.doc, &[], &f.attributes, level, out);
}

fn emit_allocation(alloc: &AllocationUsage, level: usize, out: &mut String) {
    let from_s = format_ref(&alloc.from);
    let to_s = format_ref(&alloc.to);
    if let Some(name) = &alloc.name {
        let _ = writeln!(
            out,
            "{}allocation {} allocate {from_s} to {to_s};",
            indent(level),
            escape_sysml_name(name)
        );
    } else {
        let _ = writeln!(out, "{}allocate {from_s} to {to_s};", indent(level));
    }
}

fn emit_flow_def(f: &FlowDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if f.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}flow def {}", escape_sysml_name(&f.name));
    emit_specializes(&f.specializes, out);
    if f.doc.is_none() && f.attributes.is_empty() {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&f.doc, level + 1, out);
    for a in &f.attributes {
        emit_attribute_usage(a, level + 1, out);
    }
    let _ = writeln!(out, "{ind}}}");
}

/// Close a usage declaration either with `;` or with a `{ doc; attributes }` body.
fn emit_attr_body(
    doc: &Option<String>,
    tbd: &[TbdMark],
    attrs: &[AttributeUsage],
    level: usize,
    out: &mut String,
) {
    if doc.is_none() && tbd.is_empty() && attrs.is_empty() {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(doc, level + 1, out);
    emit_tbd(tbd, level + 1, out);
    for a in attrs {
        emit_attribute_usage(a, level + 1, out);
    }
    let _ = writeln!(out, "{}}}", indent(level));
}

fn emit_binding_usage(b: &BindingUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}bind");
    if let Some(name) = &b.name {
        let _ = write!(out, " {}", escape_sysml_name(name));
    }
    let _ = writeln!(out, " {} = {};", format_ref(&b.lhs), format_ref(&b.rhs));
}

fn emit_portion_usage(p: &PortionUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let then_kw = if p.is_then { "then " } else { "" };
    let kind_kw = match p.kind {
        PortionKind::Timeslice => "timeslice",
        PortionKind::Snapshot => "snapshot",
    };
    if p.name.is_empty() {
        let _ = write!(out, "{ind}{then_kw}{kind_kw}");
    } else {
        let _ = write!(
            out,
            "{ind}{then_kw}{kind_kw} {}",
            escape_sysml_name(&p.name)
        );
    }
    if !p.subsets.is_empty() {
        let joined = p
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}");
    }
    if !p.type_names.is_empty() {
        let joined = p
            .type_names
            .iter()
            .map(|t| format_qualified(t))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " : {joined}");
    }
    let has_body = p.doc.is_some()
        || !p.assert_constraints.is_empty()
        || !p.attributes.is_empty()
        || !p.parts.is_empty()
        || !p.performs.is_empty()
        || !p.portions.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&p.doc, level + 1, out);
        for c in &p.assert_constraints {
            let _ = writeln!(out, "{}assert constraint {{ {c} }}", indent(level + 1));
        }
        for a in &p.attributes {
            emit_attribute_usage(a, level + 1, out);
        }
        for sub in &p.parts {
            emit_part_usage(sub, level + 1, out);
        }
        for perf in &p.performs {
            emit_perform_action(perf, level + 1, out);
        }
        for child in &p.portions {
            emit_portion_usage(child, level + 1, out);
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_part_def(p: &PartDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if p.is_abstract { "abstract " } else { "" };
    let var = if p.is_variation { "variation " } else { "" };
    let ind_kw = if p.is_individual { "individual " } else { "" };
    let _ = write!(
        out,
        "{ind}{abs}{var}{ind_kw}part def {}",
        escape_sysml_name(&p.name)
    );
    emit_specializes(&p.specializes, out);

    let has_body = p.doc.is_some()
        || !p.comments.is_empty()
        || !p.attributes.is_empty()
        || !p.parts.is_empty()
        || !p.variants.is_empty()
        || !p.ports.is_empty()
        || !p.items.is_empty()
        || !p.performs.is_empty()
        || !p.connections.is_empty()
        || !p.allocations.is_empty()
        || !p.exhibit_states.is_empty()
        || !p.requirements.is_empty()
        || !p.satisfies.is_empty()
        || !p.verifies.is_empty()
        || !p.refinements.is_empty()
        || !p.fmea.is_empty()
        || !p.asil_decompositions.is_empty()
        || !p.tbd.is_empty()
        || !p.attribute_defs.is_empty()
        || !p.enum_defs.is_empty()
        || !p.flows.is_empty()
        || !p.bindings.is_empty()
        || p.pl.is_some();

    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }

    let _ = writeln!(out, " {{");
    emit_doc(&p.doc, level + 1, out);
    if let Some(pl) = &p.pl {
        emit_pl_mark(pl, level + 1, out);
    }
    emit_tbd(&p.tbd, level + 1, out);
    for c in &p.comments {
        emit_comment(c, level + 1, out);
    }
    for f in &p.fmea {
        let fm = f.failure_mode.replace('\\', "\\\\").replace('"', "\\\"");
        let eff = f.effect.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(out, "{}@FMEA {{", indent(level + 1));
        let _ = writeln!(out, "{}failureMode = \"{fm}\";", indent(level + 2));
        let _ = writeln!(out, "{}effect = \"{eff}\";", indent(level + 2));
        let _ = writeln!(out, "{}severity = {};", indent(level + 2), f.severity);
        let _ = writeln!(out, "{}'occurrence' = {};", indent(level + 2), f.occurrence);
        let _ = writeln!(out, "{}detection = {};", indent(level + 2), f.detection);
        let _ = writeln!(out, "{}rpn = {};", indent(level + 2), f.rpn());
        if let Some(asil) = &f.asil {
            let _ = writeln!(out, "{}asil = \"{asil}\";", indent(level + 2));
        }
        let _ = writeln!(out, "{}}}", indent(level + 1));
    }
    for d in &p.asil_decompositions {
        let _ = writeln!(out, "{}@AsilDecomposition {{", indent(level + 1));
        let _ = writeln!(out, "{}goal = \"{}\";", indent(level + 2), d.goal);
        let _ = writeln!(out, "{}leftPart = \"{}\";", indent(level + 2), d.left_part);
        let _ = writeln!(out, "{}leftAsil = \"{}\";", indent(level + 2), d.left_asil);
        let _ = writeln!(
            out,
            "{}rightPart = \"{}\";",
            indent(level + 2),
            d.right_part
        );
        let _ = writeln!(
            out,
            "{}rightAsil = \"{}\";",
            indent(level + 2),
            d.right_asil
        );
        let _ = writeln!(out, "{}}}", indent(level + 1));
    }
    for ad in &p.attribute_defs {
        emit_attribute_def(ad, level + 1, out);
    }
    for ed in &p.enum_defs {
        emit_enum_def(ed, level + 1, out);
    }
    for a in &p.attributes {
        emit_attribute_usage(a, level + 1, out);
    }
    for sub in &p.parts {
        emit_part_usage(sub, level + 1, out);
    }
    for v in &p.variants {
        let _ = write!(
            out,
            "{}variant part {} : {}",
            indent(level + 1),
            escape_sysml_name(&v.name),
            format_qualified(&v.type_name)
        );
        if v.doc.is_some() {
            let _ = writeln!(out, " {{");
            emit_doc(&v.doc, level + 2, out);
            let _ = writeln!(out, "{}}}", indent(level + 1));
        } else {
            let _ = writeln!(out, ";");
        }
    }
    for port in &p.ports {
        emit_port_usage(port, level + 1, out);
    }
    for it in &p.items {
        emit_directed_item(it, level + 1, out);
    }
    for perf in &p.performs {
        emit_perform_action(perf, level + 1, out);
    }
    for conn in &p.connections {
        emit_connection_usage(conn, level + 1, out);
    }
    for fl in &p.flows {
        emit_flow_usage(fl, level + 1, out);
    }
    for b in &p.bindings {
        emit_binding_usage(b, level + 1, out);
    }
    for alloc in &p.allocations {
        emit_allocation(alloc, level + 1, out);
    }
    for st in &p.exhibit_states {
        emit_state_usage(st, level + 1, out);
    }
    for req in &p.requirements {
        emit_requirement_usage(req, level + 1, out);
    }
    for sat in &p.satisfies {
        emit_satisfy(sat, level + 1, out);
    }
    for ver in &p.verifies {
        emit_verify(ver, level + 1, out);
    }
    for rf in &p.refinements {
        let _ = writeln!(
            out,
            "{}#refinement dependency {} to {};",
            indent(level + 1),
            format_qualified(&rf.client),
            format_qualified(&rf.supplier)
        );
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_action_usage(a: &ActionUsage, prefix_kw: &str, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}{prefix_kw}action {}", escape_sysml_name(&a.name));
    if let Some(mult) = &a.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if let Some(ty) = &a.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    if !a.redefines.is_empty() {
        let joined = a
            .redefines
            .iter()
            .map(|r| format_ref(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :>> {joined}");
    }
    let has_body = a.doc.is_some() || a.has_initial_start || !a.steps.is_empty() || a.has_done;
    if !has_body {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&a.doc, level + 1, out);
        if a.has_initial_start {
            let _ = writeln!(out, "{}first start;", indent(level + 1));
        }
        for step in &a.steps {
            let then_kw = if step.is_then { "then " } else { "" };
            let _ = write!(
                out,
                "{}{then_kw}action {}",
                indent(level + 1),
                escape_sysml_name(&step.name)
            );
            if let Some(ty) = &step.type_name {
                let _ = write!(out, " : {}", format_qualified(ty));
            }
            let _ = writeln!(out, ";");
        }
        if a.has_done {
            let _ = writeln!(out, "{}then done;", indent(level + 1));
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

fn emit_action_def(a: &ActionDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if a.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}action def {}", escape_sysml_name(&a.name));
    emit_specializes(&a.specializes, out);
    let has_body = a.doc.is_some()
        || !a.params.is_empty()
        || !a.subactions.is_empty()
        || a.has_initial_start
        || !a.steps.is_empty()
        || a.has_done
        || !a.refinements.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    for p in &a.params {
        let dir = match p.direction {
            Direction::In => "in",
            Direction::Out => "out",
            Direction::InOut => "inout",
        };
        let _ = writeln!(
            out,
            "{}{dir} {} : {};",
            indent(level + 1),
            escape_sysml_name(&p.name),
            format_qualified(&p.type_name)
        );
    }
    emit_doc(&a.doc, level + 1, out);
    for sub in &a.subactions {
        emit_action_usage(sub, "", level + 1, out);
    }
    if a.has_initial_start {
        let _ = writeln!(out, "{}first start;", indent(level + 1));
    }
    for step in &a.steps {
        let then_kw = if step.is_then { "then " } else { "" };
        let _ = write!(
            out,
            "{}{then_kw}action {}",
            indent(level + 1),
            escape_sysml_name(&step.name)
        );
        if let Some(ty) = &step.type_name {
            let _ = write!(out, " : {}", format_qualified(ty));
        }
        let _ = writeln!(out, ";");
    }
    if a.has_done {
        let _ = writeln!(out, "{}then done;", indent(level + 1));
    }
    for r in &a.refinements {
        let _ = writeln!(
            out,
            "{}#refinement dependency {} to {};",
            indent(level + 1),
            format_qualified(&r.client),
            format_qualified(&r.supplier)
        );
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_transition(t: &Transition, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}transition");
    if let Some(name) = &t.name {
        let _ = write!(out, " {}", escape_sysml_name(name));
    }
    let _ = write!(out, " first {}", format_ref(&t.source));
    if let Some(trig) = &t.trigger {
        if let Some(pname) = &t.trigger_payload_name {
            let _ = write!(
                out,
                " accept {} : {}",
                escape_sysml_name(pname),
                format_qualified(trig)
            );
        } else {
            let _ = write!(out, " accept {}", format_qualified(trig));
        }
    }
    if let Some(guard) = &t.guard {
        let _ = write!(out, " if {guard}");
    }
    if let Some(effect) = &t.effect {
        let _ = write!(out, " do {effect}");
    }
    let _ = write!(out, " then {}", format_ref(&t.target));
    if t.doc.is_some() || !t.tbd.is_empty() {
        let _ = writeln!(out, " {{");
        emit_doc(&t.doc, level + 1, out);
        emit_tbd(&t.tbd, level + 1, out);
        let _ = writeln!(out, "{ind}}}");
    } else {
        let _ = writeln!(out, ";");
    }
}

fn emit_state_usage(s: &StateUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let ex = if s.is_exhibit { "exhibit " } else { "" };
    let _ = write!(out, "{ind}{ex}state {}", escape_sysml_name(&s.name));
    if let Some(ty) = &s.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    let has_body = s.doc.is_some()
        || s.entry_action.is_some()
        || s.do_action.is_some()
        || s.exit_action.is_some()
        || !s.states.is_empty()
        || !s.transitions.is_empty()
        || !s.tbd.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&s.doc, level + 1, out);
    emit_tbd(&s.tbd, level + 1, out);
    if let Some(e) = &s.entry_action {
        emit_action_usage(e, "entry ", level + 1, out);
    }
    if let Some(d) = &s.do_action {
        emit_action_usage(d, "do ", level + 1, out);
    }
    if let Some(x) = &s.exit_action {
        emit_action_usage(x, "exit ", level + 1, out);
    }
    for sub in &s.states {
        emit_state_usage(sub, level + 1, out);
    }
    for tr in &s.transitions {
        emit_transition(tr, level + 1, out);
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_state_def(s: &StateDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if s.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}state def {}", escape_sysml_name(&s.name));
    emit_specializes(&s.specializes, out);
    let has_body = s.doc.is_some()
        || s.subject_type.is_some()
        || s.entry_action.is_some()
        || s.do_action.is_some()
        || s.exit_action.is_some()
        || !s.states.is_empty()
        || !s.transitions.is_empty()
        || !s.tbd.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&s.doc, level + 1, out);
    emit_tbd(&s.tbd, level + 1, out);
    if let Some(subj_ty) = &s.subject_type {
        let _ = writeln!(
            out,
            "{}ref part target : {};",
            indent(level + 1),
            format_qualified(subj_ty)
        );
    }
    // The initial sub-state: `entry; then <state>;` (only when that state is declared here).
    let initial = s
        .initial_state
        .as_ref()
        .filter(|i| s.states.iter().any(|st| &st.name == *i));
    if let Some(e) = &s.entry_action {
        emit_action_usage(e, "entry ", level + 1, out);
    } else if initial.is_some() {
        let _ = writeln!(out, "{}entry;", indent(level + 1));
    }
    if let Some(i) = initial {
        let _ = writeln!(out, "{}then {};", indent(level + 1), escape_sysml_name(i));
    }
    if let Some(d) = &s.do_action {
        emit_action_usage(d, "do ", level + 1, out);
    }
    if let Some(x) = &s.exit_action {
        emit_action_usage(x, "exit ", level + 1, out);
    }
    for sub in &s.states {
        emit_state_usage(sub, level + 1, out);
    }
    for tr in &s.transitions {
        emit_transition(tr, level + 1, out);
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_requirement_def(r: &RequirementDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let abs = if r.is_abstract { "abstract " } else { "" };
    let _ = write!(out, "{ind}{abs}requirement def");
    if let Some(short) = &r.short_name {
        let _ = write!(out, " <{}>", escape_sysml_name(short));
    }
    let _ = write!(out, " {}", escape_sysml_name(&r.name));
    emit_specializes(&r.specializes, out);
    let has_body = r.doc.is_some()
        || r.rationale.is_some()
        || r.safety_goal.is_some()
        || r.subject.is_some()
        || !r.attributes.is_empty()
        || !r.require_constraints.is_empty()
        || !r.assume_constraints.is_empty()
        || !r.refinements.is_empty()
        || !r.nested_requirements.is_empty()
        || !r.tbd.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&r.doc, level + 1, out);
    emit_tbd(&r.tbd, level + 1, out);
    if let Some(rat) = &r.rationale {
        let escaped = rat.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(out, "{}@Rationale {{", indent(level + 1));
        let _ = writeln!(out, "{}text = \"{escaped}\";", indent(level + 2));
        let _ = writeln!(out, "{}}}", indent(level + 1));
    }
    if let Some(sg) = &r.safety_goal {
        let ss = sg.safe_state.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(out, "{}@SafetyGoal {{", indent(level + 1));
        let _ = writeln!(out, "{}asil = \"{}\";", indent(level + 2), sg.asil);
        let _ = writeln!(out, "{}safeState = \"{ss}\";", indent(level + 2));
        if let Some(ftti) = sg.ftti_ms {
            let _ = writeln!(out, "{}fttiMs = {};", indent(level + 2), ftti);
        }
        let _ = writeln!(out, "{}}}", indent(level + 1));
    }
    if let Some(subj) = &r.subject {
        let _ = writeln!(
            out,
            "{}subject {} : {};",
            indent(level + 1),
            escape_sysml_name(&subj.name),
            format_qualified(&subj.type_name)
        );
    }
    for a in &r.attributes {
        emit_attribute_usage(a, level + 1, out);
    }
    for c in &r.assume_constraints {
        let _ = writeln!(out, "{}assume constraint {{ {c} }}", indent(level + 1));
    }
    for c in &r.require_constraints {
        let _ = writeln!(out, "{}require constraint {{ {c} }}", indent(level + 1));
    }
    for nested in &r.nested_requirements {
        emit_requirement_usage(nested, level + 1, out);
    }
    for rf in &r.refinements {
        let _ = writeln!(
            out,
            "{}#refinement dependency {} to {};",
            indent(level + 1),
            format_qualified(&rf.client),
            format_qualified(&rf.supplier)
        );
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_requirement_usage(r: &RequirementUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}requirement");
    if let Some(short) = &r.short_name {
        let _ = write!(out, " <{}>", escape_sysml_name(short));
    }
    let _ = write!(out, " {}", escape_sysml_name(&r.name));
    if let Some(mult) = &r.multiplicity {
        let _ = write!(out, "{}", mult.render());
    }
    if let Some(ty) = &r.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    emit_specializes(&r.subsets, out);
    let has_body = r.doc.is_some()
        || r.subject.is_some()
        || !r.nested_requirements.is_empty()
        || !r.satisfies.is_empty()
        || !r.verifies.is_empty()
        || !r.attributes.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&r.doc, level + 1, out);
    for a in &r.attributes {
        emit_attribute_usage(a, level + 1, out);
    }
    if let Some(subj) = &r.subject {
        let _ = writeln!(
            out,
            "{}subject {} : {};",
            indent(level + 1),
            escape_sysml_name(&subj.name),
            format_qualified(&subj.type_name)
        );
    }
    for n in &r.nested_requirements {
        emit_requirement_usage(n, level + 1, out);
    }
    for sat in &r.satisfies {
        emit_satisfy(sat, level + 1, out);
    }
    for ver in &r.verifies {
        emit_verify(ver, level + 1, out);
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_satisfy(s: &SatisfyStmt, level: usize, out: &mut String) {
    let ind = indent(level);
    let assert_kw = if s.asserted { "assert " } else { "" };
    if s.is_typed {
        let _ = write!(
            out,
            "{ind}{assert_kw}satisfy requirement : {}",
            format_qualified(&s.requirement)
        );
    } else {
        let _ = write!(
            out,
            "{ind}{assert_kw}satisfy {}",
            format_qualified(&s.requirement)
        );
    }
    if let Some(by) = &s.by {
        let _ = write!(out, " by {}", format_ref(by));
    }
    if s.bindings.is_empty() {
        let _ = writeln!(out, ";");
        return;
    }
    // C3 / D6: the satisfy usage redefines the requirement's attributes, binding each to a
    // design feature of the satisfying part (or marking it as a budget rollup total).
    let _ = writeln!(out, " {{");
    let inner = indent(level + 1);
    for b in &s.bindings {
        match (&b.value, b.total) {
            (_, Some(role)) => {
                let _ = writeln!(
                    out,
                    "{inner}attribute :>> {} {{ @{}::{} {{ role = \"{}\"; }} }}",
                    format_ref(&b.attribute),
                    BUDGET_METADATA_PACKAGE,
                    sysml_ir::BUDGET_TOTAL_DEF,
                    role.as_str()
                );
            }
            (Some(v), None) => {
                // A plain feature path is name-escaped; a lifted expression is kept verbatim.
                let is_path = v
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                let v = if is_path {
                    format_ref(v)
                } else {
                    v.trim().to_string()
                };
                let _ = writeln!(
                    out,
                    "{inner}attribute :>> {} = {v};",
                    format_ref(&b.attribute)
                );
            }
            (None, None) => {
                let _ = writeln!(out, "{inner}attribute :>> {};", format_ref(&b.attribute));
            }
        }
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_verify(v: &VerifyStmt, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}verify {}", format_qualified(&v.requirement));
    if let Some(by) = &v.by {
        let _ = write!(out, " by {}", format_ref(by));
    }
    let _ = writeln!(out, ";");
}

fn emit_verification_def(
    v: &VerificationDef,
    req_usages: &std::collections::BTreeSet<&str>,
    level: usize,
    out: &mut String,
) {
    let ind = indent(level);
    let _ = writeln!(
        out,
        "{ind}verification def {} {{",
        escape_sysml_name(&v.name)
    );
    emit_doc(&v.doc, level + 1, out);
    if let Some(subj) = &v.subject {
        let _ = writeln!(
            out,
            "{}subject {} : {};",
            indent(level + 1),
            escape_sysml_name(&subj.name),
            format_qualified(&subj.type_name)
        );
    }
    if !v.verifies.is_empty() {
        let _ = writeln!(out, "{}objective {{", indent(level + 1));
        for ver in &v.verifies {
            let simple = ver
                .requirement
                .rsplit("::")
                .next()
                .unwrap_or(&ver.requirement);
            if req_usages.contains(simple) {
                let _ = write!(
                    out,
                    "{}verify {}",
                    indent(level + 2),
                    format_qualified(&ver.requirement)
                );
            } else {
                let _ = write!(
                    out,
                    "{}verify requirement : {}",
                    indent(level + 2),
                    format_qualified(&ver.requirement)
                );
            }
            if let Some(by) = &ver.by {
                let _ = write!(out, " by {}", format_ref(by));
            }
            let _ = writeln!(out, ";");
        }
        let _ = writeln!(out, "{}}}", indent(level + 1));
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_calc(c: &CalcDef, is_def: bool, level: usize, out: &mut String) {
    let ind = indent(level);
    let def_kw = if is_def { " def" } else { "" };
    let _ = write!(out, "{ind}calc{def_kw}");
    if let Some(short) = &c.short_name {
        let _ = write!(out, " <{}>", escape_sysml_name(short));
    }
    let _ = writeln!(out, " {} {{", escape_sysml_name(&c.name));
    emit_doc(&c.doc, level + 1, out);
    for p in &c.params {
        let mult = p
            .multiplicity
            .as_ref()
            .map(|m| m.render())
            .unwrap_or_default();
        let _ = write!(
            out,
            "{}in {}",
            indent(level + 1),
            escape_sysml_name(&p.name)
        );
        if !p.type_name.is_empty() {
            let _ = write!(out, " : {}{mult}", format_qualified(&p.type_name));
        } else if let Some(sub) = &p.subsets {
            let _ = write!(out, " :> {}{mult}", format_ref(sub));
        } else if !mult.is_empty() {
            let _ = write!(out, "{mult}");
        }
        let _ = writeln!(out, ";");
    }
    for local in &c.locals {
        let _ = writeln!(
            out,
            "{}attribute {} = {};",
            indent(level + 1),
            escape_sysml_name(&local.name),
            local.expr
        );
    }
    let _ = write!(out, "{}return", indent(level + 1));
    if !c.return_name.is_empty() {
        let _ = write!(out, " {}", escape_sysml_name(&c.return_name));
    }
    if !c.return_type.is_empty() {
        let _ = write!(out, " : {}", format_qualified(&c.return_type));
    } else if let Some(sub) = &c.return_subsets {
        let _ = write!(out, " :> {}", format_ref(sub));
    }
    if !c.result_expr.is_empty() {
        let _ = write!(out, " = {}", c.result_expr);
    }
    let _ = writeln!(out, ";");
    let _ = writeln!(out, "{ind}}}");
}

fn emit_view_usage(v: &ViewUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}view {}", escape_sysml_name(&v.name));
    if let Some(ty) = &v.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    if v.doc.is_some() {
        let _ = writeln!(out, " {{");
        emit_doc(&v.doc, level + 1, out);
        let _ = writeln!(out, "{ind}}}");
    } else {
        let _ = writeln!(out, ";");
    }
}

fn emit_analysis_param(p: &AnalysisParam, level: usize, out: &mut String) {
    let ind = indent(level);
    let dir = match p.direction {
        Some(Direction::In) => "in ",
        Some(Direction::Out) => "out ",
        Some(Direction::InOut) => "inout ",
        None => "",
    };
    let mult = p
        .multiplicity
        .as_ref()
        .map(|m| m.render())
        .unwrap_or_default();
    let _ = write!(out, "{ind}{dir}{}", escape_sysml_name(&p.name));
    if let Some(ty) = &p.type_name {
        let _ = write!(out, " : {}{mult}", format_qualified(ty));
    } else if !p.subsets.is_empty() {
        let joined = p
            .subsets
            .iter()
            .map(|s| format_ref(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(out, " :> {joined}{mult}");
    } else if !mult.is_empty() {
        let _ = write!(out, "{mult}");
    }
    if let Some(val) = &p.value {
        match &p.unit {
            Some(unit) => {
                let _ = write!(out, " = {} {}", unit_operand(val), format_unit(unit));
            }
            None => {
                let _ = write!(out, " = {val}");
            }
        }
    }
    let _ = writeln!(out, ";");
}

fn emit_analysis_def(a: &AnalysisDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}analysis def {}", escape_sysml_name(&a.name));
    emit_specializes(&a.specializes, out);
    let has_body = a.doc.is_some()
        || a.subject.is_some()
        || !a.params.is_empty()
        || !a.assert_constraints.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&a.doc, level + 1, out);
    if let Some(subj) = &a.subject {
        let _ = writeln!(
            out,
            "{}subject {} : {};",
            indent(level + 1),
            escape_sysml_name(&subj.name),
            format_qualified(&subj.type_name)
        );
    }
    for p in &a.params {
        emit_analysis_param(p, level + 1, out);
    }
    for c in &a.assert_constraints {
        let _ = writeln!(out, "{}assert constraint {{ {c} }}", indent(level + 1));
    }
    let _ = writeln!(out, "{ind}}}");
}

fn emit_analysis_usage(a: &AnalysisUsage, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}analysis {}", escape_sysml_name(&a.name));
    if let Some(ty) = &a.type_name {
        let _ = write!(out, " : {}", format_qualified(ty));
    }
    let has_body = a.doc.is_some()
        || a.subject.is_some()
        || !a.params.is_empty()
        || !a.assert_constraints.is_empty();
    if !has_body {
        let _ = writeln!(out, ";");
        return;
    }
    let _ = writeln!(out, " {{");
    emit_doc(&a.doc, level + 1, out);
    if let Some(subj) = &a.subject {
        let _ = writeln!(
            out,
            "{}subject {} : {};",
            indent(level + 1),
            escape_sysml_name(&subj.name),
            format_qualified(&subj.type_name)
        );
    }
    for p in &a.params {
        emit_analysis_param(p, level + 1, out);
    }
    for c in &a.assert_constraints {
        let _ = writeln!(out, "{}assert constraint {{ {c} }}", indent(level + 1));
    }
    let _ = writeln!(out, "{ind}}}");
}

/// `@SysmlStdProductLine::PlElement { role = "feature"; requires = "FeatB"; }`
fn emit_pl_mark(m: &sysml_ir::PlMark, level: usize, out: &mut String) {
    let mut body = format!("role = \"{}\";", m.role.as_str());
    if let Some(v) = &m.variant_of {
        body.push_str(&format!(" variantOf = \"{}\";", tbd_str(v)));
    }
    if !m.requires.is_empty() {
        body.push_str(&format!(" requires = \"{}\";", tbd_str(&m.requires.join(" "))));
    }
    if !m.excludes.is_empty() {
        body.push_str(&format!(" excludes = \"{}\";", tbd_str(&m.excludes.join(" "))));
    }
    let _ = writeln!(
        out,
        "{}@{}::{} {{ {body} }}",
        indent(level),
        sysml_ir::PRODUCT_LINE_PACKAGE,
        sysml_ir::PL_ELEMENT_DEF
    );
}

/// `true` if any part definition of the model carries a product-line role.
pub fn model_has_pl_roles(model: &Model) -> bool {
    fn pkg(p: &Package) -> bool {
        p.members.iter().any(|m| match m {
            PackageMember::Package(sub) => pkg(sub),
            PackageMember::PartDef(d) => d.pl.is_some(),
            _ => false,
        })
    }
    model.packages.iter().any(pkg)
}

fn tbd_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// `@TbdMetadata::TBD { category = "..."; reason = "..."; owner = "..."; resolveBy = "..."; }`
fn emit_tbd(marks: &[TbdMark], level: usize, out: &mut String) {
    for m in marks {
        let _ = writeln!(
            out,
            "{}@{}::{} {{",
            indent(level),
            TBD_METADATA_PACKAGE,
            TBD_METADATA_DEF
        );
        let ind2 = indent(level + 1);
        let _ = writeln!(out, "{ind2}category = \"{}\";", m.kind.as_str());
        let _ = writeln!(out, "{ind2}reason = \"{}\";", tbd_str(&m.reason));
        if let Some(o) = &m.owner {
            let _ = writeln!(out, "{ind2}owner = \"{}\";", tbd_str(o));
        }
        let _ = writeln!(out, "{ind2}resolveBy = \"{}\";", m.resolve_by.as_str());
        let _ = writeln!(out, "{}}}", indent(level));
    }
}

fn emit_metadata_def(m: &MetadataDef, level: usize, out: &mut String) {
    let ind = indent(level);
    let _ = write!(out, "{ind}metadata def ");
    if let Some(short) = &m.short_name {
        let _ = write!(out, "<{}> ", escape_sysml_name(short));
    }
    let _ = write!(out, "{}", escape_sysml_name(&m.name));
    emit_specializes(&m.specializes, out);
    if m.doc.is_none() && m.attributes.is_empty() && m.base_type.is_none() {
        let _ = writeln!(out, ";");
    } else {
        let _ = writeln!(out, " {{");
        emit_doc(&m.doc, level + 1, out);
        for a in &m.attributes {
            emit_attribute_usage(a, level + 1, out);
        }
        if let Some(bt) = &m.base_type {
            let _ = writeln!(out, "{}ref :>> baseType = {bt};", indent(level + 1));
        }
        let _ = writeln!(out, "{ind}}}");
    }
}

/// `library package TbdMetadata` defining the `TBD` metadata used by every S7 escape hatch
/// (`tbd_unit`, `tbd_value`, `custom_unit`, `#[sysml::tbd]`, `#[sysml::connect(tbd = ...)]`).
/// [`emit_model`] appends it automatically whenever a model carries a TBD marker.
pub fn tbd_metadata_package() -> Package {
    let attr = |name: &str| AttributeUsage {
        name: Some(name.to_string()),
        type_name: Some("String".to_string()),
        ..Default::default()
    };
    Package {
        name: TBD_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "To-be-determined markers: every rsysdsl escape hatch carries a reason, an optional owner and the design phase (concept, preliminary, detailed, release) by which it must be resolved."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: TBD_METADATA_DEF.to_string(),
            doc: Some(
                "category: unit | value | element | channel | custom_unit; resolveBy: concept | preliminary | detailed | release."
                    .to_string(),
            ),
            attributes: vec![attr("category"), attr("reason"), attr("owner"), attr("resolveBy")], ..Default::default()
        })],
    }
}

/// `true` if any attribute of the model (at any depth) carries a budget role.
pub fn model_has_budget_roles(model: &Model) -> bool {
    fn attrs(list: &[AttributeUsage]) -> bool {
        list.iter()
            .any(|a| a.budget_role.is_some() || attrs(&a.nested_attributes))
    }
    fn pkg(p: &Package) -> bool {
        p.members.iter().any(|m| match m {
            PackageMember::Package(sub) => pkg(sub),
            PackageMember::PartDef(d) => {
                attrs(&d.attributes)
                    || d.satisfies
                        .iter()
                        .any(|s| s.bindings.iter().any(|b| b.total.is_some()))
            }
            PackageMember::ItemDef(d) => attrs(&d.attributes),
            PackageMember::PortDef(d) => attrs(&d.attributes),
            PackageMember::RequirementDef(d) => attrs(&d.attributes),
            PackageMember::AttributeUsage(a) => attrs(std::slice::from_ref(a)),
            _ => false,
        })
    }
    model.packages.iter().any(pkg)
}

/// `library package SysmlStdBudget` defining the `BudgetRole` metadata that
/// `#[sysml::attr(budget = "...")]` and the sysml-std role attributes carry.
/// [`emit_model`] includes it automatically whenever a model uses a budget role; it is part of
/// [`sysml_std`]'s package set, so `emit --omit-std` leaves it out of the model file.
pub fn budget_metadata_package() -> Package {
    Package {
        name: BUDGET_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "Budget roles read by rsysdsl budget, trade-study and refute: an attribute contributes to a budget only through its role (mass, power, waste_heat, cost, latency, efficiency) or opts out with none, never by its name."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: BUDGET_ROLE_DEF.to_string(),
            doc: Some(
                "role: mass | power | waste_heat | cost | latency | efficiency | none. aggregate = true: the value is the total of the owning part including its subtree and replaces the subtree's contributions of that role.".to_string(),
            ),
            attributes: vec![
                AttributeUsage {
                    name: Some("role".to_string()),
                    type_name: Some("String".to_string()),
                    ..Default::default()
                },
                AttributeUsage {
                    name: Some("aggregate".to_string()),
                    type_name: Some("Boolean".to_string()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }), PackageMember::MetadataDef(MetadataDef {
            name: sysml_ir::BUDGET_TOTAL_DEF.to_string(),
            doc: Some(
                "On a requirement attribute redefined in a satisfy usage: the attribute is the budget rollup total (role: mass | power | waste_heat | cost) of the satisfying part's subtree.".to_string(),
            ),
            attributes: vec![AttributeUsage {
                name: Some("role".to_string()),
                type_name: Some("String".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        })],
    }
}

/// `library package CustomUnitMetadata` declaring non-SI custom unit symbols referenced via
/// `#[sysml::attr(unit = "...", custom_unit = "reason")]` as `MeasurementReferences::MeasurementUnit`
/// attributes so strict OMG stdlib validation resolves them with 0 errors and 0 warnings.
pub fn custom_unit_metadata_package(units: &std::collections::BTreeSet<String>) -> Package {
    let members = units
        .iter()
        .map(|u| {
            PackageMember::AttributeUsage(AttributeUsage {
                name: Some(u.clone()),
                type_name: Some("MeasurementUnit".to_string()),
                ..Default::default()
            })
        })
        .collect();
    Package {
        name: CUSTOM_UNIT_METADATA_PACKAGE.to_string(),
        is_library: true,
        doc: Some(
            "Auto-generated declarations for custom units referenced by `custom_unit` TBDs so models pass strict OMG stdlib validation while tracking each non-SI unit in the TBD ledger."
                .to_string(),
        ),
        comments: Vec::new(),
        imports: vec![Import::private_star("MeasurementReferences")],
        members,
    }
}

/// Normative SysML v2 `library package ISO26262Metadata` defining `@SafetyGoal`,
/// `@FMEA`, and `@AsilDecomposition` metadata definitions so models using ISO 26262
/// annotations validate with 0 errors and 0 warnings against Open-MBEE + OMG stdlib.
pub fn iso26262_metadata_package() -> Package {
    let attr = |name: &str, ty: &str| AttributeUsage {
        name: Some(name.to_string()),
        type_name: Some(ty.to_string()),
        ..Default::default()
    };
    Package {
        name: "ISO26262Metadata".to_string(),
        is_library: true,
        doc: Some("ISO 26262 functional safety metadata definitions (@SafetyGoal, @FMEA, @AsilDecomposition).".to_string()),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![
            PackageMember::MetadataDef(MetadataDef {
                name: "SafetyGoal".to_string(),
                doc: Some("ISO 26262-3 top-level safety goal metadata.".to_string()),
                attributes: vec![
                    attr("asil", "String"),
                    attr("safeState", "String"),
                    AttributeUsage {
                        multiplicity: Some(Multiplicity::new(Some("0"), "1")),
                        ..attr("fttiMs", "Integer")
                    },
                ], ..Default::default()
            }),
            PackageMember::MetadataDef(MetadataDef {
                name: "FMEA".to_string(),
                doc: Some("ISO 26262 / ARP4761 Failure Modes and Effects Analysis entry.".to_string()),
                attributes: vec![
                    attr("failureMode", "String"),
                    attr("effect", "String"),
                    attr("severity", "Integer"),
                    attr("occurrence", "Integer"),
                    attr("detection", "Integer"),
                    attr("rpn", "Integer"),
                    attr("asil", "String"),
                ], ..Default::default()
            }),
            PackageMember::MetadataDef(MetadataDef {
                name: "AsilDecomposition".to_string(),
                doc: Some("ISO 26262-9 Clause 5 verified ASIL decomposition witness.".to_string()),
                attributes: vec![
                    attr("goal", "String"),
                    attr("leftPart", "String"),
                    attr("leftAsil", "String"),
                    attr("rightPart", "String"),
                    attr("rightAsil", "String"),
                ], ..Default::default()
            }),
        ],
    }
}

#[cfg(test)]
mod unit_format_tests {
    use super::{format_unit, unit_operand};

    #[test]
    fn formats_atoms_and_composites() {
        assert_eq!(unit_operand("2.5"), "2.5");
        assert_eq!(unit_operand("-1e-3"), "-1e-3");
        assert_eq!(unit_operand("battery.energyCapacity"), "battery.energyCapacity");
        assert_eq!(unit_operand("a / b"), "(a / b)");
        assert_eq!(unit_operand("(a / b)"), "(a / b)");
        assert_eq!(unit_operand("(a) + (b)"), "((a) + (b))");
        assert_eq!(format_unit("kg"), "[kg]");
        assert_eq!(format_unit("m/s"), "[m/s]");
        assert_eq!(format_unit("1/h"), "[1/h]");
        assert_eq!(format_unit("N*m"), "[N*m]");
        assert_eq!(format_unit("m^3/s"), "[m^3/s]");
        assert_eq!(format_unit("m/s^-2"), "[m/s^-2]");
        assert_eq!(format_unit("J/(kg*K)"), "[J/(kg*K)]");
        assert_eq!(format_unit("°C"), "['°C']");
        assert_eq!(format_unit("W/°C"), "[W/'°C']");
        assert_eq!(format_unit("'km/h'"), "['km/h']");
    }
}
