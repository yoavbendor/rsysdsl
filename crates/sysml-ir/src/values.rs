//! Values of Rust model objects as SysML, and back.
//!
//! A type declared with `values` (`#[sysml::part(values)]`, `#[sysml::port(values)]`,
//! `#[sysml::data]`, ...) is one definition used in both directions:
//!
//! - its SysML definition, with the defaults of the Rust `Default`,
//! - an object as a SysML usage ([`SysmlValue::write`]): only what differs from the default,
//! - a SysML usage as an object ([`SysmlValue::read`], from a resolved [`Feature`] tree),
//! - an object as Rust source ([`RustLiteral`]).
//!
//! Every field of such a type must say how it appears in SysML (or `#[sysml::skip = "why"]`), so
//! a new setting cannot be left out by mistake: the model does not compile.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::net::IpAddr;

use sysml_core::measures::{BitsPerSecond, Bytes, Hertz, Maker, Measure, Seconds};
use sysml_core::units::{convert, parse_unit};

pub use crate::index::Index;
use crate::{AttributeUsage, Formula, Multiplicity, PartDef, PartUsage, PortUsage, ValueKind};

// ---------------------------------------------------------------------------------------------
// The resolved value tree
// ---------------------------------------------------------------------------------------------

/// One resolved feature: its value (raw text and unit), its type, and its sub-features.
#[derive(Debug, Clone, Default)]
pub struct Feature {
    pub value: Option<(Formula, Option<String>)>,
    pub ty: Option<String>,
    pub is_port: bool,
    pub is_part: bool,
    pub is_collection: bool,
    /// Declared `[0..1]` and not given by anyone since.
    pub optional: bool,
    /// What the usage subsets, by simple name.
    pub subsets: Vec<String>,
    /// The feature it replaces when it has a name of its own (`port eth0 :>> eth`).
    pub renames: Option<String>,
    /// Position among its siblings, in declaration order.
    pub order: usize,
    /// The model itself gave the value by redefining a feature (not a library default, not a
    /// new attribute): if nothing reads it, the modeller should know.
    pub redefined: bool,
    /// Declared by a library.
    pub library: bool,
    pub used: Cell<bool>,
    pub kids: BTreeMap<String, Feature>,
}

impl Feature {
    pub fn overlay(&mut self, other: &Feature) {
        if other.value.is_some() {
            self.value = other.value.clone();
            self.redefined = other.redefined;
        }
        if other.ty.is_some() {
            self.ty = other.ty.clone();
        }
        self.is_port |= other.is_port;
        self.is_part |= other.is_part;
        self.is_collection |= other.is_collection;
        self.library |= other.library;
        self.optional = other.optional;
        if !other.subsets.is_empty() {
            self.subsets = other.subsets.clone();
        }
        if other.renames.is_some() {
            self.renames = other.renames.clone();
        }
        let mut new: Vec<(&String, &Feature)> = Vec::new();
        for (k, v) in &other.kids {
            match self.kids.get_mut(k) {
                Some(mine) => mine.overlay(v),
                None => new.push((k, v)),
            }
        }
        new.sort_by_key(|(_, v)| v.order);
        for (k, v) in new {
            let order = self.next_order();
            self.kids.insert(k.clone(), Feature { order, ..v.clone() });
        }
    }

    pub fn next_order(&self) -> usize {
        self.kids.values().map(|k| k.order + 1).max().unwrap_or(0)
    }

    /// The sub-feature `name`, creating it after its siblings.
    pub fn entry(&mut self, name: &str) -> &mut Feature {
        let order = self.next_order();
        self.kids
            .entry(name.to_string())
            .or_insert_with(|| Feature {
                order,
                ..Feature::default()
            })
    }

    pub fn get(&self, path: &str) -> Option<&Feature> {
        let mut cur = self;
        for seg in path.split('.') {
            cur = match cur.kids.get(seg) {
                Some(k) => k,
                None => cur
                    .kids
                    .values()
                    .find(|k| k.renames.as_deref() == Some(seg))?,
            };
        }
        Some(cur)
    }

    /// Gives the declared feature `path` a value. False when there is none, or when it belongs to
    /// an optional part that the model does not have or to the members of a collection.
    pub fn set(&mut self, path: &str, value: &str, unit: Option<&str>) -> bool {
        let mut cur = self;
        let mut segments = path.split('.').peekable();
        while let Some(seg) = segments.next() {
            let Some(kid) = cur.kids.get_mut(seg) else {
                return false;
            };
            if segments.peek().is_some() && (kid.optional || kid.is_collection && kid.is_port) {
                return false;
            }
            cur = kid;
        }
        cur.value = Some((value.into(), unit.map(str::to_string)));
        cur.optional = false;
        true
    }

    pub fn raw(&self, path: &str) -> Option<&str> {
        let f = self.get(path)?;
        f.used.set(true);
        f.value.as_ref().map(|(v, _)| v.as_str())
    }

