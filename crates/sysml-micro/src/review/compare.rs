//! Requirements that contradict each other, repeat each other, or measure one value in two ways.

use std::collections::BTreeMap;

use sysml_core::units::{DimKind, DimVal};

use super::applies::Applies;
use super::levels::Levels;
use super::limits::{designed, statements, Demand, Statement, Sum};
use super::observe;
use super::reqs::{Kind, Quantity, Requirement, Requirements};
use super::{warning, Finding, Limit, ReviewedItem, ReviewedValue};
use crate::ast::AttrValue;
use crate::check_types::SymIndex;

/// One statement of requirement `at`.
pub(crate) struct Said<'a> {
    pub at: usize,
    pub statement: Statement<'a>,
}

/// A number that a value has to stay below or above, and who says so.
#[derive(Clone, Copy)]
pub(crate) struct Bound {
    pub limit: f64,
    is_open: bool,
    by: usize,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Range {
    pub low: Option<Bound>,
    pub high: Option<Bound>,
}

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let said = all_said(reqs, |_| true);
    let applies = Applies::of(reqs);
    let mut out: Vec<_> = clashes(reqs).iter().map(|c| c.finding(reqs)).collect();
    out.extend(applies.never(reqs));
    out.extend(contradictions(reqs, &said, &applies));
    out.extend(sums(reqs, &said, &applies));
    out.extend(repeated(reqs, &said, &applies));
    out.extend(not_met(reqs, &said, &applies));
    out
}

/// Limits that the values of the design are beyond.
fn not_met(reqs: &Requirements, said: &[Said], applies: &Applies) -> Vec<Finding> {
    let mut out = Vec::new();
    for s in said.iter().filter(|s| reqs.all[s.at].is_strict()) {
        let is_met = |demand: &Demand| is_met_by(reqs, demand).map(|(is_met, _)| is_met);
        let does_apply =
            applies.is_told(s.at) && applies.demands(s.at).all(|d| is_met(d) == Some(true));
        let Some((false, told)) = is_met_by(reqs, &s.statement.demand).filter(|_| does_apply)
        else {
            continue;
        };
        let problem = format!("the design does not meet `{}`: {told}", s.statement.text);
        let fix = "change the design or the limit: the two do not fit";
        out.push(warning(reqs, s.at, "req_not_met", problem, fix));
    }
    out
}

/// Whether the values of the design are as `demand` says, and what these are. `None`: not all that
/// it is about has a value yet.
fn is_met_by(reqs: &Requirements, demand: &Demand) -> Option<(bool, String)> {
    let (sum, is_met): (_, fn(f64, f64) -> bool) = match demand {
        Demand::Sum {
            sum,
            is_below: true,
        } => (sum, |v, _| v < 0.0),
        Demand::Sum { sum, .. } => (sum, |v, same| v <= same),
        Demand::Zero(sum) => (sum, |v, same| v.abs() <= same),
        Demand::Is(q, value, is) => {
            let designed = reqs.choice(q)?;
            return Some(((designed == *value) == *is, reqs.told(q)));
        }
    };
    let values = sum.terms.iter();
    let values = values.map(|(q, factor)| Some(factor * designed(reqs, q)?));
    let mut values = values.collect::<Option<Vec<_>>>()?;
    values.push(sum.number);
    let same = 1e-9 * values.iter().map(|v| v.abs()).sum::<f64>();
    let told: Vec<_> = sum.terms.keys().map(|q| reqs.told(q)).collect();
    Some((is_met(values.iter().sum(), same), told.join(" and ")))
}

