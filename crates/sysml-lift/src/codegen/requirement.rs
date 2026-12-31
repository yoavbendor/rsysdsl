//! Requirements in Rust: definitions, and the requirements that a package, a part or another
//! requirement has.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// What stands in a requirement besides its attributes needs a struct. So does one without a
/// type: the struct is its type in Rust.
fn needs_struct(r: &RequirementUsage) -> bool {
    r.type_name.is_none()
        || r.subject.is_some()
        || !r.nested_requirements.is_empty()
        || !r.satisfies.is_empty()
        || !r.verifies.is_empty()
}

/// `id = "R-1", ref, mult = "2", subsets = "light", set(limit = "4.0")`
fn head_args(r: &RequirementUsage, features: &Features<'_>) -> Vec<String> {
    let mut args: Vec<String> = r.short_name.iter().map(|id| text("id", id)).collect();
    args.extend(r.is_ref.then(|| "ref".to_string()));
    args.extend(r.multiplicity.iter().map(|m| text("mult", &m.render())));
    args.extend(r.subsets.iter().map(|s| text("subsets", s)));
    let ty = r.type_name.as_deref().unwrap_or_default();
    let knows = |name: &str| features.requirement_has(ty, name);
    args.extend(in_place(&r.attributes, knows));
    args
}

/// Writes the structs that the requirements of `owner` need. Returns the name of each.
pub(super) fn requirement_bodies(
    list: &[RequirementUsage],
    owner: &str,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) -> BTreeMap<usize, String> {
    let mut bodies = BTreeMap::new();
    for (i, r) in list.iter().enumerate() {
        if !needs_struct(r) {
            report_attribute_gaps(&r.attributes, &r.name, cx.dropped, out);
            continue;
        }
        let name = format!("{owner}{}", to_pascal_ident(&r.name));
        let name = cx.taken.free_name(name);
        specification(r, &name, Some("inline"), cx, out);
        bodies.insert(i, name);
    }
    bodies
}

/// `#[sysml::requirement_ref(..)] pub light: MaxMass`; `body` is the struct that it has.
pub(super) fn requirement_field(
    r: &RequirementUsage,
    body: Option<&String>,
    used: &mut BTreeSet<String>,
    (features, defs): (&Features<'_>, &GlobalDefs),
    out: &mut String,
) {
    let mut args = vec![text("name", &r.name)];
    let ty = r.type_name.as_deref().unwrap_or_default();
    let ty = match body {
        Some(body) => {
            args.push("body".to_string());
            body.clone()
        }
        None => {
            // The documentation of a requirement with a struct is on that.
            emit_doc_comments(&r.doc, "        ", out);
            args.extend(head_args(r, features));
            rust_type_as(DefCategory::Requirement, ty, defs)
        }
    };
    let ty = match r.multiplicity.is_some() {
        true => format!("Vec<{ty}>"),
        false => ty,
    };
    let field = unique_ident(&to_snake_ident(&r.name), used);
    let args = args.join(", ");
    let _ = writeln!(out, "        #[sysml::requirement_ref({args})]");
    let _ = writeln!(out, "        pub {field}: {ty},");
}

/// `#[sysml::specification]`: a requirement as a struct, `inline` when it is in something else.
pub(super) fn specification(
    r: &RequirementUsage,
    rust_name: &str,
    form: Option<&str>,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) {
    let bodies = requirement_bodies(&r.nested_requirements, rust_name, cx, out);
    report_attribute_gaps(&r.attributes, &r.name, cx.dropped, out);
    report_satisfy_gaps(&r.satisfies, &r.name, false, cx.dropped, out);
    let (features, defs) = (cx.features, cx.global_defs);
    emit_doc_comments(&r.doc, "    ", out);
    let mut args: Vec<String> = form.iter().map(|f| f.to_string()).collect();
    args.push(text("name", &r.name));
    let ty = r.type_name.iter();
    args.extend(ty.map(|t| format!("ty = {}", rust_type_as(DefCategory::Requirement, t, defs))));
    args.extend(head_args(r, features));
    let _ = writeln!(out, "    #[sysml::specification({})]", args.join(", "));
    subject(&r.subject, defs, out);
    let nested = Nested {
        list: &r.nested_requirements,
        bodies: &bodies,
    };
    for s in &r.satisfies {
        let args = satisfy_args(s, None, &nested, features, defs).join(", ");
        let _ = writeln!(out, "    #[sysml::satisfy({args})]");
    }
    for v in &r.verifies {
        let args = verify_args(v, &nested, features, defs).join(", ");
        let _ = writeln!(out, "    #[sysml::verify({args})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if r.nested_requirements.is_empty() {
        let _ = writeln!(out, "    pub struct {rust_name};\n");
        return;
    }
    let _ = writeln!(out, "    pub struct {rust_name} {{");
    let mut used = BTreeSet::new();
    for (i, n) in r.nested_requirements.iter().enumerate() {
        requirement_field(n, bodies.get(&i), &mut used, (features, defs), out);
    }
    let _ = writeln!(out, "    }}\n");
}

/// `#[sysml::subject(..)]`; one that is no part is named as text.
fn subject(s: &Option<SubjectDecl>, defs: &GlobalDefs, out: &mut String) {
    let Some(s) = s else { return };
    let def = defs.get(&s.type_name).or(defs.get(last(&s.type_name)));
    let ty = match def.is_none_or(|d| d.2 == DefCategory::Part) {
        true => rust_type_for_sysml(&s.type_name, defs),
        false => format!("\"{}\"", escape_rust_str(&s.type_name)),
    };
    let name = text("name", &s.name);
    let _ = writeln!(out, "    #[sysml::subject({name}, ty = {ty})]");
}

/// The requirements of a part or a requirement, with their structs: what `satisfy` in the same
/// place can name.
pub(super) struct Nested<'a> {
    pub list: &'a [RequirementUsage],
    pub bodies: &'a BTreeMap<usize, String>,
}

impl Nested<'_> {
    /// `req = MaxMass, requirement = "light"`. The text is for what the type does not say: that a
    /// requirement of the same owner is meant, or a definition as if it were a requirement.
    fn target(
        &self,
        name: &str,
        is_typed: bool,
        features: &Features<'_>,
        defs: &GlobalDefs,
    ) -> Vec<String> {
        let ty = |t: &str| rust_type_as(DefCategory::Requirement, t, defs);
        let own = self.list.iter().position(|r| r.name == name);
        let own = own.map(|i| match self.bodies.get(&i) {
            Some(body) => body.clone(),
            None => ty(self.list[i].type_name.as_deref().unwrap_or_default()),
        });
        let is_text = own.is_some() || !is_typed && features.is_requirement_def(name);
        let mut args = vec![format!("req = {}", own.unwrap_or_else(|| ty(name)))];
        args.extend(is_text.then(|| text("requirement", name)));
        args
    }
}

