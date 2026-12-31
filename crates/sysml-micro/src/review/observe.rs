//! Whether somebody can see what a requirement is about. `voltage <= limit` can only be tested if
//! both are measured outside of their items, or shown by them.

use std::collections::{BTreeMap, BTreeSet};

use super::reqs::{Quantity, Requirement, Requirements};
use super::{warning, warning_on, Finding};
use crate::check_types::SymIndex;
use crate::diag::MicroDiagnostic;
use crate::observable::{seen, Seen};

pub(crate) fn check(reqs: &Requirements, idx: &SymIndex) -> Vec<Finding> {
    let mut out = hidden(reqs, idx);
    out.extend(hidden_from_a_test(reqs, idx));
    out.extend(no_unit(reqs));
    out.extend(unsaid(reqs, idx));
    out
}

/// Whether `q` can be seen from outside; `None`, if nothing says it.
pub(crate) fn is_seen(idx: &SymIndex, q: &Quantity) -> Option<bool> {
    // The sum over all parts is computed.
    let is_computed = q.name.contains('(');
    let named = |name: &str| seen(idx, &q.item, name);
    // A value of an item that nothing models has one name: `sensor.value` is `sensor_value`.
    let found = named(&q.name).or_else(|| named(&q.name.replace('.', "_")));
    match found.filter(|_| !is_computed)? {
        Seen::Outside => Some(true),
        Seen::Hidden => Some(false),
        Seen::Unsaid => None,
    }
}

/// The values of the requirements that ask something of a design, and who names each.
fn named<'r>(reqs: &'r Requirements) -> BTreeMap<&'r Quantity, Vec<usize>> {
    let mut out: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    let is_asked = |r: &Requirement| r.decl.strength.as_deref() != Some("info");
    for (at, r) in reqs.all.iter().enumerate().filter(|(_, r)| is_asked(r)) {
        r.quantities
            .keys()
            .for_each(|q| out.entry(q).or_default().push(at));
    }
    out
}

/// What some requirement asks to see: `req_not_exposed` tells of a design that misses it.
fn exposed(reqs: &Requirements) -> BTreeSet<Quantity> {
    reqs.all.iter().flat_map(|r| reqs.exposed(r)).collect()
}

/// The requirement that is missing.
fn wanted(q: &Quantity) -> String {
    let item = &q.item;
    format!(
        "ask for it, `req {item}Shows \"ID\" on {item} {{ exposes {}; }}`, and let `{item}` show it with `out attr` or a port",
        q.name
    )
}

fn hidden(reqs: &Requirements, idx: &SymIndex) -> Vec<Finding> {
    let asked = exposed(reqs);
    let mut out = Vec::new();
    for (q, by) in named(reqs) {
        if is_seen(idx, q) != Some(false) || asked.contains(q) {
            continue;
        }
        let label = reqs.all[by[0]].label();
        let problem =
            format!("`{label}` cannot be tested: `{q}` is inside, and nothing shows it outside");
        let mut f = warning(reqs, by[0], "req_value_hidden", problem, &wanted(q));
        f.with = by[1..].iter().map(|at| reqs.place(*at)).collect();
        out.push(f);
    }
    out
}

/// What only the test looks at.
fn hidden_from_a_test(reqs: &Requirements, idx: &SymIndex) -> Vec<Finding> {
    let known = named(reqs);
    let mut out = Vec::new();
    for test in &reqs.tests {
        for q in reqs.named_in(&test.passes).0.keys() {
            if is_seen(idx, q) == Some(false) && !known.contains_key(q) {
                let name = &test.passes.decl.name;
                let problem = format!("`{name}` cannot see `{q}`: it is inside");
                let path = &test.passes.path;
                out.push(warning_on(path, "test_cannot_see", problem, &wanted(q)));
            }
        }
    }
    out
}

fn no_unit(reqs: &Requirements) -> Vec<Finding> {
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        for (a, b) in reqs.without_unit(r) {
            let problem =
                format!("nothing says the unit of `{a}` or of `{b}`: can they be compared?");
            let fix = format!(
                "say it for one of them: a limit with a unit, `require {b} <= 9.0 [V]`, or `attr {} = TBD(\"open\") [V]` in `{}`",
                b.name, b.item
            );
            let mut f = warning(reqs, at, "req_no_unit", problem, &fix);
            f.diagnostic.severity = sysml_ir::verdict::Severity::Info;
            out.push(f);
        }
    }
    out
}

/// One question about all values of which nothing is said.
fn unsaid(reqs: &Requirements, idx: &SymIndex) -> Option<Finding> {
    let asked = exposed(reqs);
    let named = named(reqs);
    let is_open = |q: &&&Quantity| {
        let is_known = is_seen(idx, q).is_some() || asked.contains(**q) || q.name.contains('(');
        !is_known && idx.part(&q.item).is_some()
    };
    let open: Vec<_> = named.keys().filter(is_open).collect();
    let first = open.first()?;
    let more = open.len().saturating_sub(6);
    let mut names: Vec<_> = open.iter().take(6).map(|q| format!("`{q}`")).collect();
    names.extend((more > 0).then(|| format!("{more} more")));
    let problem = format!(
        "can these be seen from outside, or are they hidden inside? {}",
        names.join(", ")
    );
    let fix = format!(
        "write `exposes {first};` in a requirement if a test has to see it, `out attr` in the item if it is an output, `private attr` if it is hidden"
    );
    Some(Finding {
        diagnostic: MicroDiagnostic::info("req_seen_or_hidden", "", problem, fix),
        with: Vec::new(),
    })
}
