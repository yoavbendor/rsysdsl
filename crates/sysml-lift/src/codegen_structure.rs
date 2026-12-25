//! SysML structure as Rust: flows, bindings, nested definitions, part usages with bodies and
//! package attributes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use sysml_ir::names::last;

use sysml_ir::*;

use crate::codegen::{escape_rust_str, in_place, to_pascal_ident, to_snake_ident};
use crate::codegen_safety::Safety;
use crate::types::{join, Types};

/// How a part is written: a definition, or a struct that is a usage, with what goes beside it.
#[derive(Default)]
pub(crate) struct PartForm {
    /// The Rust name, when it is not the one made from the SysML name.
    pub rust_name: Option<String>,
    /// Arguments of `#[sysml::part(..)]` for a usage.
    pub args: Vec<String>,
    /// The struct with the body of each nested part that has one.
    pub bodies: BTreeMap<usize, String>,
    /// The action with the steps of each performed action that has some written in place.
    pub steps: BTreeMap<usize, String>,
    /// The struct with the body of each requirement that has more than attributes.
    pub requirements: BTreeMap<usize, String>,
    /// Further `#[sysml::..]` lines.
    pub lines: Vec<String>,
}

/// The arguments that make a struct a usage: `usage` in a package, `inline` in a part.
pub(crate) fn usage_args(form: &str, u: &PartUsage) -> Vec<String> {
    let mut args = vec![form.to_string()];
    let quoted = |key: &str, v: &str| format!("{key} = \"{}\"", escape_rust_str(v));
    args.extend(u.subsets.iter().map(|s| quoted("subsets", s)));
    args.extend(u.redefines.iter().map(|s| quoted("redefines", s)));
    if form == "inline" {
        return args; // the rest is on the field
    }
    args.extend(u.multiplicity.iter().map(|m| quoted("mult", &m.render())));
    if form != "usage" {
        return args; // the rest has no meaning for a snapshot
    }
    let flags = [
        (u.name.is_none(), "anonymous"),
        (u.is_ref, "ref"),
        (u.is_bare_ref, "bare_ref"),
        (u.is_ordered, "ordered"),
        (u.value_is_bound, "bound"),
    ];
    args.extend(flags.iter().filter(|f| f.0).map(|f| f.1.to_string()));
    args.extend(u.default_value.iter().map(|v| quoted("default", v)));
    args
}

/// The Rust names in use.
pub(crate) struct Taken {
    /// Those of the definitions, which any module can import.
    pub everywhere: BTreeSet<String>,
    /// The others of the module.
    pub here: BTreeSet<String>,
}

impl Taken {
    /// `want`, or that with a number, if it is taken. It is taken afterwards.
    pub fn free_name(&mut self, want: String) -> String {
        let mut name = want.clone();
        let mut n = 2;
        while self.everywhere.contains(&name) || !self.here.insert(name.clone()) {
            name = format!("{want}{n}");
            n += 1;
        }
        name
    }
}

/// Definitions by their [`Types::key`]. A key that two have is not found: which of them is meant is
/// not known, and a guess would be wrong without a word.
pub(crate) struct ByName<T>(BTreeMap<String, Option<T>>);

impl<T> Default for ByName<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T: Clone> ByName<T> {
    pub fn insert(&mut self, key: String, def: T) {
        let entry = self.0.entry(key);
        entry.and_modify(|d| *d = None).or_insert(Some(def));
    }

    pub fn find(&self, key: &str) -> Option<&T> {
        self.0.get(key)?.as_ref()
    }

    pub fn get(&self, key: &str) -> Option<T> {
        self.find(key).cloned()
    }

    pub fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }
}

/// The attributes and the bases of the definition with a key.
type Find<'a, 'f> = dyn Fn(&str) -> Option<(&'a [AttributeUsage], &'a [String])> + 'f;

/// The definitions a feature path goes through.
pub(crate) struct Features<'a> {
    pub types: &'a Types,
    pub enums: Enums<'a>,
    parts: ByName<&'a PartDef>,
    ports: ByName<&'a PortDef>,
    interfaces: ByName<&'a InterfaceDef>,
    metadata: ByName<&'a MetadataDef>,
    requirements: ByName<&'a RequirementDef>,
    pub safety: Safety<'a>,
}

/// Where a path has come to.
enum At<'a> {
    Part(&'a PartDef),
    /// A part with something of its own in braces.
    Body(Box<PartDef>),
    Port(&'a PortDef),
    End,
}

/// The field in Rust, where it leads, and its type.
type Step<'a> = (String, At<'a>, String);

