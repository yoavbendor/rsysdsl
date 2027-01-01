//! Two ports of one assembly that fit each other, and nothing connects them: a line that was forgotten.
//! A port that nothing in the assembly fits is for what is outside of it.

use std::collections::BTreeSet;

use sysml_ir::names::last;
use sysml_ir::{InterfaceEnd, PartDef};

use crate::check_types::{usage_name, SymIndex};
use crate::diag::MicroDiagnostic;

struct End<'a> {
    part: &'a str,
    port: &'a str,
    type_name: &'a str,
    conjugated: bool,
}

impl End<'_> {
    fn path(&self) -> String {
        format!("{}.{}", self.part, self.port)
    }
}

pub(crate) fn check_unconnected(idx: &SymIndex<'_>, diags: &mut Vec<MicroDiagnostic>) {
    let used = connected(idx);
    for (pkg, d) in &idx.user_parts {
        let open: Vec<_> = ends(idx, d)
            .into_iter()
            .filter(|e| !used.contains(&e.path()))
            .collect();
        let mut told: BTreeSet<String> = BTreeSet::new();
        for (i, one) in open.iter().enumerate() {
            let Some(other) = open[i + 1..].iter().find(|other| fit(idx, one, other)) else {
                continue;
            };
            let (from, to) = match one.conjugated {
                true => (other.path(), one.path()),
                false => (one.path(), other.path()),
            };
            if told.contains(&from) || told.contains(&to) {
                continue;
            }
            diags.push(MicroDiagnostic::warning(
                "not_connected",
                format!("{pkg}::{}", d.name),
                format!("`{from}` and `{to}` fit each other, but nothing connects them"),
                format!(
                    "add `connect {from} -> {to}{}`, or remove the port that is not needed",
                    via(idx, one)
                ),
            ));
            told.extend([from, to]);
        }
    }
}

/// The last two names of each end of a connection, wherever it stands: `motor.power` of `core.motor.power`.
fn connected(idx: &SymIndex<'_>) -> BTreeSet<String> {
    let connections = idx.user_parts.iter().flat_map(|(_, d)| &d.connections);
    let paths = connections.flat_map(|c| [&c.from, &c.to]).flatten();
    let short = |path: &String| match path.rmatch_indices('.').nth(1) {
        Some((at, _)) => path[at + 1..].to_string(),
        None => path.clone(),
    };
    paths.map(short).collect()
}

/// The ports of the parts that `d` itself has. A stage in the life of a part is no other part.
fn ends<'a>(idx: &SymIndex<'a>, d: &'a PartDef) -> Vec<End<'a>> {
    let mut out = Vec::new();
    for part in d.parts.iter().filter(|p| p.portions.is_empty()) {
        let (Some(name), Some(type_name)) = (usage_name(part), part.type_names.first()) else {
            continue;
        };
        for port in idx.lineage(type_name).into_iter().flat_map(|t| &t.ports) {
            if !port.type_name.is_empty() {
                out.push(End {
                    part: name,
                    port: &port.name,
                    type_name: last(&port.type_name),
                    conjugated: port.conjugated,
                });
            }
        }
    }
    out
}

/// ` via Hose` if there is an interface for the ports.
fn via(idx: &SymIndex<'_>, end: &End<'_>) -> String {
    let fits = |ends: &[InterfaceEnd]| {
        ends.len() == 2 && ends.iter().all(|e| last(&e.type_name) == end.type_name)
    };
    let interface = idx.interfaces.iter().find(|(_, i)| fits(&i.ends));
    interface.map_or(String::new(), |(name, _)| format!(" via {name}"))
}

fn fit(idx: &SymIndex<'_>, a: &End<'_>, b: &End<'_>) -> bool {
    let is_symmetric = idx.ports.get(a.type_name).is_some_and(|p| p.is_symmetric);
    a.part != b.part && a.type_name == b.type_name && (is_symmetric || a.conjugated != b.conjugated)
}