/// What the requirements say of which `counts` is true; a remark demands nothing.
pub(crate) fn all_said<'a>(
    reqs: &Requirements<'a>,
    counts: impl Fn(usize) -> bool,
) -> Vec<Said<'a>> {
    let clashes = clashes(reqs);
    // 5 kg and 5 W are the same number and cannot be compared.
    let can_compare = |s: &Statement| match &s.demand {
        Demand::Sum { sum, .. } | Demand::Zero(sum) => {
            !clashes.iter().any(|c| sum.terms.contains_key(c.of))
        }
        Demand::Is(..) => true,
    };
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        if counts(at) && r.decl.strength.as_deref() != Some("info") {
            let all = statements(reqs, r).list.into_iter().filter(can_compare);
            out.extend(all.map(|statement| Said { at, statement }));
        }
    }
    out
}

/// The limits that `demand` sets to a single value.
pub(crate) fn bounds(demand: &Demand, by: usize) -> Option<(&Quantity, Range)> {
    let (sum, is_open, is_exact) = match demand {
        Demand::Sum { sum, is_below } => (sum, *is_below, false),
        Demand::Zero(sum) => (sum, false, true),
        Demand::Is(..) => return None,
    };
    let (quantity, factor) = sum
        .terms
        .first_key_value()
        .filter(|_| sum.terms.len() == 1)?;
    let bound = Some(Bound {
        limit: -sum.number / factor,
        is_open,
        by,
    });
    let range = match (is_exact, *factor > 0.0) {
        (true, _) => Range {
            low: bound,
            high: bound,
        },
        (false, true) => Range {
            low: None,
            high: bound,
        },
        (false, false) => Range {
            low: bound,
            high: None,
        },
    };
    Some((quantity, range))
}

/// `low` leaves nothing below `high`.
fn is_apart(low: Bound, high: Bound) -> bool {
    let gap = low.limit - high.limit;
    let same = 1e-9 * low.limit.abs().max(high.limit.abs());
    gap > same || gap.abs() <= same && (low.is_open || high.is_open)
}

/// Whether nothing can be as both say: `mass <= 5` and `mass >= 6`, `isOpen` and `not isOpen`.
pub(crate) fn excludes(a: &Demand, b: &Demand) -> bool {
    if let (Some((p, a)), Some((q, b))) = (bounds(a, 0), bounds(b, 0)) {
        let are_apart = |low: Option<Bound>, high: Option<Bound>| {
            low.zip(high).is_some_and(|(l, h)| is_apart(l, h))
        };
        return p == q && (are_apart(a.low, b.high) || are_apart(b.low, a.high));
    }
    match (a, b) {
        (Demand::Is(p, v, is), Demand::Is(q, w, was)) if p == q => match v == w {
            true => is != was,
            // Two values at once.
            false => *is && *was,
        },
        _ => false,
    }
}

/// One value that two statements leave nothing for.
fn contradictions(reqs: &Requirements, said: &[Said], applies: &Applies) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, later) in said.iter().enumerate() {
        let of = match &later.statement.demand {
            Demand::Is(quantity, ..) => Some(quantity),
            demand => bounds(demand, 0).map(|(quantity, _)| quantity),
        };
        let earlier = said[..i].iter().find(|e| {
            excludes(&later.statement.demand, &e.statement.demand)
                && applies.are_together(later.at, e.at)
        });
        out.extend(earlier.zip(of).map(|(e, of)| {
            let when = applies.when(later.at, e.at);
            contradiction(reqs, later, e, &format!("`{of}` can fulfil both{when}"))
        }));
    }
    out
}

/// "; `priority` is 1 here and 3 there", if both say it.
fn priorities(reqs: &Requirements, here: usize, there: usize) -> String {
    let of = |at: usize| {
        let mut attrs = reqs.all[at].decl.attrs.iter();
        match &attrs.find(|a| a.name == "priority")?.value {
            AttrValue::Expr(value) => Some(value),
            _ => None,
        }
    };
    match (of(here), of(there)) {
        (Some(a), Some(b)) => format!("; `priority` is {a} here and {b} there"),
        _ => String::new(),
    }
}

