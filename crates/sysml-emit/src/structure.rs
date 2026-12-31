//! Parts and what they are made of: ports, items, connections, flows.

use sysml_ir::names::{bare, escape_path, escape_qualified, escape_sysml_name};
use sysml_ir::*;

use crate::attributes::*;
use crate::behavior::{perform_action, state_usage};
use crate::metadata::{asil_decomposition, fmea, metadata, product_line_mark, tbd};
use crate::requirements::{not_satisfy, requirement_usage, satisfy, verify};
use crate::text::*;

/// `:>> reading` of a feature `reading`: it takes the name of the one that it redefines.
fn has_its_name(redefines: &[String], name: &str) -> bool {
    matches!(redefines, [one] if bare(one) == name)
}

fn directed_item(i: &DirectedItem, t: &mut Text) {
    let (name, mult) = (escape_sysml_name(&i.name), mult(&i.multiplicity));
    let ty = match i.type_name.as_str() {
        "" => String::new(),
        ty => format!(" : {}", escape_qualified(ty)),
    };
    // `out item :>> reading : NarrowerReading;` (redefines the inherited `reading`).
    let declaration = match has_its_name(&i.redefines, &i.name) {
        true => format!(":>> {name}{mult}{ty}"),
        false => format!("{name}{mult}{ty}{}", refs(":>>", &i.redefines)),
    };
    let (direction, subsets) = (direction(i.direction), refs(":>", &i.subsets));
    t.element(format!("{direction}item {declaration}{subsets}"), |t| {
        t.doc(&i.doc)
    });
}

pub(crate) fn port_def(p: &PortDef, t: &mut Text) {
    let head = definition(p.is_abstract, "port", &p.name, &p.specializes);
    t.element(head, |t| {
        t.doc(&p.doc);
        tbd(&p.tbd, t);
        p.items.iter().for_each(|i| directed_item(i, t));
        p.attributes.iter().for_each(|a| attribute_usage(a, t));
    });
}

fn port_usage(p: &PortUsage, t: &mut Text) {
    let mult = mult(&p.multiplicity);
    let ty = match p.type_is_inherited || p.type_name.is_empty() {
        true => String::new(),
        false => format!(
            " : {}{}",
            when(p.conjugated, "~"),
            escape_qualified(&p.type_name)
        ),
    };
    let redefines = refs(":>>", &p.redefines);
    let has_no_own_name = p.name.is_empty() || has_its_name(&p.redefines, &p.name);
    let declaration = match has_no_own_name && !redefines.is_empty() {
        true => format!("{mult}{redefines}{ty}"),
        false => format!(" {}{mult}{ty}{redefines}", escape_sysml_name(&p.name)),
    };
    let head = format!("port{declaration}{}", refs(":>", &p.subsets));
    t.element(head, |t| described(&p.doc, &p.tbd, &p.attributes, t));
}

pub(crate) fn interface_def(i: &InterfaceDef, t: &mut Text) {
    let head = definition(i.is_abstract, "interface", &i.name, &i.specializes);
    t.element(head, |t| {
        described(&i.doc, &i.tbd, &i.attributes, t);
        for end in &i.ends {
            t.line(format!(
                "end {}{} : {}{};",
                escape_sysml_name(&end.name),
                mult(&end.multiplicity),
                when(end.conjugated, "~"),
                escape_qualified(&end.type_name)
            ));
        }
    });
}

pub(crate) fn connection_def(c: &ConnectionDef, t: &mut Text) {
    let head = definition(c.is_abstract, "connection", &c.name, &c.specializes);
    t.element(head, |t| {
        t.doc(&c.doc);
        for end in &c.ends {
            let keyword = match end.kind_keyword.as_str() {
                "" => String::new(),
                word => format!("{word} "),
            };
            t.line(format!(
                "{}{}{keyword}{}{};",
                when(end.is_end, "end "),
                when(end.is_ref, "ref "),
                escape_sysml_name(&end.name),
                typing(&end.type_name, &end.multiplicity, &end.subsets)
            ));
        }
        c.attributes.iter().for_each(|a| attribute_usage(a, t));
    });
}

