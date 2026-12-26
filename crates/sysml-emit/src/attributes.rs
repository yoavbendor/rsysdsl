//! Attributes, and the definitions that are made of them: items, enumerations, metadata.

use sysml_ir::names::{escape_qualified, escape_sysml_name};
use sysml_ir::*;

use crate::metadata::tbd;
use crate::text::*;
use crate::units::with_unit;

pub(crate) fn attribute_def(a: &AttributeDef, t: &mut Text) {
    let head = definition(a.is_abstract, "attribute", &a.name, &a.specializes);
    t.element(head, |t| {
        t.doc(&a.doc);
        a.attributes.iter().for_each(|a| attribute_usage(a, t));
    });
}

/// `in time : Real default 25.0 [s]`: a parameter of an action.
pub(crate) fn parameter(p: &AttributeUsage, t: &mut Text) {
    let is_keywordless = true;
    let p = p.clone();
    attribute_usage(
        &AttributeUsage {
            is_keywordless,
            ..p
        },
        t,
    );
}

/// `attribute <short> name : Type[2] ordered :> general`
fn attribute_declaration(a: &AttributeUsage) -> String {
    let mult = mult(&a.multiplicity);
    let ty = match &a.type_name {
        Some(ty) => format!(" : {}{mult}", escape_qualified(ty)),
        None if mult.is_empty() => mult,
        None => format!(" {mult}"),
    };
    let words = [
        &short_name(&a.short_name),
        &with_name(a.name.as_deref().unwrap_or_default()),
        &ty,
        when(a.is_ordered, " ordered"),
        when(a.is_nonunique, " nonunique"),
        &refs(":>", &a.subsets),
        &refs(":>>", &a.redefines),
    ]
    .concat();
    // Nothing is known about it: without the keyword there would be a `;` alone, which is not SysML.
    let is_blank = words.is_empty() && a.value.is_none();
    match a.is_keywordless && !is_blank {
        true => words.trim_start().to_string(),
        false => format!("attribute{words}"),
    }
}

pub(crate) fn attribute_usage(a: &AttributeUsage, t: &mut Text) {
    let sign = match a.value_kind {
        ValueKind::Bound => " = ",
        ValueKind::Initial => " := ",
        ValueKind::Default => " default ",
        ValueKind::DefaultInitial => " default := ",
    };
    let value = a.value.as_ref().map(|v| with_unit(v, &a.unit));
    let head = format!(
        "{}{}{}{}",
        when(a.is_private, "private "),
        direction(a.direction),
        attribute_declaration(a),
        with(sign, &value)
    );
    t.element(head, |t| attribute_body(a, t));
}

/// `in `, or nothing.
pub(crate) fn direction(direction: Option<Direction>) -> String {
    direction.map_or(String::new(), |d| format!("{} ", d.keyword()))
}

fn attribute_body(a: &AttributeUsage, t: &mut Text) {
    match a.is_evidence {
        true => {
            let doc = a.doc.as_deref().unwrap_or(
                "measured value supplied by a verification case; any model value is a placeholder, not evidence",
            );
            t.doc(&Some(format!("{EVIDENCE_DOC_TAG} {}", doc.trim())));
        }
        false => t.doc(&a.doc),
    }
    tbd(&a.tbd, t);
    // No value means no `[unit]` suffix: the unit travels as metadata instead.
    if let (None, Some(unit)) = (&a.value, &a.unit) {
        t.line(format!(
            "@{UNITS_METADATA_PACKAGE}::{UNIT_DEF} {{ symbol = {}; }}",
            string(unit)
        ));
    }
    if let Some(role) = a.budget_role {
        t.line(format!(
            "@{BUDGET_METADATA_PACKAGE}::{BUDGET_ROLE_DEF} {{ role = {};{} }}",
            string(role.as_str()),
            when(a.budget_aggregate, " aggregate = true;")
        ));
    }
    a.nested_attributes
        .iter()
        .for_each(|a| attribute_usage(a, t));
}

/// The body of a port, an interface or a connection.
pub(crate) fn described(
    doc: &Option<String>,
    marks: &[TbdMark],
    attributes: &[AttributeUsage],
    t: &mut Text,
) {
    t.doc(doc);
    tbd(marks, t);
    attributes.iter().for_each(|a| attribute_usage(a, t));
}

pub(crate) fn item_def(i: &ItemDef, t: &mut Text) {
    let head = definition(i.is_abstract, "item", &i.name, &i.specializes);
    t.element(head, |t| described(&i.doc, &i.tbd, &i.attributes, t));
}

pub(crate) fn enum_def(e: &EnumDef, t: &mut Text) {
    t.block(definition(false, "enum", &e.name, &[]), |t| {
        t.doc(&e.doc);
        for v in &e.variants {
            t.line(format!("enum {};", escape_sysml_name(v)));
        }
    });
}

pub(crate) fn metadata_def(m: &MetadataDef, t: &mut Text) {
    let head = match &m.short_name {
        None => definition(m.is_abstract, "metadata", &m.name, &m.specializes),
        short => format!(
            "{}metadata def{} {}{}",
            when(m.is_abstract, "abstract "),
            short_name(short),
            escape_sysml_name(&m.name),
            types(":>", &m.specializes)
        ),
    };
    t.element(head, |t| {
        t.doc(&m.doc);
        m.attributes.iter().for_each(|a| attribute_usage(a, t));
        if let Some(base) = &m.base_type {
            t.line(format!("ref :>> baseType = {base};"));
        }
    });
}