/// A feature path in Rust, and the type at its end.
pub(crate) struct RustPath {
    pub path: String,
    pub ty: String,
}

fn is_many(m: &Option<Multiplicity>) -> bool {
    m.as_ref()
        .is_some_and(|m| m.upper == "*" || m.lower.is_some())
}

/// The enumerations of the packages of a model, each with its Rust path.
pub(crate) struct Enums<'a> {
    pub types: &'a Types,
    defs: ByName<(String, &'a EnumDef)>,
}

impl<'a> Enums<'a> {
    pub fn new(model: &'a Model, types: &'a Types) -> Self {
        let defs = ByName::default();
        let mut all = Self { types, defs };
        let packages = model.packages.iter();
        packages.for_each(|p| all.add(p, "crate", ""));
        all
    }

    fn add(&mut self, pkg: &'a Package, parent: &str, scope: &str) {
        let module = format!("{parent}::{}", to_snake_ident(&pkg.name));
        let scope = join(scope, &pkg.name);
        for m in &pkg.members {
            match m {
                PackageMember::EnumDef(e) => {
                    let path = format!("{module}::{}", to_pascal_ident(&e.name));
                    let key = self.types.own_key(&scope, &e.name);
                    self.defs.insert(key, (path, e));
                }
                PackageMember::Package(sub) => self.add(sub, &module, &scope),
                _ => {}
            }
        }
    }

    fn get(&self, ty: &str) -> Option<&(String, &'a EnumDef)> {
        self.defs.find(self.types.key(ty))
    }

    pub fn path(&self, ty: &str) -> Option<&str> {
        self.get(ty).map(|(path, _)| path.as_str())
    }

    /// `Level::full` as a Rust path.
    pub fn value(&self, ty: &str, literal: &str) -> Option<String> {
        let (path, def) = self.get(ty)?;
        let known = def.variants.iter().any(|v| v == literal);
        known.then(|| format!("{path}::{}", to_pascal_ident(literal)))
    }

    /// The Rust type of a lifted attribute.
    pub fn attribute_type(&self, a: &AttributeUsage) -> &str {
        let path = a.type_name.as_deref().and_then(|t| self.path(t));
        match a.type_name.as_deref().map(last) {
            Some("Boolean") => "bool",
            Some("String") => "String",
            _ if a.subsets.iter().any(|s| s.contains("ISQ::")) => "Quantity<f64>",
            // A number, with a note of its unit.
            Some("Real") => "f64",
            _ if a.unit.is_some() => "Quantity<f64>",
            Some("Integer" | "Natural") => "i64",
            _ => path.unwrap_or("f64"),
        }
    }
}

impl<'a> Features<'a> {
    pub fn new(model: &'a Model, types: &'a Types) -> Self {
        let mut all = Features {
            types,
            enums: Enums::new(model, types),
            parts: ByName::default(),
            ports: ByName::default(),
            interfaces: ByName::default(),
            metadata: ByName::default(),
            requirements: ByName::default(),
            safety: Safety::new(model, types),
        };
        model.packages.iter().for_each(|p| all.add(p, ""));
        all
    }

    fn add(&mut self, pkg: &'a Package, scope: &str) {
        let scope = join(scope, &pkg.name);
        let key = |name: &str| self.types.own_key(&scope, name);
        for m in &pkg.members {
            match m {
                PackageMember::PartDef(p) => self.parts.insert(key(&p.name), p),
                PackageMember::PortDef(p) => self.ports.insert(key(&p.name), p),
                PackageMember::InterfaceDef(d) => self.interfaces.insert(key(&d.name), d),
                PackageMember::MetadataDef(d) => self.metadata.insert(key(&d.name), d),
                PackageMember::RequirementDef(d) => self.requirements.insert(key(&d.name), d),
                PackageMember::Package(sub) => self.add(sub, &scope),
                _ => {}
            }
        }
    }

    /// `path` as fields of the Rust structs, if they have every step of it. A feature that a
    /// part only inherits is not a field.
    pub fn resolve(&self, owner: &PartDef, path: &str) -> Option<RustPath> {
        let mut at = At::Part(owner);
        let mut out: Vec<String> = Vec::new();
        let mut ty = String::new();
        for name in path.split('.').map(|s| s.trim().trim_matches('\'')) {
            let (field, next, t) = self.step(at, name)?;
            out.push(field);
            (at, ty) = (next, t);
        }
        Some(RustPath {
            path: out.join("."),
            ty,
        })
    }

