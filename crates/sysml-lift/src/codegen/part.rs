//! A part definition as a Rust struct.

use super::*;

/// `key = "value"`.
fn text(key: &str, value: &str) -> String {
    format!("{key} = \"{}\"", escape_rust_str(value))
}

fn is_many(u: &PartUsage) -> bool {
    let many = |m: &Multiplicity| m.upper == "*" || m.lower.is_some();
    u.multiplicity.as_ref().is_some_and(many)
}

/// The name of a part, or of the part that it redefines.
fn own_name(u: &PartUsage) -> &str {
    let redefined = u.redefines.first().map(String::as_str);
    u.name.as_deref().or(redefined).unwrap_or("part")
}

fn vec_if(many: bool, ty: String) -> String {
    match many {
        true => format!("Vec<{ty}>"),
        false => ty,
    }
}

/// Is this a feature or a product of a product line, that reaches the parts of the core as
/// `core.<path>`?
fn inherits_core(p: &PartDef) -> bool {
    let role = p.pl.as_ref().map(|m| m.role);
    matches!(
        role,
        Some(PlRole::Feature | PlRole::FeatureVariant | PlRole::Product)
    )
}

struct Writer<'a, 'm> {
    part: &'a PartDef,
    form: &'a PartForm,
    features: &'a Features<'m>,
    global_defs: &'a GlobalDefs,
    rust_name: String,
    /// Names of the fields so far.
    used: BTreeSet<String>,
    out: &'a mut String,
}

/// `inline_states` are the types of the states written in the part.
pub(super) fn emit_rust_part_def(
    part: &PartDef,
    inline_states: &[(String, String)],
    form: &PartForm,
    features: &Features<'_>,
    global_defs: &GlobalDefs,
    out: &mut String,
) {
    let rust_name = form.rust_name.clone();
    let mut w = Writer {
        part,
        form,
        features,
        global_defs,
        rust_name: rust_name.unwrap_or_else(|| to_pascal_ident(&part.name)),
        used: BTreeSet::new(),
        out,
    };
    w.head();
    w.performs();
    w.requirements();
    w.exhibits(inline_states);
    for c in &part.comments {
        emit_comment(c, "    ", w.out);
    }
    for r in &part.refinements {
        let args = [text("client", &r.client), text("supplier", &r.supplier)];
        w.attribute("refines", &args);
    }
    w.connections();
    w.structure();
}

impl Writer<'_, '_> {
    fn line(&mut self, line: impl std::fmt::Display) {
        let _ = writeln!(self.out, "    {line}");
    }

    /// `#[sysml::name(args)]`
    fn attribute(&mut self, name: &str, args: &[String]) {
        self.line(format_args!("#[sysml::{name}({})]", args.join(", ")));
    }

    fn type_as(&self, category: DefCategory, name: &str) -> String {
        rust_type_as(category, name, self.global_defs)
    }

    /// `#[sysml::part]`, its name and what it specializes.
    fn head(&mut self) {
        let p = self.part;
        emit_doc_comments(&p.doc, "    ", self.out);
        let role = p.pl.as_ref().map(|m| m.role);
        let abstract_by_role = matches!(
            role,
            Some(PlRole::Core | PlRole::Feature | PlRole::FeatureVariant)
        );
        let mut flags: Vec<&str> = self.form.args.iter().map(String::as_str).collect();
        flags.extend((p.is_abstract && !abstract_by_role).then_some("abstract"));
        flags.extend(p.is_individual.then_some("individual"));
        // Product-line role: the attribute supplies the specializations its role implies.
        let (role_attr, implied) = match &p.pl {
            Some(m) => rust_pl_attr(m, &p.specializes, &flags, self.global_defs),
            None => (None, 0),
        };
        match role_attr {
            Some(attr) => self.line(attr),
            None if flags.is_empty() => self.line("#[sysml::part]"),
            None => self.line(format_args!("#[sysml::part({})]", flags.join(", "))),
        }
        emit_rust_tbd_attrs(&p.tbd, "    ", self.out);
        if self.rust_name != p.name {
            self.line(format_args!("#[sysml::{}]", text("name", &p.name)));
        }
        if p.specializes.len() > implied {
            let bases = p.specializes.iter().skip(implied);
            let bases: Vec<_> = bases.map(|b| self.type_as(DefCategory::Part, b)).collect();
            self.attribute("specializes", &bases);
        }
        for line in &self.form.lines {
            let _ = writeln!(self.out, "    {line}");
        }
    }

    fn performs(&mut self) {
        for perform in &self.part.performs {
            if let (None, Some(path)) = (&perform.name, &perform.references) {
                let mut args = vec![format!("\"{}\"", escape_rust_str(path))];
                args.extend(perform.redefines.iter().map(|r| text("redefines", r)));
                self.attribute("perform", &args);
            }
            if let (Some(name), Some(action)) = (&perform.name, &perform.action_type) {
                let action = self.type_as(DefCategory::Action, action);
                let field = format!("{}: {action}", to_snake_ident(name));
                self.attribute("perform", &[field, text("name", name)]);
            }
        }
    }