fn contradiction(reqs: &Requirements, later: &Said, earlier: &Said, of: &str) -> Finding {
    let (now, before) = (later.statement.text, earlier.statement.text);
    if later.at == earlier.at {
        let problem = match now == before {
            true => format!("nothing can fulfil `{now}`"),
            false => format!("`{now}` and `{before}` exclude each other: no {of}"),
        };
        let fix =
            "correct one of the two limits, or make it two requirements with a condition each";
        return warning(reqs, later.at, "req_impossible", problem, fix);
    }
    let other = reqs.place(earlier.at);
    let place = format!("`{}` in line {}", other.label, other.line);
    let are_strict = reqs.all[later.at].is_strict() && reqs.all[earlier.at].is_strict();
    let mut f = match are_strict {
        true => {
            let problem = format!(
                "`{now}` contradicts {place}, which says `{before}`: no {of}{}",
                priorities(reqs, later.at, earlier.at)
            );
            let fix = "agree on one limit, or say when each of them holds: `assume isRaining;`";
            warning(reqs, later.at, "req_contradiction", problem, fix)
        }
        false => {
            let problem = format!("`{now}` cannot be reached together with {place}, which says `{before}`, and not both are required{}", priorities(reqs, later.at, earlier.at));
            let fix = "accept the one that is not required as open, or change its limit";
            warning(reqs, later.at, "req_tradeoff", problem, fix)
        }
    };
    f.with = vec![other];
    f
}

/// Sums of values whose parts have limits of their own that the sum cannot keep.
fn sums(reqs: &Requirements, said: &[Said], applies: &Applies) -> Vec<Finding> {
    let strict: Vec<_> = said.iter().filter(|s| reqs.all[s.at].is_strict()).collect();
    let always = ranges(strict.iter().copied().filter(|s| applies.is_always(s.at)));
    let mut out = Vec::new();
    for s in &strict {
        let also = strict.iter().copied();
        let then =
            (!applies.is_always(s.at)).then(|| ranges(also.filter(|o| applies.covers(o.at, s.at))));
        let ranges = then.as_ref().unwrap_or(&always);
        let least = match &s.statement.demand {
            Demand::Sum { sum, .. } if sum.terms.len() > 1 => least(sum, ranges),
            Demand::Zero(sum) if sum.terms.len() > 1 => {
                least(sum, ranges).or_else(|| least(&sum.clone().times(-1.0), ranges))
            }
            _ => None,
        };
        let Some(mut by) = least else { continue };
        by.sort_unstable();
        by.dedup();
        let with: Vec<_> = by.iter().map(|at| reqs.place(*at)).collect();
        let named: Vec<_> = with
            .iter()
            .map(|p| format!("`{}` (line {})", p.label, p.line))
            .collect();
        let problem = format!(
            "`{}` cannot be fulfilled together with {}: their limits alone are beyond it",
            s.statement.text,
            named.join(" and ")
        );
        let fix = "change the limit of the whole, or that of one of its parts";
        let mut f = warning(reqs, s.at, "req_contradiction", problem, fix);
        f.with = with;
        out.push(f);
    }
    out
}

/// Who makes `sum` larger than 0 at the least that it can be, if it is.
fn least(sum: &Sum, ranges: &BTreeMap<Quantity, Range>) -> Option<Vec<usize>> {
    let (mut total, mut size, mut by) = (sum.number, sum.number.abs(), Vec::new());
    for (quantity, factor) in &sum.terms {
        let range = ranges.get(quantity)?;
        let bound = if *factor > 0.0 {
            range.low?
        } else {
            range.high?
        };
        total += factor * bound.limit;
        size += (factor * bound.limit).abs();
        by.push(bound.by);
    }
    (total > 1e-9 * size).then_some(by)
}