    /// Whether a redefined feature is not a field of any Rust struct `p` specializes.
    pub fn hidden_redefinition(&self, p: &PartDef, redefines: &[String]) -> bool {
        let plain = |r: &&String| !r.contains("::") && !r.contains('.');
        let mut names = redefines.iter().filter(plain);
        !p.specializes.is_empty()
            && names.any(|r| !p.specializes.iter().any(|b| self.has_field(b, r, 0)))
    }

    /// The type of a port, from what it redefines if it does not say.
    pub fn port_type(&self, p: &PartDef, q: &PortUsage) -> Option<(String, bool)> {
        if !q.type_name.trim().is_empty() {
            return Some((q.type_name.clone(), q.conjugated));
        }
        let general = q.redefines.first().or(q.subsets.first())?;
        let own = p
            .ports
            .iter()
            .find(|o| o.name == *general && o.name != q.name);
        let own = own.filter(|o| !o.type_name.is_empty());
        own.map(|o| (o.type_name.clone(), o.conjugated))
            .or_else(|| self.inherited_port(p, last(general), 0))
    }

    fn inherited_port(&self, p: &PartDef, name: &str, depth: usize) -> Option<(String, bool)> {
        let bases = p.specializes.iter().filter(|_| depth < 32);
        bases
            .filter_map(|b| self.parts.get(self.types.key(b)))
            .find_map(|base| {
                let q = base.ports.iter().find(|q| q.name == name);
                q.filter(|q| !q.type_name.trim().is_empty())
                    .map(|q| (q.type_name.clone(), q.conjugated))
                    .or_else(|| self.inherited_port(base, name, depth + 1))
            })
    }

    fn has_field(&self, part: &str, name: &str, depth: usize) -> bool {
        let Some(p) = self.parts.get(self.types.key(part)).filter(|_| depth < 32) else {
            return false;
        };
        let part_name = |u: &PartUsage| u.name.as_deref() == Some(name);
        p.attributes.iter().any(|a| attribute_name(a) == Some(name))
            || p.parts.iter().any(part_name)
            || p.ports.iter().any(|q| q.name == name)
            || p.items.iter().any(|i| i.name == name)
            || p.requirements.iter().any(|r| r.name == name)
            || p.specializes
                .iter()
                .any(|b| self.has_field(b, name, depth + 1))
    }

