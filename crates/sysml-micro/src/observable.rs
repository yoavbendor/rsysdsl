//! Whether a value of a part can be seen from outside: only then can a test measure it.
//!
//! `out attr speed [m/s]` is an output, and so is what a port has or what is bound to it.
//! `private attr speed [m/s]` is hidden. Of a plain `attr` the model does not say it.

use sysml_ir::names::last;
use sysml_ir::{AttributeUsage, PartDef};

use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::lower::{Exposed, ProgramMeta};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    Outside,
    Hidden,
    /// The model does not say it.
    Unsaid,
}

/// `value` of the part `item`; `None`, if there is no such value.
pub(crate) fn seen(idx: &SymIndex, item: &str, value: &str) -> Option<Seen> {
    let kinds = idx.lineage(item);
    let (first, rest) = value.split_once('.').unwrap_or((value, ""));
    if !rest.is_empty() {
        let ports = kinds.iter().flat_map(|p| &p.ports);
        let is_port = ports.map(|p| last(&p.name)).any(|name| name == first);
        let mut parts = kinds.iter().flat_map(|p| &p.parts);
        let part = parts.find(|p| p.name.as_deref() == Some(first));
        let inner = part.and_then(|p| p.type_names.first());
        return match is_port {
            true => Some(Seen::Outside),
            false => inner.and_then(|kind| seen(idx, kind, rest)),
        };
    }
    let is_it = |a: &&AttributeUsage| {
        let names = a.name.iter().chain(&a.redefines);
        names.map(|n| last(n)).any(|n| n == value)
    };
    let own: Vec<_> = (kinds.iter())
        .flat_map(|p| p.attributes.iter().filter(is_it))
        .collect();
    let is_out = own.iter().any(|a| a.direction.is_some());
    if is_out || kinds.iter().any(|p| is_at_a_port(idx, p, &kinds, value)) {
        return Some(Seen::Outside);
    }
    match own.iter().any(|a| a.is_private) {
        true => Some(Seen::Hidden),
        false => (!own.is_empty()).then_some(Seen::Unsaid),
    }
}

/// `value` is of this name in a port of `part` or in what flows there, or a `bind` leads it there.
fn is_at_a_port(idx: &SymIndex, part: &PartDef, kinds: &[&PartDef], value: &str) -> bool {
    let has = |list: &[AttributeUsage]| list.iter().any(|a| a.name.as_deref() == Some(value));
    let shows = |kind: &str| {
        let port = idx.ports.get(last(kind));
        port.is_some_and(|port| {
            let mut flows = port
                .items
                .iter()
                .filter_map(|i| idx.items.get(last(&i.type_name)));
            has(&port.attributes) || flows.any(|item| has(&item.attributes))
        })
    };
    let is_of_a_port = |path: &str| {
        let owner = path.split_once('.').map(|(owner, _)| owner);
        let mut ports = kinds.iter().flat_map(|p| &p.ports);
        owner.is_some_and(|owner| ports.any(|p| p.name == owner))
    };
    let is_bound = part.bindings.iter().any(|b| {
        let (a, b) = (b.lhs.as_str(), b.rhs.as_str());
        a == value && is_of_a_port(b) || b == value && is_of_a_port(a)
    });
    is_bound || part.ports.iter().any(|p| shows(&p.type_name))
}

/// `exposes temperature;`, and a design that has no such value or does not show it.
pub(crate) fn check_exposed(idx: &SymIndex, meta: &ProgramMeta, diags: &mut Vec<MicroDiagnostic>) {
    for e in &meta.exposed {
        let element = format!("{}::{}", e.pkg, e.req);
        let Some((item, value)) = whose(idx, e) else {
            let problem = format!("`exposes {}` names a value of no item", e.path.join("."));
            let fix = "write whose value it is: `exposes Item.value;`, or `req ... on Item`";
            diags.push(MicroDiagnostic::error("bad_exposes", element, problem, fix));
            continue;
        };
        let Some(part) = idx.part(&item) else {
            continue;
        };
        match seen(idx, &item, &value) {
            None => {
                let problem = format!("`{item}` has no `{value}` that it could expose");
                let fix = format!("add `out attr {value}` to `{item}`, or correct the name");
                diags.push(MicroDiagnostic::error("bad_exposes", element, problem, fix));
            }
            Some(Seen::Outside) => {}
            // What is not designed yet has not missed it.
            Some(Seen::Unsaid) if part.is_abstract || !part.tbd.is_empty() => {}
            Some(is) => {
                let how = match is {
                    Seen::Hidden => "keeps it `private`",
                    _ => "does not show it",
                };
                let problem = format!("`{}` asks to see `{value}`, and `{item}` {how}", e.req);
                let fix = format!(
                    "write `out attr {value}` in `{item}`, or give it a port with `{value}`"
                );
                diags.push(MicroDiagnostic::warning(
                    "req_not_exposed",
                    element,
                    problem,
                    fix,
                ));
            }
        }
    }
}

/// The item and the value that `exposes` names, as in the formulas of a requirement.
fn whose(idx: &SymIndex, e: &Exposed) -> Option<(String, String)> {
    let of = idx
        .user_reqs
        .iter()
        .find(|(pkg, r)| *pkg == e.pkg && r.name == e.req);
    let subject = of.and_then(|(_, r)| r.subject.as_ref());
    let (first, rest) = e.path.split_first()?;
    let subject_kind = subject.map(|s| last(&s.type_name));
    if !rest.is_empty() {
        let is_subject = first == "subject"
            || subject_kind.is_some_and(|s| crate::review::is_usage_of(first, s));
        let kind = if is_subject {
            subject_kind
        } else {
            Some(first.as_str())
        };
        if let Some(kind) = kind.filter(|k| is_subject || idx.part(k).is_some()) {
            return Some((kind.to_string(), rest.join(".")));
        }
    }
    Some((subject_kind?.to_string(), e.path.join(".")))
}
