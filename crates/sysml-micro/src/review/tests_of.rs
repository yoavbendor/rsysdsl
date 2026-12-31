//! Tests: `verify WeighIt on Drone { verifies MaxMass; pass if mass <= 42.0 [kg]; }`.

use super::compare::{bounds, implies};
use super::levels::Levels;
use super::limits::{statements, Demand};
use super::reqs::{Quantity, Requirements, Test};
use super::{warning, warning_on, Finding};
use crate::ast::AttrValue;

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let mut out: Vec<_> = reqs.tests.iter().flat_map(|t| of_test(reqs, t)).collect();
    out.extend(without_test(reqs));
    out
}

fn of_test(reqs: &Requirements, test: &Test) -> Vec<Finding> {
    let (name, path) = (&test.passes.decl.name, &test.passes.path);
    if test.passes.decl.requires.is_empty() {
        let problem = format!("`{name}` does not say when the test passes");
        let fix = "add what is measured and its limit: `pass if mass <= 42.0 [kg];`";
        return vec![warning_on(path, "test_without_verdict", problem, fix)];
    }
    let passes = statements(reqs, &test.passes);
    let mut out = Vec::new();
    for at in &test.verifies {
        let place = reqs.place(*at);
        let demands = statements(reqs, &reqs.all[*at]);
        for demand in demands.list.iter().filter(|_| passes.is_all) {
            let same = |s: &&super::limits::Statement| {
                let mut of = of(&demand.demand).into_iter();
                of.any(|q| self::of(&s.demand).contains(&q))
            };
            let measured: Vec<_> = passes.list.iter().filter(same).collect();
            let is_enough = |s: &&super::limits::Statement| implies(&s.demand, &demand.demand);
            let is_single = |d: &Demand| matches!(d, Demand::Is(..)) || bounds(d, 0).is_some();
            let (code, problem, fix) = match &measured[..] {
                [] => (
                    "test_measures_other",
                    format!(
                        "`{name}` passes without a look at `{}`, which `{}` in line {} asks for",
                        demand.text, place.label, place.line
                    ),
                    "add it to `pass if`, or verify another requirement",
                ),
                [first, ..] if is_single(&demand.demand) && !measured.iter().any(is_enough) => (
                    "test_passes_too_easily",
                    format!(
                        "`{name}` passes at `{}`, but `{}` in line {} asks for `{}`",
                        first.text, place.label, place.line, demand.text
                    ),
                    "make the limit of the test as strict as that of the requirement",
                ),
                _ => match not_looked_at(reqs, &demand.demand, &measured) {
                    Some(q) => (
                        "test_misses_value",
                        format!(
                            "`{name}` does not look at `{q}`, which `{}` in line {} compares: `{}`",
                            place.label, place.line, demand.text
                        ),
                        "capture both and compare them in `pass if`",
                    ),
                    None => continue,
                },
            };
            let mut f = warning_on(path, code, problem, fix);
            f.with = vec![place.clone()];
            out.push(f);
        }
    }
    out
}

/// A value that `demand` compares, and that is neither measured nor given by the design.
fn not_looked_at<'d>(
    reqs: &Requirements,
    demand: &'d Demand,
    measured: &[&super::limits::Statement],
) -> Option<&'d Quantity> {
    let is_measured = |q: &Quantity| measured.iter().any(|s| of(&s.demand).contains(&q));
    let is_given = |q: &Quantity| {
        let value = reqs.declared_value(q).map(|a| &a.value);
        matches!(value, Some(AttrValue::Expr(_)))
    };
    let mut all = of(demand).into_iter();
    all.find(|q| !is_measured(q) && !is_given(q))
}

/// The values that `demand` is about.
fn of(demand: &Demand) -> Vec<&Quantity> {
    match demand {
        Demand::Sum { sum, .. } | Demand::Zero(sum) => sum.terms.keys().collect(),
        Demand::Is(quantity, ..) => vec![quantity],
    }
}

/// Without a test, where others have one.
fn without_test(reqs: &Requirements) -> Vec<Finding> {
    let levels = Levels::of(reqs);
    let has_one = |at: usize| reqs.tests.iter().any(|t| t.verifies.contains(&at));
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        let is_verified = has_one(at) || levels.below(at).any(has_one);
        if reqs.tests.is_empty() || is_verified || !r.is_strict() || !r.is_testable() {
            continue;
        }
        let problem = format!("no test verifies `{}`, as others have one", r.label());
        let fix = format!("add `verifies {};` to a `verify`", r.decl.name);
        out.push(warning(reqs, at, "req_no_test", problem, &fix));
    }
    out
}