    fn step<'s>(&self, at: At<'s>, name: &str) -> Option<Step<'s>>
    where
        'a: 's,
    {
        match at {
            At::Part(p) => self.step_in_part(p, name),
            At::Body(p) => self.step_in_part(&p, name),
            At::Port(p) => {
                let mut attributes = p.attributes.iter();
                if let Some(a) = attributes.find(|a| attribute_name(a) == Some(name)) {
                    return self.last_step(name, &format!("={}", self.enums.attribute_type(a)));
                }
                self.last_step(name, &p.items.iter().find(|i| i.name == name)?.type_name)
            }
            At::End => None,
        }
    }

    /// A step to a value, which has nothing inside.
    fn last_step(&self, name: &str, ty: &str) -> Option<Step<'a>> {
        let ty = self.types.key(ty).to_string();
        Some((to_snake_ident(name), At::End, ty))
    }

    fn step_in_part(&self, p: &PartDef, name: &str) -> Option<Step<'a>> {
        let mut attributes = p.attributes.iter();
        if let Some(a) = attributes.find(|a| attribute_name(a) == Some(name)) {
            return self.last_step(name, &format!("={}", self.enums.attribute_type(a)));
        }
        if let Some(i) = p.items.iter().find(|i| i.name == name) {
            let is_one = i.multiplicity.is_none();
            return is_one.then(|| self.last_step(name, &i.type_name))?;
        }
        let field = to_snake_ident(name);
        if let Some(q) = p.ports.iter().find(|q| q.name == name) {
            let at = self.ports.get(self.types.key(&q.type_name));
            let at = at.map_or(At::End, At::Port);
            return Some((field, at, format!("port {}", q.type_name)));
        }
        let u = p.parts.iter().find(|u| {
            let redefined = u.redefines.first().map(|r| r.as_str());
            u.name.as_deref().or(redefined).map(last) == Some(name)
        })?;
        let at = self.of_usage(u);
        let ty = u.type_names.first().cloned().unwrap_or_default();
        let index = if is_many(&u.multiplicity) { "[0]" } else { "" };
        Some((format!("{field}{index}"), at, format!("part {ty}")))
    }

    fn of_usage(&self, u: &PartUsage) -> At<'a> {
        if u.has_body() {
            return At::Body(Box::new(PartDef::of_usage(u, "")));
        }
        let ty = u.type_names.first();
        let ty = ty.map(|t| self.variation_base(t).unwrap_or(t));
        let def = ty.and_then(|t| self.parts.get(self.types.key(t)));
        def.map_or(At::End, At::Part)
    }

    /// What the choices of a variation have in common.
    pub fn variation_base(&self, ty: &str) -> Option<&'a str> {
        let def = self
            .parts
            .get(self.types.key(ty))
            .filter(|d| d.is_variation)?;
        def.specializes.first().map(String::as_str)
    }

    /// The end of a link: a checked field path, else the SysML path as text.
    pub fn end(&self, owner: &PartDef, path: &str) -> String {
        self.resolve(owner, path)
            .map_or_else(|| quoted(path), |r| r.path)
    }

    /// Rust takes a connection without a definition only between ports of one type. Of an end that
    /// is not a field nothing is known.
    pub fn are_like_ports(&self, owner: &PartDef, ends: [&str; 2]) -> bool {
        let [one, other] = ends.map(|end| self.resolve(owner, end));
        let (Some(one), Some(other)) = (one, other) else {
            return true;
        };
        // The type of a port, as `Self::step` gives it.
        let port = |ty: &str| Some(self.types.key(ty.strip_prefix("port ")?).to_string());
        match (port(&one.ty), port(&other.ty)) {
            (Some(one), Some(other)) => one == other || one.is_empty() || other.is_empty(),
            _ => false,
        }
    }

    /// Whether the port definition `ty`, or one that it specializes, has the attribute.
    pub fn port_has(&self, ty: &str, name: &str) -> bool {
        self.has_attribute(ty, name, 0, &|key| {
            let def = self.ports.get(key)?;
            Some((&def.attributes, &def.specializes))
        })
    }

    pub fn interface_has(&self, ty: Option<&str>, name: &str) -> bool {
        self.has_attribute(ty.unwrap_or_default(), name, 0, &|key| {
            let def = self.interfaces.get(key)?;
            Some((&def.attributes, &def.specializes))
        })
    }

    pub fn requirement_has(&self, ty: &str, name: &str) -> bool {
        self.has_attribute(ty, name, 0, &|key| {
            let def = self.requirements.get(key)?;
            Some((&def.attributes, &def.specializes))
        })
    }

    pub fn is_requirement_def(&self, ty: &str) -> bool {
        self.requirements.has(self.types.key(ty))
    }

    /// The type of metadata as Rust knows it: a definition of the model that has all the `values`.
    pub fn metadata(&self, m: &MetadataUsage) -> Option<String> {
        let find = |key: &str| {
            let def = self.metadata.get(key)?;
            Some((def.attributes.as_slice(), def.specializes.as_slice()))
        };
        let mut names = m.values.iter().map(|(name, _)| name);
        let is_known = self.metadata.has(self.types.key(&m.type_name))
            && names.all(|name| self.has_attribute(&m.type_name, name, 0, &find));
        is_known.then(|| self.types.rust(&m.type_name))
    }

    /// `find` gives the attributes and the bases of a definition.
    fn has_attribute(&self, ty: &str, name: &str, depth: usize, find: &Find<'a, '_>) -> bool {
        let def = find(self.types.key(ty)).filter(|_| depth < 32);
        def.is_some_and(|(attributes, bases)| {
            let mut bases = bases.iter();
            attributes.iter().any(|a| attribute_name(a) == Some(name))
                || bases.any(|b| self.has_attribute(b, name, depth + 1, find))
        })
    }

    /// `#[sysml::flows(..)]`
    pub fn flow(&self, owner: Option<&PartDef>, f: &FlowUsage) -> String {
        let mut args = Vec::new();
        args.extend(
            f.metadata
                .iter()
                .map(|m| format!("metadata = {}", quoted(m))),
        );
        args.extend(f.is_abstract.then(|| "abstract".to_string()));
        args.extend(f.name.iter().map(|n| format!("name = {}", quoted(n))));
        args.extend(f.type_name.iter().map(|t| format!("flow = {}", quoted(t))));
        let ends = f.from.as_deref().zip(f.to.as_deref());
        let checked = owner.zip(ends).and_then(|(o, (a, b))| {
            let (a, b) = (self.resolve(o, a)?, self.resolve(o, b)?);
            let ty = self.types.key(f.item_type.as_deref()?);
            (a.ty == ty && b.ty == ty).then(|| self.types.rust(ty))
        });
        if let Some(of) = &f.item_type {
            let of = checked.unwrap_or_else(|| quoted(of));
            args.push(format!("of = {of}"));
        }
        if let Some((from, to)) = ends {
            for (key, path) in [("from", from), ("to", to)] {
                let end = owner.map_or_else(|| quoted(path), |o| self.end(o, path));
                args.push(format!("{key} = {end}"));
                if !end.starts_with('"') {
                    args.push(format!("{key}_sysml = {}", quoted(path)));
                }
            }
        }
        let mult = f.multiplicity.iter().map(Multiplicity::render);
        args.extend(mult.map(|m| format!("mult = {}", quoted(&m))));
        args.extend(f.is_nonunique.then(|| "nonunique".to_string()));
        args.extend(f.subsets.iter().map(|s| format!("subsets = {}", quoted(s))));
        args.extend(f.doc.iter().map(|d| format!("doc = {}", quoted(d))));
        args.extend(in_place(&f.attributes, |_| true));
        format!("#[sysml::flows({})]", args.join(", "))
    }

    /// `#[sysml::allocate(..)]`
    pub fn allocate(&self, owner: &PartDef, a: &AllocationUsage) -> String {
        let name = a.name.iter().map(|n| format!("name = {}, ", quoted(n)));
        let doc = a.doc.iter().map(|d| format!(", doc = {}", quoted(d)));
        let ends = [("from", &a.from), ("to", &a.to)].map(|(key, path)| {
            let end = self.end(owner, path);
            match end.starts_with('"') {
                true => format!("{key} = {end}"),
                false => format!("{key} = {end}, {key}_sysml = {}", quoted(path)),
            }
        });
        format!(
            "#[sysml::allocate({}{}{})]",
            name.collect::<String>(),
            ends.join(", "),
            doc.collect::<String>()
        )
    }

    /// `#[sysml::bind(..)]`
    pub fn bind(&self, owner: &PartDef, b: &BindingUsage) -> String {
        let ends = self.resolve(owner, &b.lhs).zip(self.resolve(owner, &b.rhs));
        let name = b.name.iter().map(|n| format!(", name = {}", quoted(n)));
        let name: String = name.collect();
        match ends.filter(|(a, b)| a.ty == b.ty) {
            Some((one, other)) => format!(
                "#[sysml::bind({} = {}{name}, one_sysml = {}, other_sysml = {})]",
                one.path,
                other.path,
                quoted(&b.lhs),
                quoted(&b.rhs)
            ),
            None => format!(
                "#[sysml::bind({} = {}{name})]",
                quoted(&b.lhs),
                quoted(&b.rhs)
            ),
        }
    }
}

