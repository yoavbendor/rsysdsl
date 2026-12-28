//! [`Network`] -> Rust source: the code that builds an imported model (`rsysdsl net-import`).
//!
//! [`rust_source`] writes a module whose function builds the same [`Network`] that
//! [`Network::from_spec`] made, so lowering the generated model gives back the spec it came
//! from. The text is the model: edit it, and it is the source of truth.
//!
//! The vocabulary types write their own literals ([`RustLiteral`], [`RustFields`]): only the
//! fields that differ from the `Default`, floats in the shortest form that reads back exactly.
//! Run state (`live`, `evidence`) is never written. Only imported models are generated: a
//! hand-written part has no SysML it came from, so [`rust_source`] refuses it.

use sysml_dsl::ir::values::{nest, RustFields, RustLiteral};
use sysml_ir::names::last;

use super::import::ImportedPart;
use super::*;

/// The assignments `target.field = value;`, one per field.
fn assign(target: &str, v: &impl RustFields) -> String {
    let fields = v.rust_fields();
    let line = |(name, e): &(&str, String)| format!("    {target}.{name} = {};\n", nest(e));
    fields.iter().map(line).collect()
}

/// `let l = net.connect(..);` and the values that the call does not give, or just the call.
fn builder_stmt(var: &str, call: &str, v: &impl RustFields, given: &[&str]) -> String {
    let mut fields = v.rust_fields();
    fields.retain(|(name, _)| !given.contains(name));
    if fields.is_empty() {
        return format!("    {call};\n");
    }
    let mut out = format!("    let {var} = {call};\n");
    for (name, e) in fields {
        out.push_str(&format!("    {var}.{name} = {};\n", nest(&e)));
    }
    out
}

/// `net.<call>(<literal>);`
fn call_stmt(call: &str, v: &impl RustLiteral) -> String {
    format!("    net.{call}({});\n", nest(&v.rust()))
}

/// `net.add_node("name", ImportedPart { .. });` for an imported node; any other node is refused.
fn node_stmt(e: &NodeEntry) -> Result<String, String> {
    let part = e
        .part
        .as_any()
        .downcast_ref::<ImportedPart>()
        .ok_or_else(|| {
            format!(
                "only imported models are generated: node `{}` is a hand-written part ({}), not one read from SysML",
                e.name,
                e.part.type_name()
            )
        })?;
    let (kind, device) = match &part.device {
        ImportedDevice::Bridge(d) => ("Bridge", d.rust()),
        ImportedDevice::Sensor(d) => ("Sensor", d.rust()),
        ImportedDevice::Ecu(d) => ("Ecu", d.rust()),
        ImportedDevice::Mcu(d) => ("Mcu", d.rust()),
        ImportedDevice::Actuator(d) => ("Actuator", d.rust()),
        ImportedDevice::Station(d) => ("Station", d.rust()),
    };
    let device = nest(&nest(&device));
    Ok(format!(
        "    let part = ImportedPart {{\n        type_name: {},\n        device: ImportedDevice::{kind}({device}),\n    }};\n    net.add_node({:?}, part);\n",
        part.type_name.rust(),
        e.name
    ))
}

fn link_stmt(l: &Link) -> String {
    let call = format!(
        "net.connect({:?}, ({:?}, {:?}), ({:?}, {:?}))",
        l.name, l.a.0, l.a.1, l.b.0, l.b.1
    );
    builder_stmt("l", &call, l, &["name", "a", "b"])
}

/// `let s = net.stream(..);`, the stream's own values, and its allocation (`allocate`).
fn stream_stmt(s: &Stream) -> String {
    let call = format!("net.stream({:?}, {:?}, {:?})", s.name, s.talker, s.listener);
    let given = ["name", "talker", "listener", "allocated"];
    let mut out = builder_stmt("s", &call, s, &given);
    if !s.allocated.is_empty() {
        out.push_str(&format!(
            "    net.allocate({:?}, &{:?});\n",
            s.name, s.allocated
        ));
    }
    out
}

