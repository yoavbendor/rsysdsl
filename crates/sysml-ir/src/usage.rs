//! A part usage with a body written as a Rust struct of its own.
//!
//! `#[sysml::part(usage)]` is a package-level `part x : T { .. }`; `#[sysml::part(inline)]` is
//! the body of a field marked `#[sysml::part(body)]`. Both are declared like a definition, so
//! the two forms turn into each other here.

use crate::{AttributeDef, EnumDef, PackageMember, PartDef, PartUsage, PortionKind, PortionUsage};

impl PartDef {
    /// This struct as a usage: its bases are the usage's types.
    pub fn into_usage(self) -> PartUsage {
        PartUsage {
            name: Some(self.name),
            is_individual: self.is_individual,
            type_names: self.specializes,
            doc: self.doc,
            attributes: self.attributes,
            nested_parts: self.parts,
            ports: self.ports,
            items: self.items,
            performs: self.performs,
            connections: self.connections,
            requirements: self.requirements,
            tbd: self.tbd,
            flows: self.flows,
            bindings: self.bindings,
            comments: self.comments,
            allocations: self.allocations,
            satisfies: self.satisfies,
            not_satisfied: self.not_satisfied,
            metadata: self.metadata,
            ..PartUsage::default()
        }
    }

    /// What a usage declares, as a definition called `name`.
    pub fn of_usage(usage: &PartUsage, name: &str) -> Self {
        let u = usage.clone();
        PartDef {
            name: name.to_string(),
            is_individual: u.is_individual,
            specializes: u.type_names,
            doc: u.doc,
            attributes: u.attributes,
            parts: u.nested_parts,
            ports: u.ports,
            items: u.items,
            performs: u.performs,
            connections: u.connections,
            requirements: u.requirements,
            tbd: u.tbd,
            flows: u.flows,
            bindings: u.bindings,
            comments: u.comments,
            allocations: u.allocations,
            satisfies: u.satisfies,
            not_satisfied: u.not_satisfied,
            metadata: u.metadata,
            ..PartDef::default()
        }
    }
}

impl PartUsage {
    /// Whether the usage declares features of its own.
    pub fn has_body(&self) -> bool {
        !(self.attributes.is_empty()
            && self.nested_parts.is_empty()
            && self.ports.is_empty()
            && self.items.is_empty()
            && self.performs.is_empty()
            && self.connections.is_empty()
            && self.requirements.is_empty()
            && self.flows.is_empty()
            && self.bindings.is_empty()
            && self.comments.is_empty()
            && self.allocations.is_empty()
            && self.satisfies.is_empty()
            && self.not_satisfied.is_empty()
            && self.metadata.is_empty()
            && self.portions.is_empty())
    }

    /// The field's usage with the types and the body of its struct.
    pub fn with_body(self, body: PartUsage) -> Self {
        PartUsage {
            name: self.name,
            is_individual: self.is_individual || body.is_individual,
            is_ref: self.is_ref,
            is_bare_ref: self.is_bare_ref,
            subsets: [self.subsets, body.subsets].concat(),
            redefines: [self.redefines, body.redefines].concat(),
            multiplicity: self.multiplicity,
            is_ordered: self.is_ordered,
            default_value: self.default_value,
            value_is_bound: self.value_is_bound,
            doc: self.doc.or(body.doc.clone()),
            tbd: [self.tbd, body.tbd.clone()].concat(),
            ..body
        }
    }
}

impl PortionUsage {
    /// A snapshot or time slice from its struct (`#[sysml::part(snapshot)]`).
    pub fn of_body(
        kind: PortionKind,
        is_then: bool,
        conditions: Vec<String>,
        u: PartUsage,
    ) -> Self {
        PortionUsage {
            kind,
            is_then,
            name: u.name.unwrap_or_default(),
            type_names: u.type_names,
            subsets: u.subsets,
            redefines: u.redefines,
            multiplicity: u.multiplicity,
            doc: u.doc,
            assert_constraints: conditions.into_iter().map(Into::into).collect(),
            attributes: u.attributes,
            parts: u.nested_parts,
            performs: u.performs,
            portions: u.portions,
        }
    }

    /// The same features as a part usage.
    pub fn as_usage(&self) -> PartUsage {
        let p = self.clone();
        PartUsage {
            name: Some(p.name).filter(|name| !name.is_empty()),
            type_names: p.type_names,
            subsets: p.subsets,
            redefines: p.redefines,
            multiplicity: p.multiplicity,
            doc: p.doc,
            attributes: p.attributes,
            nested_parts: p.parts,
            performs: p.performs,
            portions: p.portions,
            ..PartUsage::default()
        }
    }
}

/// A definition that can stand inside a part definition (`#[sysml::nested(T)]`).
pub trait SysmlNested {
    fn nest(part: &mut PartDef);
}

/// Put an attribute or enumeration definition inside a part definition.
pub fn nest_member(part: &mut PartDef, member: impl Into<PackageMember>) {
    match member.into() {
        PackageMember::AttributeDef(d) => part.attribute_defs.push(d),
        PackageMember::EnumDef(d) => part.enum_defs.push(d),
        _ => {}
    }
}

impl From<AttributeDef> for PackageMember {
    fn from(d: AttributeDef) -> Self {
        PackageMember::AttributeDef(d)
    }
}

impl From<EnumDef> for PackageMember {
    fn from(d: EnumDef) -> Self {
        PackageMember::EnumDef(d)
    }
}