/// The arguments of `#[sysml::satisfy(..)]`; `part` is the part that it is in.
pub(super) fn satisfy_args(
    s: &SatisfyStmt,
    part: Option<&PartDef>,
    nested: &Nested<'_>,
    features: &Features<'_>,
    defs: &GlobalDefs,
) -> Vec<String> {
    let mut args = nested.target(&s.requirement, s.is_typed, features, defs);
    args.extend(s.name.iter().map(|n| text("name", n)));
    args.extend(s.by.iter().map(|by| text("by", by)));
    args.extend(s.asserted.then(|| "assert".to_string()));
    let is_feature = |b: &&RequirementBinding| {
        let path = b.value.as_deref().unwrap_or_default();
        part.is_some_and(|p| b.total.is_some() || features.resolve(p, path).is_some())
    };
    let (bound, set): (Vec<_>, Vec<_>) = s.bindings.iter().partition(is_feature);
    if !bound.is_empty() {
        let bound: Vec<_> = bound
            .into_iter()
            .map(structure::requirement_binding)
            .collect();
        args.push(format!("bind({})", bound.join(", ")));
    }
    args.extend(set_values(set));
    args
}

/// `set(limit = "4.0")`: the values that `satisfy` gives to the attributes of the requirement.
pub(super) fn set_values<'a>(
    list: impl IntoIterator<Item = &'a RequirementBinding>,
) -> Option<String> {
    let entry =
        |b: &RequirementBinding| Some(text(&rust_name(&b.attribute).ok()?, b.value.as_deref()?));
    let set: Vec<_> = list.into_iter().filter_map(entry).collect();
    (!set.is_empty()).then(|| format!("set({})", set.join(", ")))
}

/// What the Rust form of a `satisfy` leaves out.
fn satisfy_gap(s: &SatisfyStmt, in_part: bool) -> Option<String> {
    s.bindings.iter().find_map(|b| match b.total {
        Some(_) if in_part => None,
        Some(_) => Some(format!(
            "a budget total for `{}` outside of a part",
            b.attribute
        )),
        None => rust_name(&b.attribute).err(),
    })
}

pub(super) fn report_satisfy_gaps<'a>(
    list: impl IntoIterator<Item = &'a SatisfyStmt>,
    owner: &str,
    in_part: bool,
    dropped: &mut Vec<RustDropped>,
    out: &mut String,
) {
    for s in list {
        if let Some(why) = satisfy_gap(s, in_part) {
            let what = ("satisfy_detail", s.requirement.as_str(), owner);
            drop_construct(what, Some(&why), dropped, out);
        }
    }
}