    /// The requirements that the part satisfies and verifies.
    fn requirements(&mut self) {
        for s in &self.part.satisfies {
            let requirement = self.type_as(DefCategory::Requirement, &s.requirement);
            let mut args = vec![format!("req = {requirement}")];
            args.extend(s.by.iter().map(|by| text("by", by)));
            args.extend(s.asserted.then(|| "assert".to_string()));
            if !s.bindings.is_empty() {
                let bindings = s.bindings.iter().map(structure::requirement_binding);
                let bindings: Vec<String> = bindings.collect();
                args.push(format!("bind({})", bindings.join(", ")));
            }
            self.attribute("satisfy", &args);
        }
        for v in &self.part.verifies {
            let requirement = self.type_as(DefCategory::Requirement, &v.requirement);
            let mut args = vec![format!("req = {requirement}")];
            args.extend(v.by.iter().map(|by| text("by", by)));
            self.attribute("verify", &args);
        }
    }

    fn exhibits(&mut self, inline_states: &[(String, String)]) {
        for state in &self.part.exhibit_states {
            let name = text("name", &state.name);
            if let Some(ty) = &state.type_name {
                let ty = self.type_as(DefCategory::State, ty);
                self.attribute("exhibit", &[name, format!("state = {ty}")]);
            } else if let Some((_, ty)) = inline_states.iter().find(|(n, _)| *n == state.name) {
                let args = [name, format!("state = {ty}"), "inline".to_string()];
                self.attribute("exhibit", &args);
            }
        }
    }

    /// The end of a connection as a path in Rust.
    fn end(&self, path: &str) -> String {
        let p = self.part;
        if !inherits_core(p) {
            return self.features.end(p, path);
        }
        // A `Vec<T>` field stands for its first element.
        let is_vec = |u: &&PartUsage| is_many(u) && !u.type_names.is_empty();
        let vecs = p.parts.iter().filter(is_vec);
        let vecs = vecs.map(|u| to_snake_ident(own_name(u))).collect();
        let rust = sysml_chain_to_rust_chain_with_vecs(path, &vecs);
        let is_own = |root: &str| {
            let is_part = |u: &PartUsage| {
                u.name
                    .as_deref()
                    .or(u.redefines.first().map(|r| r.as_str()))
                    == Some(root)
            };
            p.parts.iter().any(is_part) || p.ports.iter().any(|q| q.name == root)
        };
        match path.split_once('.') {
            Some((root, _)) if !is_own(root) => format!("core.{rust}"),
            _ => rust,
        }
    }

    fn connections(&mut self) {
        for c in &self.part.connections {
            let (Some(from), Some(to)) = (&c.from, &c.to) else {
                continue;
            };
            let mut args = Vec::new();
            match (&c.type_name, c.kind == ConnectionKind::Interface) {
                (Some(ty), true) => {
                    let ty = rust_type_for_sysml(ty, self.global_defs);
                    args.push(format!("interface = {ty}"));
                }
                (None, true) => args.push(text("untyped", "interface")),
                (Some(ty), false) => args.push(text("connection", ty)),
                (None, false) => {}
            }
            args.extend(c.name.iter().map(|n| text("name", n)));
            args.push(format!("from = {}", self.end(from)));
            args.push(format!("to = {}", self.end(to)));
            args.push(text("from_sysml", from));
            args.push(text("to_sysml", to));
            args.extend(c.tbd.first().map(|m| text("tbd", &m.reason)));
            self.attribute("connect", &args);
        }
    }

    /// The struct itself.
    fn structure(&mut self) {
        let p = self.part;
        self.line("#[derive(Debug, Clone, Default)]");
        let is_empty = p.attributes.is_empty()
            && p.parts.is_empty()
            && p.ports.is_empty()
            && p.items.is_empty()
            && p.requirements.is_empty();
        if is_empty {
            self.line(format_args!("pub struct {};\n", self.rust_name.clone()));
            return;
        }
        self.line(format_args!("pub struct {} {{", self.rust_name.clone()));
        for a in &p.attributes {
            let args = match self.features.hidden_redefinition(p, &a.redefines) {
                true => "sysml_only, ",
                false => "",
            };
            emit_attr_field_with(a, args, &self.features.enums, &mut self.used, self.out);
        }
        for (i, part) in p.parts.iter().enumerate() {
            self.part_field(part, self.form.bodies.get(&i));
        }
        for port in &p.ports {
            self.port_field(port);
        }
        for item in &p.items {
            self.item_field(item);
        }
        for requirement in &p.requirements {
            self.requirement_field(requirement);
        }
        self.line("}\n");
    }