pub(crate) fn quoted(s: &str) -> String {
    format!("\"{}\"", escape_rust_str(s))
}

fn attribute_name(a: &AttributeUsage) -> Option<&str> {
    let redefined = a.redefines.first().map(|r| last(r));
    a.name.as_deref().or(redefined)
}

/// `limit = self.motor.rated_power` in the `bind(..)` of a `satisfy`.
pub(crate) fn requirement_binding(b: &RequirementBinding) -> String {
    let value = match (&b.total, &b.value) {
        (Some(role), _) => format!("budget({})", role.as_str()),
        (None, value) => {
            let path = value.as_deref().unwrap_or_default();
            let fields: Vec<String> = path.split('.').map(to_snake_ident).collect();
            format!("self.{}", fields.join("."))
        }
    };
    format!("{} = {value}", to_snake_ident(&b.attribute))
}

/// `#[sysml::attr(..)] pub const NAME: f64 = 5.0;`
pub(crate) fn constant(a: &AttributeUsage, attr: &str, taken: &mut Taken) -> String {
    let name = attribute_name(a).unwrap_or("value");
    let ident = taken.free_name(to_snake_ident(name).to_uppercase());
    let number = a.value.as_deref().map(|v| (v, v.parse::<f64>()));
    let (ty, value) = match (a.type_name.as_deref(), number) {
        (Some("Boolean"), Some((v @ ("true" | "false"), _))) => ("bool", v.to_string()),
        (Some("Integer" | "Natural"), Some((v, _))) if v.parse::<i64>().is_ok() => {
            ("i64", v.to_string())
        }
        (_, Some((_, Ok(x)))) => ("f64", format!("{x:?}")),
        _ => ("()", "()".to_string()),
    };
    let mut out = String::new();
    let _ = writeln!(out, "    {attr}\n    pub const {ident}: {ty} = {value};\n");
    out
}