    /// The paths, this one or below it, of library features that the model gives a value and
    /// nothing has read. A part of which nothing was read is one path.
    pub fn unused(&self, path: &str, out: &mut Vec<String>) {
        let mut below = Vec::new();
        for (k, v) in &self.kids {
            v.unused(&format!("{path}.{k}"), &mut below);
        }
        let own = self.library && self.redefined && self.value.is_some();
        if !self.used.get() && (own || !below.is_empty()) {
            out.push(path.to_string());
        } else {
            out.extend(below);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Units
// ---------------------------------------------------------------------------------------------

/// `value [unit]` in `want` (the unit a field is declared with). A value without a unit is
/// already in it. A field without a unit takes the number of the SI unit; for a size that of bytes.
pub fn in_unit(value: &str, unit: Option<&str>, want: Option<&str>) -> Result<f64, String> {
    let (num, unit) = match value.find('[') {
        Some(i) => (
            value[..i].trim(),
            Some(value[i + 1..].trim_end_matches(']').trim()),
        ),
        None => (value.trim(), unit.map(str::trim)),
    };
    let x: f64 = num
        .parse()
        .map_err(|_| format!("not a number: `{value}`"))?;
    let Some(unit) = unit.filter(|u| !u.is_empty()) else {
        return Ok(x);
    };
    let known = parse_unit(unit).ok_or_else(|| format!("unknown unit `{unit}` in `{value}`"))?;
    let want = match want {
        Some(want) => want,
        None if known.dim == parse_unit("B").unwrap().dim => "B",
        None => {
            return known.scale.map(|f| x * f).ok_or_else(|| {
                format!("`{value}` cannot be converted: write the number in the unit that is meant")
            })
        }
    };
    convert(x, unit, want).ok_or_else(|| format!("expected a value in [{want}], got [{unit}]"))
}

// ---------------------------------------------------------------------------------------------
// Declarations
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeatureKind {
    #[default]
    Attribute,
    Part,
    Port,
    /// A `ref` to a part defined elsewhere.
    Reference,
}

/// How a field appears in SysML.
#[derive(Debug, Clone, Default)]
pub struct Decl {
    /// Its SysML name; `a.b`: the attribute `b` of the part `a`.
    pub name: &'static str,
    pub kind: FeatureKind,
    /// The SysML type when it is not the Rust type's own.
    pub ty: Option<&'static str>,
    pub unit: Option<&'static str>,
    pub doc: Option<&'static str>,
    /// Upper multiplicity when it is not the Rust type's own.
    pub upper: Option<&'static str>,
}

/// The features written for one object, or declared by one definition.
#[derive(Debug, Clone, Default)]
pub struct Body {
    pub attributes: Vec<AttributeUsage>,
    pub parts: Vec<PartUsage>,
    pub ports: Vec<PortUsage>,
    /// Values that have no SysML form.
    pub problems: Vec<String>,
}

impl Body {
    pub fn is_empty(&self) -> bool {
        self.attributes.is_empty()
            && self.parts.is_empty()
            && self.ports.is_empty()
            && self.problems.is_empty()
    }

    pub fn append(&mut self, other: Body) {
        self.attributes.extend(other.attributes);
        self.parts.extend(other.parts);
        self.ports.extend(other.ports);
        self.problems.extend(other.problems);
    }

    /// Leaves out the members of lists: a model could not take one away that the definition has,
    /// so each object names its own.
    fn drop_members(&mut self) {
        fn below(p: &mut PartUsage) {
            p.attributes.retain(|a| a.subsets.is_empty());
            p.ports.retain(|x| x.subsets.is_empty());
            p.nested_parts.retain(|x| x.subsets.is_empty());
            p.nested_parts.iter_mut().for_each(below);
        }
        self.attributes.retain(|a| a.subsets.is_empty());
        self.ports.retain(|p| p.subsets.is_empty());
        self.parts.retain(|p| p.subsets.is_empty());
        self.parts.iter_mut().for_each(below);
    }

    /// Adds the features to a part definition, after those it has.
    pub fn extend_part_def(self, def: &mut PartDef) {
        def.attributes.extend(self.attributes);
        def.parts.extend(self.parts);
        def.ports.extend(self.ports);
    }

    /// Adds the features to a part usage.
    pub fn extend_part(self, part: &mut PartUsage) -> Vec<String> {
        part.attributes.extend(self.attributes);
        part.nested_parts.extend(self.parts);
        part.ports.extend(self.ports);
        self.problems
    }

    /// `attribute :>> name = value [unit];`
    pub fn set(&mut self, name: &str, value: String, unit: Option<&str>) {
        let (owner, name) = match name.rsplit_once('.') {
            Some((o, n)) => (Some(o), n),
            None => (None, name),
        };
        let a = AttributeUsage {
            redefines: vec![name.to_string()],
            value: Some(value.into()),
            unit: unit.map(str::to_string),
            ..AttributeUsage::default()
        };
        match owner {
            None => self.attributes.push(a),
            Some(o) => self.redefined_part(o).attributes.push(a),
        }
    }

    /// The part `:>> name` of this body, created when missing.
    fn redefined_part(&mut self, name: &str) -> &mut PartUsage {
        let at = self
            .parts
            .iter()
            .position(|p| p.redefines.iter().any(|r| r == name) && p.name.is_none());
        let at = at.unwrap_or_else(|| {
            self.parts.push(PartUsage {
                redefines: vec![name.to_string()],
                ..PartUsage::default()
            });
            self.parts.len() - 1
        });
        &mut self.parts[at]
    }

    /// Puts `inner` here as one feature: a redefinition of `d` (`name` empty or `d`'s own), or
    /// a member called `name` of the collection `d`.
    fn place(&mut self, d: &Decl, ty: &str, name: Option<&str>, member: bool, inner: Body) {
        let Body {
            attributes,
            parts,
            ports,
            problems,
        } = inner;
        self.problems
            .extend(problems.into_iter().map(|p| format!("{}.{p}", d.name)));
        let name = name.filter(|n| member || *n != d.name).map(str::to_string);
        let type_names = member.then(|| ty.to_string());
        let subsets: Vec<String> = member.then(|| d.name.to_string()).into_iter().collect();
        let redefines: Vec<String> = (!member).then(|| d.name.to_string()).into_iter().collect();
        match d.kind {
            FeatureKind::Attribute => {
                if !parts.is_empty() || !ports.is_empty() {
                    self.problems.push(format!(
                        "{}: an attribute cannot hold parts or ports",
                        d.name
                    ));
                }
                self.attributes.push(AttributeUsage {
                    name,
                    type_name: type_names,
                    subsets,
                    redefines,
                    nested_attributes: attributes,
                    ..AttributeUsage::default()
                });
            }
            FeatureKind::Part | FeatureKind::Reference => self.parts.push(PartUsage {
                name,
                type_names: type_names.into_iter().collect(),
                subsets,
                redefines,
                attributes,
                nested_parts: parts,
                ports,
                ..PartUsage::default()
            }),
            FeatureKind::Port => {
                if !parts.is_empty() || !ports.is_empty() {
                    self.problems
                        .push(format!("{}: a port cannot hold parts or ports", d.name));
                }
                self.ports.push(PortUsage {
                    name: name.unwrap_or_default(),
                    type_name: type_names.unwrap_or_default(),
                    type_is_inherited: false,
                    conjugated: false,
                    multiplicity: None,
                    redefines,
                    doc: None,
                    tbd: Vec::new(),
                    attributes,
                    subsets,
                });
            }
        }
    }

    /// Declares the feature `d` of type `ty`.
    fn declare(&mut self, d: &Decl, ty: &str, mult: Option<Multiplicity>, inner: Body) {
        let doc = d.doc.map(str::to_string);
        self.problems.extend(inner.problems);
        match d.kind {
            FeatureKind::Attribute => self.attributes.push(AttributeUsage {
                name: Some(d.name.into()),
                type_name: Some(ty.into()),
                multiplicity: mult,
                doc,
                nested_attributes: inner.attributes,
                ..AttributeUsage::default()
            }),
            FeatureKind::Part | FeatureKind::Reference => self.parts.push(PartUsage {
                is_ref: d.kind == FeatureKind::Reference,
                is_bare_ref: d.kind == FeatureKind::Reference,
                name: Some(d.name.into()),
                type_names: vec![ty.into()],
                multiplicity: mult,
                doc,
                attributes: inner.attributes,
                nested_parts: inner.parts,
                ports: inner.ports,
                ..PartUsage::default()
            }),
            FeatureKind::Port => self.ports.push(PortUsage {
                name: d.name.into(),
                type_name: ty.into(),
                type_is_inherited: false,
                conjugated: false,
                multiplicity: mult,
                redefines: Vec::new(),
                doc,
                tbd: Vec::new(),
                attributes: inner.attributes,
                subsets: Vec::new(),
            }),
        }
    }
}

fn optional() -> Option<Multiplicity> {
    Some(Multiplicity::new(Some("0"), "1"))
}

fn many(d: &Decl) -> Option<Multiplicity> {
    Some(match d.upper {
        Some(n) => Multiplicity::new(None::<String>, n),
        None => Multiplicity::new(Some("0"), "*"),
    })
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

/// What reading a model has found out so far.
pub struct Reader<'a> {
    /// `is_a(type, base)`: whether a definition is, or specializes, another.
    pub is_a: &'a dyn Fn(&str, &str) -> bool,
    /// The path of the element being read, for messages.
    pub path: String,
    pub warnings: Vec<String>,
    /// Values neither the model nor a library gave: the Rust default was used.
    pub defaulted: Vec<String>,
}

impl<'a> Reader<'a> {
    pub fn new(is_a: &'a dyn Fn(&str, &str) -> bool, path: &str) -> Self {
        Self {
            is_a,
            path: path.into(),
            warnings: Vec::new(),
            defaulted: Vec::new(),
        }
    }

    pub fn warn(&mut self, what: &str, why: &str) {
        self.warnings.push(format!("{}.{what}: {why}", self.path));
    }

    /// Runs `read` with the path one level deeper.
    pub fn within<T>(&mut self, name: &str, read: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.path.len();
        self.path.push('.');
        self.path.push_str(name);
        let out = read(self);
        self.path.truncate(outer);
        out
    }

    /// A new `T` from the features below `node`.
    pub fn object<T: SysmlStruct>(&mut self, name: &str, node: &Feature) -> T {
        let mut out = T::default();
        node.used.set(true);
        self.within(name, |r| out.read_features(node, r));
        out.set_usage_name(name);
        out
    }
}

/// A field's type as SysML: how it is declared, written and read.
pub trait SysmlValue: Sized {
    /// Its SysML type.
    const TYPE: &'static str;
    /// Its unit, when the Rust type says it.
    const UNIT: Option<&'static str> = None;

    /// What a new value holds before it is read.
    fn blank() -> Self;

    /// Declares the feature `d`; `default`: its value when a model says nothing.
    fn declare(default: Option<&Self>, d: &Decl, out: &mut Body);
    /// Writes the value unless it is `base`, what the model has without it.
    fn write(&self, base: Option<&Self>, d: &Decl, out: &mut Body);
    /// Reads the feature `d` of `owner`. `siblings`: the owner's other declared features.
    fn read(&mut self, owner: &Feature, d: &Decl, siblings: &[&str], r: &mut Reader);

    /// The same for a list of values: the text `(a, b)`, or one named member each.
    fn declare_list(default: &[Self], d: &Decl, out: &mut Body);
    fn write_list(items: &[Self], base: &[Self], d: &Decl, out: &mut Body);
    fn read_list(owner: &Feature, d: &Decl, siblings: &[&str], r: &mut Reader)
        -> Option<Vec<Self>>;
}

/// The items of a SysML list value `(a, "b, c")`: split on commas outside quotes. Each keeps its
/// quotes.
fn list_items(raw: &str) -> Vec<String> {
    let v = raw.trim();
    let v = v
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .unwrap_or(v);
    let (mut items, mut cur) = (Vec::new(), String::new());
    let (mut quoted, mut escaped) = (None, false);
    for ch in v.chars() {
        match ch {
            _ if escaped => {
                cur.push(ch);
                escaped = false;
            }
            '\\' if quoted.is_some() => {
                cur.push(ch);
                escaped = true;
            }
            '"' | '\'' => {
                match quoted {
                    Some(q) if q == ch => quoted = None,
                    None => quoted = Some(ch),
                    _ => {}
                }
                cur.push(ch);
            }
            ',' if quoted.is_none() => items.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    items.push(cur);
    items
        .into_iter()
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty())
        .collect()
}

/// A SysML string literal's text; other text as it is.
fn unquote(raw: &str) -> String {
    let t = raw.trim();
    let Some(inner) = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .filter(|_| t.len() >= 2)
    else {
        return t.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

pub fn quote(text: &str) -> String {
    let t = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", t.replace('\n', "\\n").replace('\t', "\\t"))
}

/// A value written as one SysML literal.
pub trait SysmlLiteral: Sized + PartialEq {
    const TYPE: &'static str;
    const UNIT: Option<&'static str> = None;
    /// Any value: what a new one holds until its literal is read.
    fn blank() -> Self;
    /// `Err`: the value has no SysML form.
    fn literal(&self) -> Result<String, String>;
    fn parse_literal(raw: &str, unit: Option<&str>, want: Option<&str>) -> Result<Self, String>;
}

/// The unit of a field of type `T`: the one the type has, or else the one the field declares.
/// Fails to compile when they differ.
pub const fn unit_of<T: SysmlValue>(declared: Option<&'static str>) -> Option<&'static str> {
    match (T::UNIT, declared) {
        (Some(own), Some(d)) if !crate::const_str_eq(own, d) => {
            panic!("the field declares another unit than its type has; leave out `unit = ..`")
        }
        (Some(own), _) => Some(own),
        (None, declared) => declared,
    }
}

fn type_of(d: &Decl, own: &'static str) -> &'static str {
    let quantity = d.unit.and_then(sysml_core::measures::quantity_type);
    d.ty.or(quantity).unwrap_or(own)
}

pub mod literal {
    //! [`SysmlValue`] for every [`SysmlLiteral`], called by the implementations below and by
    //! those `#[sysml::enum_def(values)]` writes.
    use super::*;

    fn text<T: SysmlLiteral>(v: &T, d: &Decl, out: &mut Body) -> Option<String> {
        v.literal()
            .map_err(|e| out.problems.push(format!("{}: {e}", d.name)))
            .ok()
    }

    pub fn declare<T: SysmlLiteral>(default: Option<&T>, d: &Decl, out: &mut Body) {
        if d.name.contains('.') {
            return; // the owner's own definition declares it
        }
        let value = default.and_then(|v| text(v, d, out));
        out.attributes.push(AttributeUsage {
            name: Some(d.name.into()),
            type_name: Some(type_of(d, T::TYPE).into()),
            multiplicity: if default.is_none() { optional() } else { None },
            value_kind: ValueKind::Default,
            unit: value.as_ref().and(d.unit).map(str::to_string),
            value: value.map(Into::into),
            doc: d.doc.map(str::to_string),
            ..AttributeUsage::default()
        });
    }

    pub fn write<T: SysmlLiteral>(v: &T, base: Option<&T>, d: &Decl, out: &mut Body) {
        if base != Some(v) {
            if let Some(t) = text(v, d, out) {
                out.set(d.name, t, d.unit);
            }
        }
    }

    pub fn read<T: SysmlLiteral>(v: &mut T, owner: &Feature, d: &Decl, r: &mut Reader) -> bool {
        let Some(f) = owner.get(d.name) else {
            r.defaulted.push(format!("{}.{}", r.path, d.name));
            return false;
        };
        f.used.set(true);
        let Some((raw, unit)) = &f.value else {
            r.defaulted.push(format!("{}.{}", r.path, d.name));
            return false;
        };
        if raw.trim() == "null" {
            return false;
        }
        match T::parse_literal(raw, unit.as_deref(), d.unit) {
            Ok(x) => {
                *v = x;
                true
            }
            Err(e) => {
                r.warn(d.name, &e);
                false
            }
        }
    }

    pub fn declare_list<T: SysmlLiteral>(default: &[T], d: &Decl, out: &mut Body) {
        if d.name.contains('.') {
            return;
        }
        let value = (!default.is_empty()).then(|| join(default, d, out));
        out.attributes.push(AttributeUsage {
            name: Some(d.name.into()),
            type_name: Some(type_of(d, T::TYPE).into()),
            multiplicity: many(d),
            value_kind: ValueKind::Default,
            value: value.map(Into::into),
            doc: d.doc.map(str::to_string),
            ..AttributeUsage::default()
        });
    }

    fn join<T: SysmlLiteral>(items: &[T], d: &Decl, out: &mut Body) -> String {
        let texts: Vec<String> = items.iter().filter_map(|i| text(i, d, out)).collect();
        match texts.as_slice() {
            [one] => one.clone(),
            _ => format!("({})", texts.join(", ")),
        }
    }

    pub fn write_list<T: SysmlLiteral>(items: &[T], base: &[T], d: &Decl, out: &mut Body) {
        if items != base {
            let t = join(items, d, out);
            out.set(d.name, t, None);
        }
    }

    pub fn read_list<T: SysmlLiteral>(owner: &Feature, d: &Decl, r: &mut Reader) -> Option<Vec<T>> {
        let f = owner.get(d.name)?;
        f.used.set(true);
        let (raw, unit) = f.value.as_ref()?;
        let mut out = Vec::new();
        for item in list_items(raw) {
            match T::parse_literal(&item, unit.as_deref(), d.unit) {
                Ok(x) => out.push(x),
                Err(e) => r.warn(d.name, &format!("{e}; ignored")),
            }
        }
        Some(out)
    }
}

/// [`SysmlValue`] for literals: one line per type instead of a blanket implementation, which
/// would clash with that for the structs of other crates.
#[macro_export]
macro_rules! sysml_literal_value {
    ($ty:ty) => {
        impl $crate::values::SysmlValue for $ty {
            const TYPE: &'static str = <$ty as $crate::values::SysmlLiteral>::TYPE;
            const UNIT: Option<&'static str> = <$ty as $crate::values::SysmlLiteral>::UNIT;
            fn blank() -> Self {
                <$ty as $crate::values::SysmlLiteral>::blank()
            }
            fn declare(
                default: Option<&Self>,
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::literal::declare(default, d, out)
            }
            fn write(
                &self,
                base: Option<&Self>,
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::literal::write(self, base, d, out)
            }
            fn read(
                &mut self,
                owner: &$crate::values::Feature,
                d: &$crate::values::Decl,
                _: &[&str],
                r: &mut $crate::values::Reader,
            ) {
                $crate::values::literal::read(self, owner, d, r);
            }
            fn declare_list(
                default: &[Self],
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::literal::declare_list(default, d, out)
            }
            fn write_list(
                items: &[Self],
                base: &[Self],
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::literal::write_list(items, base, d, out)
            }
            fn read_list(
                owner: &$crate::values::Feature,
                d: &$crate::values::Decl,
                _: &[&str],
                r: &mut $crate::values::Reader,
            ) -> Option<Vec<Self>> {
                $crate::values::literal::read_list(owner, d, r)
            }
        }
    };
}

macro_rules! ints {
    ($sysml:literal: $($ty:ty),*) => {$(
        impl SysmlLiteral for $ty {
            const TYPE: &'static str = $sysml;
            fn blank() -> Self {
                0
            }
            fn literal(&self) -> Result<String, String> {
                Ok(self.to_string())
            }
            fn parse_literal(raw: &str, unit: Option<&str>, want: Option<&str>) -> Result<Self, String> {
                if let (Ok(x), None) = (raw.trim().parse::<$ty>(), unit) {
                    return Ok(x); // exact, also beyond 2^53
                }
                let x = in_unit(raw, unit, want)?;
                if x.fract() != 0.0 || x < <$ty>::MIN as f64 || x > <$ty>::MAX as f64 {
                    return Err(format!(
                        "`{raw}` is not a whole number from {} to {}", <$ty>::MIN, <$ty>::MAX
                    ));
                }
                Ok(x as $ty)
            }
        }
        sysml_literal_value!($ty);
        impl RustLiteral for $ty {
            fn rust(&self) -> String {
                self.to_string()
            }
        }
    )*};
}
ints!("Natural": u8, u16, u32, u64, usize);
ints!("Integer": i8, i16, i32, i64);

macro_rules! floats {
    ($($ty:ty),*) => {$(
        impl SysmlLiteral for $ty {
            const TYPE: &'static str = "Real";
            fn blank() -> Self {
                0.0
            }
            fn literal(&self) -> Result<String, String> {
                match self.is_finite() {
                    // Rust's shortest form reads back exactly.
                    true => Ok(format!("{self:?}").replace('e', "E")),
                    false => Err(format!("{self} is not a number SysML can write")),
                }
            }
            fn parse_literal(raw: &str, unit: Option<&str>, want: Option<&str>) -> Result<Self, String> {
                in_unit(raw, unit, want).map(|x| x as $ty)
            }
        }
        sysml_literal_value!($ty);
        impl RustLiteral for $ty {
            fn rust(&self) -> String {
                if self.is_finite() {
                    format!("{self:?}")
                } else if self.is_nan() {
                    concat!(stringify!($ty), "::NAN").into()
                } else if *self > 0.0 {
                    concat!(stringify!($ty), "::INFINITY").into()
                } else {
                    concat!(stringify!($ty), "::NEG_INFINITY").into()
                }
            }
        }
    )*};
}
floats!(f64, f32);

/// Numbers that say their unit ([`sysml_core::measures`]).
macro_rules! measures {
    ($($ty:ident),*) => {$(
        impl SysmlLiteral for $ty {
            const TYPE: &'static str = "Real";
            const UNIT: Option<&'static str> = Some(<$ty as Measure>::UNIT);
            fn blank() -> Self {
                $ty(0.0)
            }
            fn literal(&self) -> Result<String, String> {
                self.0.literal()
            }
            fn parse_literal(raw: &str, unit: Option<&str>, want: Option<&str>) -> Result<Self, String> {
                in_unit(raw, unit, want).map($ty)
            }
        }
        sysml_literal_value!($ty);
        impl RustLiteral for $ty {
            fn rust(&self) -> String {
                measure_rust(*self, stringify!($ty))
            }
        }
    )*};
}
measures!(Seconds, BitsPerSecond, Bytes, Hertz);

/// `us(5.0)`, `gbps(2.5)`: with the function that leaves a short number from 1 to 1000 and gives
/// exactly the same value. `Seconds(12.0)` when there is none, or none is needed.
fn measure_rust<M: Measure + PartialEq>(m: M, ty: &str) -> String {
    let handy = |n: f64| (1.0..1000.0).contains(&n.abs());
    let short = |(name, make): &Maker<M>| {
        let n = (m.value() / make(1.0).value() * 1000.0).round() / 1000.0;
        let text = format!("{n:?}");
        (handy(n) && text.len() <= 6 && make(n) == m).then(|| format!("{name}({text})"))
    };
    (!handy(m.value()))
        .then(|| M::MAKERS.iter().find_map(short))
        .flatten()
        .unwrap_or_else(|| format!("{ty}({})", m.value().rust()))
}

impl SysmlLiteral for bool {
    const TYPE: &'static str = "Boolean";
    fn blank() -> Self {
        false
    }
    fn literal(&self) -> Result<String, String> {
        Ok(self.to_string())
    }
    fn parse_literal(raw: &str, _: Option<&str>, _: Option<&str>) -> Result<Self, String> {
        match raw.trim() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("`{raw}` is neither true nor false")),
        }
    }
}
sysml_literal_value!(bool);

impl SysmlLiteral for String {
    const TYPE: &'static str = "String";
    fn blank() -> Self {
        String::new()
    }
    fn literal(&self) -> Result<String, String> {
        Ok(quote(self))
    }
    fn parse_literal(raw: &str, _: Option<&str>, _: Option<&str>) -> Result<Self, String> {
        Ok(unquote(raw))
    }
}
sysml_literal_value!(String);

impl SysmlLiteral for IpAddr {
    const TYPE: &'static str = "String";
    fn blank() -> Self {
        IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    }
    fn literal(&self) -> Result<String, String> {
        Ok(quote(&self.to_string()))
    }
    fn parse_literal(raw: &str, _: Option<&str>, _: Option<&str>) -> Result<Self, String> {
        let t = unquote(raw);
        t.parse()
            .map_err(|_| format!("`{t}` is not an IP address; derived instead"))
    }
}
sysml_literal_value!(IpAddr);

/// The number of a quantity in the unit of its field. One that is no such value is a problem.
fn in_field_unit(q: &crate::Quantity<f64>, d: &Decl, out: &mut Body) -> Option<f64> {
    let Some(want) = d.unit.filter(|_| !q.unit.is_empty()) else {
        return Some(q.value);
    };
    let value = convert(q.value, q.unit, want);
    if value.is_none() {
        out.problems
            .push(format!("{}: {q} is not a value in [{want}]", d.name));
    }
    value
}

/// `Quantity` takes the unit of its field when read, so it goes through the plain number.
impl SysmlValue for crate::Quantity<f64> {
    const TYPE: &'static str = "Real";
    fn blank() -> Self {
        Self::default()
    }
    fn declare(default: Option<&Self>, d: &Decl, out: &mut Body) {
        let value = default.and_then(|q| in_field_unit(q, d, out));
        literal::declare(value.as_ref(), d, out)
    }
    fn write(&self, base: Option<&Self>, d: &Decl, out: &mut Body) {
        // That a default has no such value is said where it is declared.
        let base = base.and_then(|q| in_field_unit(q, d, &mut Body::default()));
        if let Some(value) = in_field_unit(self, d, out) {
            literal::write(&value, base.as_ref(), d, out)
        }
    }
    fn read(&mut self, owner: &Feature, d: &Decl, _: &[&str], r: &mut Reader) {
        literal::read(&mut self.value, owner, d, r);
        if let Some(u) = d.unit {
            self.unit = u;
        }
    }
    fn declare_list(default: &[Self], d: &Decl, out: &mut Body) {
        let values: Vec<f64> = default
            .iter()
            .filter_map(|q| in_field_unit(q, d, out))
            .collect();
        literal::declare_list(&values, d, out)
    }
    fn write_list(items: &[Self], base: &[Self], d: &Decl, out: &mut Body) {
        let plain = |xs: &[Self], out: &mut Body| -> Vec<f64> {
            xs.iter().filter_map(|q| in_field_unit(q, d, out)).collect()
        };
        let base = plain(base, &mut Body::default());
        literal::write_list(&plain(items, out), &base, d, out)
    }
    fn read_list(owner: &Feature, d: &Decl, _: &[&str], r: &mut Reader) -> Option<Vec<Self>> {
        let xs: Vec<f64> = literal::read_list(owner, d, r)?;
        let unit = d.unit.unwrap_or("");
        Some(
            xs.into_iter()
                .map(|value| crate::Quantity { value, unit })
                .collect(),
        )
    }
}

impl<T: SysmlValue> SysmlValue for Option<T> {
    const TYPE: &'static str = T::TYPE;
    const UNIT: Option<&'static str> = T::UNIT;
    fn blank() -> Self {
        None
    }
    fn declare(default: Option<&Self>, d: &Decl, out: &mut Body) {
        T::declare(default.and_then(Option::as_ref), d, out)
    }
    fn write(&self, base: Option<&Self>, d: &Decl, out: &mut Body) {
        match (self, base.and_then(Option::as_ref)) {
            (Some(v), base) => v.write(base, d, out),
            (None, Some(_)) => out.set(d.name, "null".into(), None),
            (None, None) => {}
        }
    }
    fn read(&mut self, owner: &Feature, d: &Decl, siblings: &[&str], r: &mut Reader) {
        let f = owner
            .get(d.name)
            .filter(|f| !f.optional && (d.kind == FeatureKind::Attribute || !f.is_collection));
        // `part cpu : SwitchManagement`: the optional part under a name of the model's own.
        let mut own = match d.kind {
            FeatureKind::Attribute => Vec::new(),
            _ => T::read_list(owner, d, siblings, r).unwrap_or_default(),
        };
        if own.len() + usize::from(f.is_some()) > 1 {
            let ty = d.ty.unwrap_or(T::TYPE);
            r.warn(d.name, &format!("more than one {ty} part; using the first"));
        }
        let Some(f) = f else {
            if !own.is_empty() {
                *self = Some(own.swap_remove(0));
            }
            return;
        };
        f.used.set(true);
        if f.value.as_ref().is_some_and(|(v, _)| v.trim() == "null") {
            *self = None;
        } else if d.kind != FeatureKind::Attribute || f.value.is_some() || !f.kids.is_empty() {
            let warned = r.warnings.len();
            let mut v = self.take().unwrap_or_else(T::blank);
            v.read(owner, d, siblings, r);
            // A literal that could not be read is no value.
            *self = (r.warnings.len() == warned || !f.kids.is_empty()).then_some(v);
        }
    }
    fn declare_list(_: &[Self], d: &Decl, out: &mut Body) {
        T::declare_list(&[], d, out)
    }
    fn write_list(items: &[Self], _: &[Self], d: &Decl, out: &mut Body) {
        if items.iter().any(Option::is_some) {
            out.problems
                .push(format!("{}: a list with gaps has no SysML form", d.name));
        }
    }
    fn read_list(_: &Feature, _: &Decl, _: &[&str], _: &mut Reader) -> Option<Vec<Self>> {
        None
    }
}

impl<T: SysmlValue> SysmlValue for Vec<T> {
    const TYPE: &'static str = T::TYPE;
    const UNIT: Option<&'static str> = T::UNIT;
    fn blank() -> Self {
        Vec::new()
    }
    fn declare(default: Option<&Self>, d: &Decl, out: &mut Body) {
        T::declare_list(default.map_or(&[], Vec::as_slice), d, out)
    }
    fn write(&self, base: Option<&Self>, d: &Decl, out: &mut Body) {
        T::write_list(self, base.map_or(&[], Vec::as_slice), d, out)
    }
    fn read(&mut self, owner: &Feature, d: &Decl, siblings: &[&str], r: &mut Reader) {
        if let Some(items) = T::read_list(owner, d, siblings, r) {
            *self = items;
        }
    }
    fn declare_list(_: &[Self], d: &Decl, out: &mut Body) {
        out.problems.push(format!("{}: a list of lists", d.name))
    }
    fn write_list(_: &[Self], _: &[Self], d: &Decl, out: &mut Body) {
        out.problems.push(format!("{}: a list of lists", d.name))
    }
    fn read_list(_: &Feature, _: &Decl, _: &[&str], _: &mut Reader) -> Option<Vec<Self>> {
        None
    }
}

impl<T: SysmlValue + Copy + PartialEq, const N: usize> SysmlValue for [T; N] {
    const TYPE: &'static str = T::TYPE;
    const UNIT: Option<&'static str> = T::UNIT;
    fn blank() -> Self {
        [T::blank(); N]
    }
    fn declare(default: Option<&Self>, d: &Decl, out: &mut Body) {
        let n = match default {
            Some(_) => N.to_string(),
            None => format!("0..{N}"),
        };
        let at = out.attributes.len();
        T::declare_list(default.map_or(&[], |a| a.as_slice()), d, out);
        if let Some(a) = out.attributes.get_mut(at) {
            a.multiplicity = Some(match n.split_once("..") {
                Some((l, u)) => Multiplicity::new(Some(l), u),
                None => Multiplicity::new(None::<String>, n),
            });
        }
    }
    fn write(&self, base: Option<&Self>, d: &Decl, out: &mut Body) {
        T::write_list(self, base.map_or(&[], |a| a.as_slice()), d, out)
    }
    fn read(&mut self, owner: &Feature, d: &Decl, siblings: &[&str], r: &mut Reader) {
        if let Some(items) = T::read_list(owner, d, siblings, r) {
            match <[T; N]>::try_from(items) {
                Ok(a) => *self = a,
                Err(v) => r.warn(d.name, &format!("expected {N} values, got {}", v.len())),
            }
        }
    }
    fn declare_list(_: &[Self], d: &Decl, out: &mut Body) {
        out.problems.push(format!("{}: a list of lists", d.name))
    }
    fn write_list(_: &[Self], _: &[Self], d: &Decl, out: &mut Body) {
        out.problems.push(format!("{}: a list of lists", d.name))
    }
    fn read_list(_: &Feature, _: &Decl, _: &[&str], _: &mut Reader) -> Option<Vec<Self>> {
        None
    }
}

// ---------------------------------------------------------------------------------------------
// References
// ---------------------------------------------------------------------------------------------

/// The paths a reference field names (`ecu1.clock`).
pub trait Referenced {
    const MANY: bool;
    fn paths(&self) -> Vec<String>;
    fn from_paths(paths: Vec<String>) -> Self;
}
/// Empty: nothing is named.
impl Referenced for String {
    const MANY: bool = false;
    fn paths(&self) -> Vec<String> {
        Some(self.clone())
            .filter(|p| !p.is_empty())
            .into_iter()
            .collect()
    }
    fn from_paths(paths: Vec<String>) -> Self {
        paths.into_iter().next().unwrap_or_default()
    }
}
impl Referenced for Option<String> {
    const MANY: bool = false;
    fn paths(&self) -> Vec<String> {
        self.iter().cloned().collect()
    }
    fn from_paths(paths: Vec<String>) -> Self {
        paths.into_iter().next()
    }
}
impl Referenced for Vec<String> {
    const MANY: bool = true;
    fn paths(&self) -> Vec<String> {
        self.clone()
    }
    fn from_paths(paths: Vec<String>) -> Self {
        paths
    }
}

pub mod reference {
    //! Fields marked `#[sysml::reference(ty = "..")]`.
    use super::*;
    use crate::names::{escape_path, unescape_path};

    pub fn declare<T: Referenced>(d: &Decl, out: &mut Body) {
        let mult = if T::MANY { many(d) } else { optional() };
        out.declare(d, d.ty.unwrap_or("Part"), mult, Body::default());
    }

    /// `ref :>> name = path;`
    pub fn write<T: Referenced + PartialEq>(v: &T, base: &T, d: &Decl, out: &mut Body) {
        if v == base {
            return;
        }
        let paths: Vec<String> = v.paths().iter().map(|p| escape_path(p)).collect();
        let value = match paths.as_slice() {
            [] => "null".to_string(),
            [one] => one.clone(),
            _ => format!("({})", paths.join(", ")),
        };
        out.parts.push(PartUsage {
            is_ref: true,
            is_bare_ref: true,
            redefines: vec![d.name.into()],
            default_value: Some(value.into()),
            value_is_bound: true,
            ..PartUsage::default()
        });
    }

    pub fn read<T: Referenced>(v: &mut T, owner: &Feature, d: &Decl) {
        let Some(raw) = owner.raw(d.name) else { return };
        *v = T::from_paths(match raw.trim() {
            "null" => Vec::new(),
            raw => list_items(raw).iter().map(|p| unescape_path(p)).collect(),
        });
    }
}

// ---------------------------------------------------------------------------------------------
// Structured values
// ---------------------------------------------------------------------------------------------

/// A type declared with `values`: written by the `#[sysml::*]` macros.
pub trait SysmlStruct: Sized + Default + PartialEq {
    const TYPE: &'static str;
    /// The features of the definition itself, with their defaults.
    fn declare_features(out: &mut Body);
    /// The features that differ from `base`.
    fn write_features(&self, base: &Self, out: &mut Body);
    fn read_features(&mut self, node: &Feature, r: &mut Reader);
    /// The field that holds the usage's own name, if there is one.
    fn usage_name(&self) -> Option<&str> {
        None
    }
    fn set_usage_name(&mut self, _name: &str) {}
}

pub mod structured {
    //! [`SysmlValue`] for every [`SysmlStruct`].
    use super::*;

    pub fn declare<T: SysmlStruct>(default: Option<&T>, d: &Decl, out: &mut Body) {
        let mut inner = Body::default();
        if let Some(v) = default {
            v.write_features(&T::default(), &mut inner);
            inner.drop_members();
            // What a definition gives its features is a default a model may change.
            inner.attributes.iter_mut().for_each(as_default);
        }
        let mult = if default.is_none() { optional() } else { None };
        out.declare(d, d.ty.unwrap_or(T::TYPE), mult, inner);
    }

    fn as_default(a: &mut AttributeUsage) {
        a.value_kind = ValueKind::Default;
        a.nested_attributes.iter_mut().for_each(as_default);
    }

    pub fn write<T: SysmlStruct>(v: &T, base: Option<&T>, d: &Decl, out: &mut Body) {
        let mut inner = Body::default();
        match base {
            Some(b) => v.write_features(b, &mut inner),
            None => v.write_features(&T::default(), &mut inner),
        }
        let renamed = v.usage_name().is_some_and(|n| n != d.name);
        if base.is_none() || renamed || !inner.is_empty() {
            out.place(d, d.ty.unwrap_or(T::TYPE), v.usage_name(), false, inner);
        }
    }

    pub fn read<T: SysmlStruct>(v: &mut T, owner: &Feature, d: &Decl, r: &mut Reader) {
        let Some(f) = owner.get(d.name) else {
            r.defaulted.push(format!("{}.{}", r.path, d.name));
            return;
        };
        f.used.set(true);
        r.within(d.name, |r| v.read_features(f, r));
        let own = owner
            .kids
            .iter()
            .find(|(_, k)| k.renames.as_deref() == Some(d.name));
        v.set_usage_name(own.map_or(d.name, |(k, _)| k));
    }

    pub fn declare_list<T: SysmlStruct>(d: &Decl, out: &mut Body) {
        out.declare(d, d.ty.unwrap_or(T::TYPE), many(d), Body::default());
    }

    pub fn write_list<T: SysmlStruct>(items: &[T], d: &Decl, out: &mut Body) {
        for (i, v) in items.iter().enumerate() {
            let mut inner = Body::default();
            v.write_features(&T::default(), &mut inner);
            let numbered = format!("{}{}", d.name, i + 1);
            let name = v
                .usage_name()
                .filter(|n| !n.is_empty())
                .unwrap_or(&numbered);
            out.place(d, d.ty.unwrap_or(T::TYPE), Some(name), true, inner);
        }
    }

    /// The members of the collection `d`: the features that subset it, and those of its type
    /// that belong to no other declared feature.
    pub fn read_list<T: SysmlStruct>(
        owner: &Feature,
        d: &Decl,
        siblings: &[&str],
        r: &mut Reader,
    ) -> Option<Vec<T>> {
        let ty = d.ty.unwrap_or(T::TYPE);
        let is_a = r.is_a;
        let mine = |name: &str, f: &Feature| {
            let kind = match d.kind {
                FeatureKind::Attribute => !f.is_part && !f.is_port,
                FeatureKind::Part => f.is_part,
                FeatureKind::Port => f.is_port,
                FeatureKind::Reference => false,
            };
            let other = |n: &str| siblings.contains(&n);
            kind && !f.is_collection
                && !other(name)
                && !f.renames.as_deref().is_some_and(other)
                && match f.subsets.is_empty() {
                    true => f.ty.as_deref().is_some_and(|t| is_a(t, ty)),
                    false => f.subsets.iter().any(|s| s == d.name),
                }
        };
        let mut found: Vec<(&String, &Feature)> =
            owner.kids.iter().filter(|(k, f)| mine(k, f)).collect();
        found.sort_by_key(|(_, f)| f.order);
        Some(
            found
                .into_iter()
                .map(|(k, f)| {
                    f.used.set(true);
                    r.object(k, f)
                })
                .collect(),
        )
    }
}

/// [`SysmlValue`] for a [`SysmlStruct`]; the macros write this line.
#[macro_export]
macro_rules! sysml_struct_value {
    ($ty:ty) => {
        impl $crate::values::SysmlValue for $ty {
            const TYPE: &'static str = <$ty as $crate::values::SysmlStruct>::TYPE;
            fn blank() -> Self {
                Self::default()
            }
            fn declare(
                default: Option<&Self>,
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::structured::declare(default, d, out)
            }
            fn write(
                &self,
                base: Option<&Self>,
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::structured::write(self, base, d, out)
            }
            fn read(
                &mut self,
                owner: &$crate::values::Feature,
                d: &$crate::values::Decl,
                _: &[&str],
                r: &mut $crate::values::Reader,
            ) {
                $crate::values::structured::read(self, owner, d, r)
            }
            fn declare_list(_: &[Self], d: &$crate::values::Decl, out: &mut $crate::values::Body) {
                $crate::values::structured::declare_list::<Self>(d, out)
            }
            /// Also when they are the default ones: the definition does not declare members.
            fn write_list(
                items: &[Self],
                _: &[Self],
                d: &$crate::values::Decl,
                out: &mut $crate::values::Body,
            ) {
                $crate::values::structured::write_list(items, d, out)
            }
            fn read_list(
                owner: &$crate::values::Feature,
                d: &$crate::values::Decl,
                siblings: &[&str],
                r: &mut $crate::values::Reader,
            ) -> Option<Vec<Self>> {
                $crate::values::structured::read_list(owner, d, siblings, r)
            }
        }
    };
}

/// A number, or an optional or listed one, held to a limit.
pub trait Limited<N> {
    fn limit(&mut self, beyond: impl Fn(&N) -> bool, to: N, report: impl FnMut(&N));
}
impl<N: Clone> Limited<N> for N {
    fn limit(&mut self, beyond: impl Fn(&N) -> bool, to: N, mut report: impl FnMut(&N)) {
        if beyond(self) {
            report(self);
            *self = to;
        }
    }
}
impl<N: Clone> Limited<N> for Option<N> {
    fn limit(&mut self, beyond: impl Fn(&N) -> bool, to: N, report: impl FnMut(&N)) {
        if let Some(x) = self {
            x.limit(beyond, to, report);
        }
    }
}
impl<N: Clone> Limited<N> for Vec<N> {
    fn limit(&mut self, beyond: impl Fn(&N) -> bool, to: N, mut report: impl FnMut(&N)) {
        for x in self {
            x.limit(&beyond, to.clone(), &mut report);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Rust source
// ---------------------------------------------------------------------------------------------

/// The Rust expression that builds a value. Structs give only the fields that differ from their
/// `Default`, then `..Type::default()`.
pub trait RustLiteral {
    fn rust(&self) -> String;
}

impl RustLiteral for bool {
    fn rust(&self) -> String {
        self.to_string()
    }
}

impl RustLiteral for String {
    fn rust(&self) -> String {
        format!("{self:?}.into()")
    }
}

impl RustLiteral for IpAddr {
    fn rust(&self) -> String {
        match self {
            IpAddr::V4(a) => {
                let [a, b, c, d] = a.octets();
                format!("std::net::IpAddr::V4(std::net::Ipv4Addr::new({a}, {b}, {c}, {d}))")
            }
            IpAddr::V6(a) => {
                let s: Vec<String> = a.segments().iter().map(|x| format!("{x:#x}")).collect();
                format!(
                    "std::net::IpAddr::V6(std::net::Ipv6Addr::new({}))",
                    s.join(", ")
                )
            }
        }
    }
}

impl RustLiteral for crate::Quantity<f64> {
    fn rust(&self) -> String {
        format!("Quantity::new({}, {:?})", self.value.rust(), self.unit)
    }
}

impl<T: RustLiteral> RustLiteral for Option<T> {
    fn rust(&self) -> String {
        match self {
            Some(x) => format!("Some({})", x.rust()),
            None => "None".into(),
        }
    }
}

impl<T: RustLiteral, const N: usize> RustLiteral for [T; N] {
    fn rust(&self) -> String {
        let items: Vec<String> = self.iter().map(RustLiteral::rust).collect();
        format!("[{}]", items.join(", "))
    }
}

impl<T: RustLiteral> RustLiteral for Vec<T> {
    fn rust(&self) -> String {
        let items: Vec<String> = self.iter().map(RustLiteral::rust).collect();
        match items.as_slice() {
            [] => "Vec::new()".into(),
            [one] => format!("vec![{one}]"),
            many if many.iter().all(|i| !i.contains('\n')) => {
                format!("vec![{}]", many.join(", "))
            }
            many => {
                let mut s = String::from("vec![\n");
                for i in many {
                    s.push_str(&format!("    {},\n", nest(i)));
                }
                s.push(']');
                s
            }
        }
    }
}

impl<K: RustLiteral, V: RustLiteral> RustLiteral for BTreeMap<K, V> {
    fn rust(&self) -> String {
        if self.is_empty() {
            return "Default::default()".into();
        }
        let mut s = String::from("[\n");
        for (k, v) in self {
            s.push_str(&format!("    ({}, {}),\n", k.rust(), nest(&v.rust())));
        }
        s.push_str("]\n.into()");
        s
    }
}

impl<A: RustLiteral, B: RustLiteral> RustLiteral for (A, B) {
    fn rust(&self) -> String {
        format!("({}, {})", self.0.rust(), self.1.rust())
    }
}

/// Indents the lines after the first by four spaces: an expression placed one level deeper.
pub fn nest(text: &str) -> String {
    text.replace('\n', "\n    ")
}

/// `ty { a: x, ..ty::default() }`, one field per line; `ty::default()` when no field differs.
pub fn rust_struct(ty: &str, fields: &[(&str, String)]) -> String {
    if fields.is_empty() {
        return format!("{ty}::default()");
    }
    let mut s = format!("{ty} {{\n");
    for (name, e) in fields {
        s.push_str(&format!("    {name}: {},\n", nest(e)));
    }
    s.push_str(&format!("    ..{ty}::default()\n}}"));
    s
}

/// A type whose Rust source is written field by field: written by the macros.
pub trait RustFields {
    /// The fields that differ from the type's `Default`, with their expressions.
    fn rust_fields(&self) -> Vec<(&'static str, String)>;
}