/// The arguments of `#[sysml::verify(..)]`.
pub(super) fn verify_args(
    v: &VerifyStmt,
    nested: &Nested<'_>,
    features: &Features<'_>,
    defs: &GlobalDefs,
) -> Vec<String> {
    let mut args = nested.target(&v.requirement, true, features, defs);
    args.extend(v.by.iter().map(|by| text("by", by)));
    args
}

/// `#[sysml::requirement]`: a definition.
/// The attributes for the subject, the constraints and the like, a line each.
fn statements(r: &RequirementDef, types: &Types) -> String {
    let quoted = structure::quoted;
    let subject = |s: &SubjectDecl| {
        let name = quoted(&s.name);
        format!("subject(name = {name}, ty = {})", types.rust(&s.type_name))
    };
    let involved = |(word, s): (&str, &SubjectDecl)| {
        let (name, ty) = (quoted(&s.name), quoted(&s.type_name));
        match s.name.is_empty() {
            true => format!("{word}(ty = {ty})"),
            false => format!("{word}(name = {name}, ty = {ty})"),
        }
    };
    let refines = |rf: &RefinementDependency| {
        let (client, supplier) = (quoted(&rf.client), quoted(&rf.supplier));
        format!("refines(client = {client}, supplier = {supplier})")
    };
    let (rationale, assumed) = (r.rationale.iter(), r.assume_constraints.iter());
    let all = rationale
        .map(|text| format!("rationale({})", quoted(text)))
        .chain(r.subject.iter().map(subject))
        .chain(r.involved.all().map(involved))
        .chain(assumed.map(|c| format!("assume_constraint({})", quoted(c))))
        .chain((r.require_constraints.iter()).map(|c| format!("require_constraint({})", quoted(c))))
        .chain(r.refinements.iter().map(refines));
    all.map(|line| format!("    #[sysml::{line}]\n")).collect()
}

pub(super) fn requirement_def(
    r: &RequirementDef,
    is_concern: bool,
    cx: &mut Context<'_, '_>,
    out: &mut String,
) {
    let enums = &cx.features.enums;
    let rname = to_pascal_ident(&r.name);
    let bodies = requirement_bodies(&r.nested_requirements, &rname, cx, out);
    emit_doc_comments(&r.doc, "    ", out);
    let mut args = Vec::new();
    args.extend(is_concern.then(|| "concern".to_string()));
    args.extend(r.is_abstract.then(|| "abstract".to_string()));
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
    emit_rust_specializes(&r.specializes, enums.types, out);
    match r.safety_goal.as_ref().map(safety::goal) {
        Some(Ok(line)) => drop(writeln!(out, "    {line}")),
        Some(Err(why)) => drop_construct(
            ("safety_metadata", "SafetyGoal", &r.name),
            Some(why),
            cx.dropped,
            out,
        ),
        None => {}
    }
    out.push_str(&statements(r, enums.types));
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    if r.attributes.is_empty() && r.nested_requirements.is_empty() {
        let _ = writeln!(out, "    pub struct {rname};\n");
        return;
    }
    let _ = writeln!(out, "    pub struct {rname} {{");
    let mut used = BTreeSet::new();
    for a in &r.attributes {
        emit_rust_attr_field(a, enums, &mut used, out);
    }
    for (i, n) in r.nested_requirements.iter().enumerate() {
        requirement_field(
            n,
            bodies.get(&i),
            &mut used,
            (cx.features, cx.global_defs),
            out,
        );
    }
    let _ = writeln!(out, "    }}\n");
}

/// `#[sysml::verification]`: a definition.
pub(super) fn verification(
    v: &VerificationDef,
    features: &Features<'_>,
    defs: &GlobalDefs,
    out: &mut String,
) {
    let name = to_pascal_ident(&v.name);
    emit_doc_comments(&v.doc, "    ", out);
    let _ = writeln!(out, "    #[sysml::verification]");
    if name != v.name {
        let _ = writeln!(out, "    #[sysml::{}]", text("name", &v.name));
    }
    subject(&v.subject, defs, out);
    let nested = Nested {
        list: &[],
        bodies: &BTreeMap::new(),
    };
    for v in &v.verifies {
        let args = verify_args(v, &nested, features, defs).join(", ");
        let _ = writeln!(out, "    #[sysml::verify({args})]");
    }
    if let Some(passes) = &v.pass_if {
        let passes = structure::quoted(passes);
        let _ = writeln!(out, "    #[sysml::pass_if({passes})]");
    }
    let _ = writeln!(out, "    #[derive(Debug, Clone, Default)]");
    let _ = writeln!(out, "    pub struct {name};\n");
}