/// ` connect a.x to b.y`, ` connect (a, one ::> b, c)`
fn connected_ends(c: &ConnectionUsage) -> String {
    let (Some(from), Some(to)) = (&c.from, &c.to) else {
        return String::new();
    };
    let end = |name: &Option<String>, target: &str| match name {
        Some(name) => format!("{} ::> {}", escape_sysml_name(name), escape_path(target)),
        None => escape_path(target),
    };
    let mut ends = vec![end(&c.from_end, from), end(&c.to_end, to)];
    ends.extend(c.more_ends.iter().map(|e| end(&e.name, &e.target)));
    match ends.as_slice() {
        [from, to] => format!(" connect {from} to {to}"),
        ends => format!(" connect ({})", ends.join(", ")),
    }
}

fn connection_usage(c: &ConnectionUsage, t: &mut Text) {
    let kind = match c.kind {
        ConnectionKind::Connection => "connection",
        ConnectionKind::Interface => "interface",
    };
    let head = [
        when(c.is_abstract, "abstract "),
        kind,
        &with_name(c.name.as_deref().unwrap_or_default()),
        &mult(&c.multiplicity),
        when(c.is_nonunique, " nonunique"),
        &of_type(&c.type_name),
        &refs(":>", &c.subsets),
        &connected_ends(c),
    ];
    t.element(head.concat(), |t| {
        described(&c.doc, &c.tbd, &c.attributes, t)
    });
}

pub(crate) fn flow_def(f: &FlowDef, t: &mut Text) {
    let head = definition(f.is_abstract, "flow", &f.name, &f.specializes);
    t.element(head, |t| described(&f.doc, &[], &f.attributes, t));
}

pub(crate) fn flow_usage(f: &FlowUsage, t: &mut Text) {
    let metadata = f.metadata.iter();
    let metadata = metadata.map(|m| format!("#{} ", escape_qualified(m)));
    let ends = match (&f.from, &f.to) {
        (Some(from), Some(to)) => format!(" from {} to {}", escape_path(from), escape_path(to)),
        _ => String::new(),
    };
    let head = [
        when(f.is_abstract, "abstract "),
        &metadata.collect::<String>(),
        "flow",
        &with_name(f.name.as_deref().unwrap_or_default()),
        &of_type(&f.type_name),
        &mult(&f.multiplicity),
        when(f.is_nonunique, " nonunique"),
        &refs(":>", &f.subsets),
        &with(" of ", &f.item_type.as_deref().map(escape_qualified)),
        &ends,
    ];
    t.element(head.concat(), |t| described(&f.doc, &[], &f.attributes, t));
}

/// `keyword name `, or nothing without a name.
fn declared(keyword: &str, name: &Option<String>) -> String {
    let name = name.as_deref().map(escape_sysml_name);
    name.map_or(String::new(), |n| format!("{keyword} {n} "))
}

pub(crate) fn allocation(a: &AllocationUsage, t: &mut Text) {
    let (from, to) = (escape_path(&a.from), escape_path(&a.to));
    let head = format!("{}allocate {from} to {to}", declared("allocation", &a.name));
    t.element(head, |t| t.doc(&a.doc));
}

fn binding_usage(b: &BindingUsage, t: &mut Text) {
    let (one, other) = (escape_path(&b.lhs), escape_path(&b.rhs));
    t.line(format!(
        "{}bind {one} = {other};",
        declared("binding", &b.name)
    ));
}

fn portion_usage(p: &PortionUsage, t: &mut Text) {
    let kind = match p.kind {
        PortionKind::Timeslice => "timeslice",
        PortionKind::Snapshot => "snapshot",
    };
    let head = [
        when(p.is_then, "then "),
        kind,
        &with_name(&p.name),
        &mult(&p.multiplicity),
        &refs(":>", &p.subsets),
        &refs(":>>", &p.redefines),
        &types(":", &p.type_names),
    ];
    t.element(head.concat(), |t| {
        t.doc(&p.doc);
        for c in &p.assert_constraints {
            t.line(format!("assert constraint {{ {c} }}"));
        }
        p.attributes.iter().for_each(|a| attribute_usage(a, t));
        p.parts.iter().for_each(|p| part_usage(p, t));
        p.performs.iter().for_each(|p| perform_action(p, t));
        p.portions.iter().for_each(|p| portion_usage(p, t));
    });
}