/// What the limits of single values leave of each.
fn ranges<'s, 'a: 's>(said: impl Iterator<Item = &'s Said<'a>>) -> BTreeMap<Quantity, Range> {
    let mut out: BTreeMap<Quantity, Range> = BTreeMap::new();
    for s in said {
        let Some((quantity, new)) = bounds(&s.statement.demand, s.at) else {
            continue;
        };
        let known = out.entry(quantity.clone()).or_default();
        let is_tighter = |new: Bound, old: Option<Bound>, sign: f64| {
            old.is_none_or(|old| {
                let by = sign * (new.limit - old.limit);
                by > 0.0 || by == 0.0 && new.is_open && !old.is_open
            })
        };
        if let Some(low) = new.low.filter(|b| is_tighter(*b, known.low, 1.0)) {
            known.low = Some(low);
        }
        if let Some(high) = new.high.filter(|b| is_tighter(*b, known.high, -1.0)) {
            known.high = Some(high);
        }
    }
    out
}

/// Requirements that say what another says already.
fn repeated(reqs: &Requirements, said: &[Said], applies: &Applies) -> Vec<Finding> {
    let mut of: Vec<Vec<&Statement>> = vec![Vec::new(); reqs.all.len()];
    for s in said {
        of[s.at].push(&s.statement);
    }
    // Only of those that can be told as limits, all of them.
    let is_told = |at: &usize| !of[*at].is_empty() && statements(reqs, &reqs.all[*at]).is_all;
    let told: Vec<usize> = (0..of.len()).filter(is_told).collect();
    let covers = |a: usize, b: usize| {
        applies.covers(a, b)
            && of[b]
                .iter()
                .all(|b| of[a].iter().any(|a| implies(&a.demand, &b.demand)))
    };
    let levels = Levels::of(reqs);
    let mut out = Vec::new();
    for later in &told {
        let is_other = |other: &&usize| *other != later && !levels.are_related(**other, *later);
        let others = told.iter().filter(is_other);
        let mut more = others.filter(|other| covers(**other, *later));
        let found = more.find_map(|other| match covers(*later, *other) {
            true => (other < later).then_some((*other, true)),
            false => reqs.all[*other].is_strict().then_some((*other, false)),
        });
        if let Some((other, is_same)) = found {
            out.push(repetition(reqs, *later, of[*later][0].text, other, is_same));
        }
    }
    out
}

fn repetition(reqs: &Requirements, at: usize, text: &str, other: usize, is_same: bool) -> Finding {
    let place = reqs.place(other);
    let (label, line) = (&place.label, place.line);
    let (code, problem, fix) = match is_same {
        true => (
            "req_copy",
            format!("`{text}` says the same as `{label}` in line {line}"),
            "remove one of the two, or change what this copy should say",
        ),
        false => (
            "req_covered",
            format!("`{text}` adds nothing: `{label}` in line {line} demands as much or more"),
            "remove it, or say what is different here",
        ),
    };
    let mut f = warning(reqs, at, code, problem, fix);
    f.with = vec![place];
    f
}

/// Whoever fulfils `x` fulfils `y`.
pub(crate) fn implies(x: &Demand, y: &Demand) -> bool {
    if let (Some((q, a)), Some((p, b))) = (bounds(x, 0), bounds(y, 0)) {
        let keeps = |a: Option<Bound>, b: Option<Bound>, sign: f64| {
            b.is_none_or(|b| {
                a.is_some_and(|a| {
                    let by = sign * (a.limit - b.limit);
                    let same = 1e-9 * a.limit.abs().max(b.limit.abs());
                    by > same || by.abs() <= same && (a.is_open || !b.is_open)
                })
            })
        };
        return q == p && keeps(a.low, b.low, 1.0) && keeps(a.high, b.high, -1.0);
    }
    match (x, y) {
        (Demand::Is(q, v, true), Demand::Is(p, w, false)) => q == p && v != w,
        _ => x == y,
    }
}

