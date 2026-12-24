//! The `SysmlStdNet` SysML library, from the Rust vocabulary.
//!
//! The definitions of [`crate::net::vocabulary`] are the library's; `SysmlStdNetRest.sysml` holds
//! what only SysML has: formulas, requirement templates, metadata, and settings that are not
//! simulated. A definition in both is one definition, with the features of both.
//!
//! `sysml/SysmlStdNet.sysml` is that text, checked in so that it can be read and shipped; the
//! test `tests/library.rs` fails when it is not what [`std_net`] writes.

use sysml_dsl::ir::{EnumDef, Model, Package, PackageMember, PartDef};

/// The hand-written rest of the library.
pub const REST: &str = include_str!("../sysml/SysmlStdNetRest.sysml");

/// The library package: the vocabulary's definitions, then what only SysML has.
pub fn std_net_package() -> Result<Package, String> {
    let mut library = crate::net::vocabulary::net_vocabulary::sysml_package();
    let units = [("SysmlStdNetRest.sysml".to_string(), REST.to_string())];
    let rest = sysml_lift::lift_sysml_units(&units);
    if !rest.parse_errors.is_empty() || !rest.unsupported.is_empty() {
        return Err(format!("{:?} {:?}", rest.parse_errors, rest.unsupported));
    }
    let Some(rest) = rest.model.packages.into_iter().next() else {
        return Err("SysmlStdNetRest.sysml holds no package".into());
    };
    library.members.iter_mut().for_each(first_paragraph);
    for m in rest.members {
        match find(&mut library.members, &m) {
            Some(known) => merge(known, m)?,
            None => library.members.push(m),
        }
    }
    Ok(library)
}

/// The text of `SysmlStdNet.sysml`.
pub fn std_net() -> Result<String, String> {
    let model = Model::new(vec![std_net_package()?]);
    // The docs are written for Rust, where an optional value that is not there is `None`.
    let text = sysml_emit::emit_model(&model)
        .replace("/* `None`", "/* Absent")
        .replace(". `None`", ". Absent")
        .replace("`None`", "absent");
    Ok(format!("{HEADER}{text}"))
}

const HEADER: &str = "\
/*
 * SysmlStdNet - domain library for time-synchronized, switched-Ethernet sensor networks with
 * closed-loop control (IEEE 802.1AS gPTP, IEEE 802.1Q TSN shaping, IPv4/IPv6 UDP).
 *
 * GENERATED: do not edit. The definitions come from the Rust types of crates/sysml-net
 * (src/net/vocabulary.rs), the rest from SysmlStdNetRest.sysml. After a change there:
 *     REGENERATE=1 cargo test -p sysml-net --test library
 *
 * Every knob the simulator reads has a visible default here; models override with `:>> x = v`
 * and the CLI with `--set path=v`.
 */
";

fn find<'a>(members: &'a mut [PackageMember], of: &PackageMember) -> Option<&'a mut PackageMember> {
    let name = def_name(of)?;
    members.iter_mut().find(|m| def_name(m) == Some(name))
}

fn def_name(m: &PackageMember) -> Option<&str> {
    match m {
        PackageMember::PartDef(d) => Some(&d.name),
        PackageMember::EnumDef(d) => Some(&d.name),
        PackageMember::AttributeDef(d) => Some(&d.name),
        PackageMember::PortDef(d) => Some(&d.name),
        PackageMember::InterfaceDef(d) => Some(&d.name),
        PackageMember::FlowDef(d) => Some(&d.name),
        _ => None,
    }
}

/// Adds the features of `more` to `known`, the definition of the same name.
fn merge(known: &mut PackageMember, more: PackageMember) -> Result<(), String> {
    match (known, more) {
        (PackageMember::PartDef(d), PackageMember::PartDef(more)) => merge_part(d, more),
        (PackageMember::EnumDef(d), PackageMember::EnumDef(EnumDef { variants, .. })) => {
            d.variants.extend(variants)
        }
        (_, more) => {
            let name = def_name(&more).unwrap_or_default();
            return Err(format!("{name}: only part and enum definitions are merged"));
        }
    }
    Ok(())
}

fn merge_part(d: &mut PartDef, more: PartDef) {
    d.specializes.extend(more.specializes);
    d.attributes.extend(more.attributes);
    for p in more.parts {
        // The same part said better: `part queues : EgressQueue[1..8]`.
        match d
            .parts
            .iter_mut()
            .find(|k| k.name.is_some() && k.name == p.name)
        {
            Some(known) => *known = p,
            None => d.parts.push(p),
        }
    }
}

/// The library documents a definition with the first paragraph of its Rust doc comment.
fn first_paragraph(m: &mut PackageMember) {
    let doc = match m {
        PackageMember::PartDef(d) => &mut d.doc,
        PackageMember::EnumDef(d) => &mut d.doc,
        PackageMember::AttributeDef(d) => &mut d.doc,
        PackageMember::PortDef(d) => &mut d.doc,
        PackageMember::InterfaceDef(d) => &mut d.doc,
        PackageMember::FlowDef(d) => &mut d.doc,
        _ => return,
    };
    if let Some(end) = doc.as_ref().and_then(|d| d.find("\n\n")) {
        doc.as_mut().unwrap().truncate(end);
    }
}