pub(crate) fn part_usage(p: &PartUsage, t: &mut Text) {
    let keyword = match (p.is_ref, p.is_bare_ref) {
        (true, true) => "ref",
        (true, false) => "ref part",
        (false, _) => "part",
    };
    let sign = match p.value_is_bound {
        true => " = ",
        false => " default ",
    };
    let head = [
        when(p.is_individual, "individual "),
        keyword,
        &with_name(p.name.as_deref().unwrap_or_default()),
        &mult(&p.multiplicity),
        when(p.is_ordered, " ordered"),
        &types(":", &p.type_names),
        &refs(":>", &p.subsets),
        &refs(":>>", &p.redefines),
        &with(sign, &p.default_value),
    ];
    t.element(head.concat(), |t| part_usage_body(p, t));
}

fn part_usage_body(p: &PartUsage, t: &mut Text) {
    t.doc(&p.doc);
    p.comments.iter().for_each(|c| t.comment(c));
    tbd(&p.tbd, t);
    metadata(&p.metadata, t);
    p.attributes.iter().for_each(|a| attribute_usage(a, t));
    p.nested_parts.iter().for_each(|p| part_usage(p, t));
    p.ports.iter().for_each(|p| port_usage(p, t));
    p.items.iter().for_each(|i| directed_item(i, t));
    p.performs.iter().for_each(|a| perform_action(a, t));
    p.connections.iter().for_each(|c| connection_usage(c, t));
    p.flows.iter().for_each(|f| flow_usage(f, t));
    p.bindings.iter().for_each(|b| binding_usage(b, t));
    p.requirements.iter().for_each(|r| requirement_usage(r, t));
    p.portions.iter().for_each(|p| portion_usage(p, t));
    p.allocations.iter().for_each(|a| allocation(a, t));
    let owner = p.name.as_deref();
    p.satisfies.iter().for_each(|s| satisfy(s, owner, t));
    let denied = p.not_satisfied.iter();
    denied.for_each(|s| not_satisfy(s, owner, t));
}

pub(crate) fn part_def(p: &PartDef, t: &mut Text) {
    let head = [
        when(p.is_abstract, "abstract "),
        when(p.is_variation, "variation "),
        when(p.is_individual, "individual "),
        &definition(false, "part", &p.name, &p.specializes),
    ];
    t.element(head.concat(), |t| part_def_body(p, t));
}

fn part_def_body(p: &PartDef, t: &mut Text) {
    t.doc(&p.doc);
    product_line_mark(&p.pl, t);
    tbd(&p.tbd, t);
    metadata(&p.metadata, t);
    p.comments.iter().for_each(|c| t.comment(c));
    p.fmea.iter().for_each(|f| fmea(f, t));
    p.asil_decompositions
        .iter()
        .for_each(|d| asil_decomposition(d, t));
    p.attribute_defs.iter().for_each(|a| attribute_def(a, t));
    p.enum_defs.iter().for_each(|e| enum_def(e, t));
    p.attributes.iter().for_each(|a| attribute_usage(a, t));
    p.parts.iter().for_each(|p| part_usage(p, t));
    for v in &p.variants {
        let (name, ty) = (escape_sysml_name(&v.name), escape_qualified(&v.type_name));
        t.element(format!("variant part {name} : {ty}"), |t| t.doc(&v.doc));
    }
    p.ports.iter().for_each(|p| port_usage(p, t));
    p.items.iter().for_each(|i| directed_item(i, t));
    p.performs.iter().for_each(|a| perform_action(a, t));
    p.connections.iter().for_each(|c| connection_usage(c, t));
    p.flows.iter().for_each(|f| flow_usage(f, t));
    p.bindings.iter().for_each(|b| binding_usage(b, t));
    p.allocations.iter().for_each(|a| allocation(a, t));
    p.exhibit_states.iter().for_each(|s| state_usage(s, t));
    p.requirements.iter().for_each(|r| requirement_usage(r, t));
    let owner = Some(p.name.as_str());
    p.satisfies.iter().for_each(|s| satisfy(s, owner, t));
    let denied = p.not_satisfied.iter();
    denied.for_each(|s| not_satisfy(s, owner, t));
    p.verifies.iter().for_each(|v| verify(v, t));
    t.refinements(&p.refinements);
}