/// `satisfy`. The verdict (`evidence`) is run state and is not written.
fn requirement_stmt(r: &Requirement) -> String {
    let (kind, values) = match &r.kind {
        RequirementKind::SyncAccuracy {
            max_offset_s,
            settle_time_s,
        } => (
            "SyncAccuracy",
            vec![
                ("max_offset_s", max_offset_s.rust()),
                ("settle_time_s", settle_time_s.rust()),
            ],
        ),
        RequirementKind::StreamDeadline { max_loss_ratio } => {
            let values = vec![("max_loss_ratio", max_loss_ratio.rust())];
            ("StreamDeadline", values)
        }
    };
    let line = |(name, v): (&str, String)| format!("        {name}: {v},\n");
    let values: String = values.into_iter().map(line).collect();
    format!(
        "    let kind = RequirementKind::{kind} {{\n{values}    }};\n    net.satisfy({:?}, {:?}, kind);\n",
        r.id, r.by
    )
}

/// Whether `s` is a plain Rust identifier.
fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The body of the generated function: nodes, links, streams, the gPTP domain and the rest.
fn body(net: &Network) -> Result<String, String> {
    let mut b = String::new();
    for e in &net.nodes {
        b.push_str(&node_stmt(e)?);
    }
    b.extend(net.links.iter().map(link_stmt));
    b.extend(net.streams.iter().map(stream_stmt));
    let mipi = net.mipi_channels.iter();
    b.extend(mipi.map(|c| call_stmt("mipi_channel", c)));
    b.extend(net.pipelines.iter().map(|p| call_stmt("pipeline", p)));
    let services = net.services.iter();
    b.extend(services.map(|s| call_stmt("services.push", s)));
    b.push_str(&assign("net.gptp", &net.gptp));
    let others = net.other_domains.iter();
    b.extend(others.map(|d| call_stmt("other_domains.push", d)));
    b.push_str(&assign("net.sim", &net.sim));
    b.push_str(&assign("net.environment", &net.environment));
    b.extend(net.loops.iter().map(|l| call_stmt("loops.push", l)));
    b.extend(net.requirements.iter().map(requirement_stmt));
    b.extend(net.drafts.iter().map(|d| call_stmt("drafts.push", d)));
    Ok(b)
}

/// The Rust module text of an imported network: `pub fn <fn_name>() -> Network` builds it.
///
/// `source` is what the model was read from (for the header; a file name, not an absolute path).
/// Fails when the network holds a node that is not an [`ImportedPart`], or when `fn_name` is not
/// an identifier.
pub fn rust_source(net: &Network, fn_name: &str, source: &str) -> Result<String, String> {
    if !is_ident(fn_name) {
        return Err(format!("`{fn_name}` is not a Rust function name"));
    }
    let body = body(net)?;
    let mutable = if body.is_empty() { "" } else { "mut " };
    Ok(format!(
        "//! Generated by `rsysdsl net-import` from {source}; edit freely: this file is now the model.\n\
         \n\
         use sysml_net::net::import::{{ImportedDevice, ImportedPart}};\n\
         use sysml_net::net::*;\n\
         \n\
         // A literal names only the fields that differ from the default and ends in `..default()`,\n\
         // which stays harmless where every field happens to differ.\n\
         #[allow(clippy::needless_update)]\n\
         pub fn {fn_name}() -> Network {{\n\
         \x20   let {mutable}net = Network::new({:?});\n\
         {body}\
         \x20   net\n\
         }}\n\
         \n\
         sysml_net::sysml_checks!({fn_name});\n",
        net.name
    ))
}

/// The default name of the generated function for a system part: its last name segment in
/// snake_case (`baseline8` -> `baseline8`, `NetSensorsRef` -> `net_sensors_ref`).
pub fn fn_name_for(system: &str) -> String {
    let last = last(system);
    let mut out = String::new();
    let mut prev_lower = false;
    for c in last.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else if !out.ends_with('_') {
            out.push('_');
            prev_lower = false;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    match trimmed.chars().next() {
        None => "net".into(),
        Some(c) if c.is_ascii_digit() => format!("net_{trimmed}"),
        Some(_) => trimmed,
    }
}