    /// One field: `#[sysml::kind(args)] pub name: ty`.
    fn field(
        &mut self,
        kind: &str,
        args: &[String],
        (name, ty): (&str, String),
        doc: &Option<String>,
        tbd: &[TbdMark],
    ) {
        let name = unique_ident(&to_snake_ident(name), &mut self.used);
        emit_doc_comments(doc, "        ", self.out);
        let _ = writeln!(self.out, "        #[sysml::{kind}({})]", args.join(", "));
        emit_rust_tbd_attrs(tbd, "        ", self.out);
        let _ = writeln!(self.out, "        pub {name}: {ty},");
    }

    /// `body` is the struct of a part that has a body.
    fn part_field(&mut self, u: &PartUsage, body: Option<&String>) {
        let mut args = vec![match &u.name {
            Some(name) => text("name", name),
            None => "anonymous".to_string(),
        }];
        args.extend(u.multiplicity.iter().map(|m| text("mult", &m.render())));
        let flags = [
            (u.is_ordered, "ordered"),
            (u.is_individual, "individual"),
            (u.is_ref, "ref"),
            (u.is_ref && u.is_bare_ref, "bare_ref"),
        ];
        args.extend(flags.iter().filter(|f| f.0).map(|f| f.1.to_string()));
        // With a body these are on its struct.
        if body.is_none() {
            args.extend(u.subsets.iter().map(|s| text("subsets", s)));
            args.extend(u.redefines.iter().map(|r| text("redefines", r)));
            if self.features.hidden_redefinition(self.part, &u.redefines) {
                args.push("sysml_only".to_string());
            }
        }
        if let Some(value) = &u.default_value {
            args.push(text("default", value));
            args.extend(u.value_is_bound.then(|| "bound".to_string()));
        }
        let ty = match body {
            Some(body) => {
                args.push("body".to_string());
                vec_if(is_many(u), body.clone())
            }
            None => self.part_type(u, &mut args),
        };
        self.field("part", &args, (own_name(u), ty), &u.doc, &u.tbd);
    }

    /// The Rust type of a part without a body; `args` gets what the type does not say.
    fn part_type(&self, u: &PartUsage, args: &mut Vec<String>) -> String {
        let Some(first) = u.type_names.first() else {
            args.extend(["untyped".to_string(), text("ty", "")]);
            return vec_if(is_many(u), "()".to_string());
        };
        let mut ty = self.type_as(DefCategory::Part, first);
        if let Some(common) = self.features.variation_base(first) {
            // A choice: the field has what all its variants share.
            args.push(format!("variation = {ty}"));
            ty = self.type_as(DefCategory::Part, common);
        } else if u.type_names.len() > 1 {
            args.push(text("ty", &u.type_names.join(", ")));
        } else if ty != *first {
            args.push(text("ty", first));
        }
        match !is_many(u) && ty == self.rust_name {
            true => format!("Box<{ty}>"),
            false => vec_if(is_many(u), ty),
        }
    }

    fn port_field(&mut self, port: &PortUsage) {
        let mut args = vec![text("name", &port.name)];
        args.extend(port.redefines.iter().map(|r| text("redefines", r)));
        args.extend(port.subsets.iter().map(|s| text("subsets", s)));
        args.extend(port.multiplicity.iter().map(|m| text("mult", &m.render())));
        let ty = match self.features.port_type(self.part, port) {
            None => {
                args.push("untyped".to_string());
                "()".to_string()
            }
            Some((ty, conjugated)) => {
                let ty = rust_type_for_sysml(&ty, self.global_defs);
                match conjugated {
                    true => format!("Conjugated<{ty}>"),
                    false => ty,
                }
            }
        };
        self.field("port", &args, (&port.name, ty), &port.doc, &port.tbd);
    }

    fn item_field(&mut self, item: &DirectedItem) {
        let mut args = vec![text("name", &item.name)];
        let ty = if item.type_name.trim().is_empty() {
            args.push("untyped".to_string());
            "()".to_string()
        } else {
            rust_type_for_sysml(&item.type_name, self.global_defs)
        };
        args.extend(item.subsets.iter().map(|s| text("subsets", s)));
        let ty = vec_if(item.multiplicity.is_some(), ty);
        self.field("item", &args, (&item.name, ty), &item.doc, &[]);
    }

    fn requirement_field(&mut self, r: &RequirementUsage) {
        let mut args = vec![text("name", &r.name)];
        args.extend(r.multiplicity.iter().map(|m| text("mult", &m.render())));
        args.extend(r.subsets.iter().map(|s| text("subsets", s)));
        let ty = r.type_name.as_deref();
        let ty = ty.map(|t| self.type_as(DefCategory::Requirement, t));
        let ty = vec_if(
            r.multiplicity.is_some(),
            ty.unwrap_or_else(|| "()".to_string()),
        );
        self.field("requirement_ref", &args, (&r.name, ty), &r.doc, &[]);
    }
}
