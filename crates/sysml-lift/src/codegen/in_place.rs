//! What stands in the `{ ... }` of a usage as arguments of its macro: `set(..)`, `attrs(..)`.

use super::*;

/// Runs of attributes that only give an inherited one its value become `set(x = 1.0)`, the others
/// `attrs(x(ty = "Real"))`; the order stays. `knows` says whether the Rust type has a feature: the
/// macro refuses to set others.
pub(crate) fn in_place(attributes: &[AttributeUsage], knows: impl Fn(&str) -> bool) -> Vec<String> {
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for a in attributes {
        let set = a.redefines.first().filter(|r| knows(r)).and(setting(a));
        let (kind, text) = match set {
            Some(set) => ("set", set),
            None => ("attrs", own(a)),
        };
        match groups.last_mut() {
            Some((last, all)) if *last == kind => all.push(text),
            _ => groups.push((kind, vec![text])),
        }
    }
    let group = |(kind, all): (&str, Vec<String>)| format!("{kind}({})", all.join(", "));
    groups.into_iter().map(group).collect()
}

/// `field = value` for an attribute that only gives an inherited one its value.
fn setting(a: &AttributeUsage) -> Option<String> {
    let plain = AttributeUsage {
        is_keywordless: true,
        redefines: a.redefines.clone(),
        value: a.value.clone(),
        unit: a.unit.clone(),
        ..AttributeUsage::default()
    };
    let [redefined] = a.redefines.as_slice() else {
        return None;
    };
    let field = rust_name(redefined).ok().filter(|_| *a == plain)?;
    let value = format!("\"{}\"", escape_rust_str(a.value.as_deref()?));
    Some(match &a.unit {
        Some(u) => format!("{field} = ({value}, \"{}\")", escape_rust_str(u)),
        None => format!("{field} = {value}"),
    })
}

/// `peak(name = "peak", ty = "Real")`
fn own(a: &AttributeUsage) -> String {
    let mut args = attr_opts(a);
    args.extend(a.doc.iter().map(|d| text("doc", d)));
    if let Some(mark) = a.tbd.iter().find(|m| m.kind == TbdKind::Element) {
        args.push(text("tbd", &mark.reason));
        if a.tbd.len() == 1 {
            args.extend(mark_due(mark));
        }
    }
    format!("{}({})", to_snake_ident(field_name(a)), args.join(", "))
}

/// What of an attribute and those in it the Rust form cannot say.
pub(crate) fn attribute_gap(a: &AttributeUsage) -> Option<&'static str> {
    // On a field each of these is a `#[sysml::tbd(..)]` of its own.
    let args = a.tbd.iter().filter(|m| m.kind != TbdKind::Element);
    marks_gap(args).or_else(|| a.nested_attributes.iter().find_map(nested_gap))
}

fn nested_gap(a: &AttributeUsage) -> Option<&'static str> {
    let elements = a.tbd.iter().filter(|m| m.kind == TbdKind::Element);
    let two = (elements.count() > 1).then_some("two TBDs on an attribute of a usage");
    two.or_else(|| marks_gap(a.tbd.iter()))
        .or_else(|| a.nested_attributes.iter().find_map(nested_gap))
}

/// The marks of one attribute have one owner and one due phase in Rust.
fn marks_gap<'a>(marks: impl Iterator<Item = &'a TbdMark>) -> Option<&'static str> {
    let due: Vec<_> = marks.map(|m| (&m.owner, m.resolve_by)).collect();
    let differ = due.windows(2).any(|w| w[0] != w[1]);
    differ.then_some("TBDs of one attribute with different owners or due phases")
}