/// One value that two requirements measure in units that do not fit: `[kg]` and `[W]`.
struct Clash<'r> {
    of: &'r Quantity,
    /// The earlier requirement and the later one, with the unit of each.
    first: (usize, &'r str),
    later: (usize, &'r str),
}

/// Whether `r` measures `q` in a unit that does not fit that of an earlier requirement.
pub(crate) fn is_other_quantity(reqs: &Requirements, r: &Requirement, q: &Quantity) -> bool {
    let is_it = |c: &Clash| c.of == q && reqs.all[c.later.0].path == r.path;
    clashes(reqs).iter().any(is_it)
}

fn clashes<'r>(reqs: &'r Requirements) -> Vec<Clash<'r>> {
    let mut known: BTreeMap<&Quantity, (usize, &str)> = BTreeMap::new();
    let mut out = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        for (of, kind) in &r.quantities {
            let unit = match kind {
                Kind::Unit(unit) => unit.as_str(),
                Kind::Truth => "true or false",
                Kind::Choice(of) => of.as_str(),
                Kind::Unsure => continue,
            };
            let later = (at, unit);
            let first = *known.entry(of).or_insert(later);
            let units = [first.1, unit].map(DimVal::from_unit);
            let are_units = units.iter().all(|u| u.kind == DimKind::Known);
            if first.1 != unit && !(are_units && units[0].compatible(units[1])) {
                out.push(Clash { of, first, later });
            }
        }
    }
    out
}

impl Clash<'_> {
    fn finding(&self, reqs: &Requirements) -> Finding {
        let ((first, said), (at, unit)) = (self.first, self.later);
        let place = reqs.place(first);
        let problem = format!(
            "`{}` is [{unit}] here and [{said}] in `{}`, line {}: these are two different things",
            self.of, place.label, place.line
        );
        let fix = "give one of the two values another name, or correct its unit";
        let mut f = warning(reqs, at, "req_other_quantity", problem, fix);
        f.with = vec![place];
        f
    }
}

/// The items that the requirements name, with what they leave of each value.
pub(crate) fn items(reqs: &Requirements, idx: &SymIndex) -> Vec<ReviewedItem> {
    let applies = Applies::of(reqs);
    let said = all_said(reqs, |at| reqs.all[at].is_strict() && applies.is_always(at));
    let ranges = ranges(said.iter());
    let mut out: Vec<ReviewedItem> = Vec::new();
    for (at, r) in reqs.all.iter().enumerate() {
        for name in &r.items {
            let i = out.iter().position(|i| i.name == *name).unwrap_or_else(|| {
                out.push(ReviewedItem {
                    name: name.clone(),
                    is_modelled: reqs.is_modelled(name),
                    line: reqs.declared.get(name.as_str()).copied().unwrap_or(r.line),
                    values: Vec::new(),
                    requirements: Vec::new(),
                });
                out.len() - 1
            });
            out[i].requirements.push(reqs.place(at));
            for (quantity, kind) in r.quantities.iter().filter(|(q, _)| q.item == *name) {
                if !out[i].values.iter().any(|v| v.name == quantity.name) {
                    let is_seen = observe::is_seen(idx, quantity);
                    let value = value(reqs, quantity, kind, ranges.get(quantity));
                    out[i].values.push(ReviewedValue { is_seen, ..value });
                }
            }
        }
    }
    out
}

fn value(reqs: &Requirements, q: &Quantity, kind: &Kind, range: Option<&Range>) -> ReviewedValue {
    let unit = match kind {
        Kind::Unit(unit) => unit.clone(),
        _ => String::new(),
    };
    let scale = DimVal::from_unit(&unit).unit.scale.unwrap_or(1.0);
    let limit = |b: Bound| Limit {
        at: b.limit / scale,
        by: reqs.all[b.by].label().to_string(),
    };
    let range = range.copied().unwrap_or_default();
    let both = range.low.zip(range.high);
    ReviewedValue {
        name: q.name.clone(),
        unit,
        low: range.low.map(limit),
        high: range.high.map(limit),
        is_empty: both.is_some_and(|(low, high)| is_apart(low, high)),
        is_seen: None,
    }
}
