//! Requirements that come from others: `req Wing "W-1" on Wing refines Drone`.

use std::collections::BTreeMap;

use sysml_core::units::DimVal;
use sysml_ir::names::last;

use super::applies::Applies;
use super::compare::{all_said, bounds, implies, Said};
use super::reqs::{Kind, Requirements};
use super::{warning, Finding};

/// For each requirement, those above it and those below it, however far.
pub(crate) struct Levels {
    above: Vec<Vec<usize>>,
}

impl Levels {
    pub fn of(reqs: &Requirements) -> Self {
        let parents = |at: usize| {
            let refines = reqs.all[at].decl.refines.iter();
            refines.filter_map(|name| reqs.named_like(last(name)))
        };
        let above = |at: usize| {
            let (mut open, mut seen) = (parents(at).collect::<Vec<_>>(), Vec::new());
            while let Some(next) = open.pop() {
                if next != at && !seen.contains(&next) {
                    seen.push(next);
                    open.extend(parents(next));
                }
            }
            seen
        };
        Self {
            above: (0..reqs.all.len()).map(above).collect(),
        }
    }

    pub fn above(&self, at: usize) -> &[usize] {
        &self.above[at]
    }

    pub fn below(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.above.len()).filter(move |b| self.above[*b].contains(&at))
    }

    /// Whether one comes from the other.
    pub fn are_related(&self, a: usize, b: usize) -> bool {
        self.above[a].contains(&b) || self.above[b].contains(&a)
    }
}

pub(crate) fn check(reqs: &Requirements) -> Vec<Finding> {
    let levels = Levels::of(reqs);
    let said = all_said(reqs, |at| reqs.all[at].is_strict());
    let applies = Applies::of(reqs);
    let mut out = looser(reqs, &levels, &said, &applies);
    out.extend(too_much_together(reqs, &levels, &said, &applies));
    out.extend(nobody_wants(reqs, &levels));
    out
}

/// A limit that allows what the requirement above it forbids.
fn looser(reqs: &Requirements, levels: &Levels, said: &[Said], applies: &Applies) -> Vec<Finding> {
    let mut out = Vec::new();
    for low in said {
        let Some((of, range)) = bounds(&low.statement.demand, 0) else {
            continue;
        };
        let is_allowed = |high: &&Said| {
            let same_side = bounds(&high.statement.demand, 0).is_some_and(|(q, r)| {
                let is_low = r.low.is_none() || range.low.is_some();
                q == of && is_low && (r.high.is_none() || range.high.is_some())
            });
            levels.above(low.at).contains(&high.at)
                && same_side
                && applies.are_together(low.at, high.at)
                && !implies(&low.statement.demand, &high.statement.demand)
        };
        if let Some(high) = said.iter().find(is_allowed) {
            let place = reqs.place(high.at);
            let problem = format!(
                "`{}` allows more than `{}` in line {}, which it refines: `{}`",
                low.statement.text, place.label, place.line, high.statement.text
            );
            let fix = "make this limit as strict as the one above it, or stricter";
            let mut f = warning(reqs, low.at, "req_looser_than_parent", problem, fix);
            f.with = vec![place];
            out.push(f);
        }
    }
    out
}

/// Units of what the parts of a whole have a share of.
const SHARED: [&str; 3] = ["kg", "W", "J"];

/// `Battery.mass <= 3` and `Frame.mass <= 4` below `Drone.mass <= 5`.
fn too_much_together(
    reqs: &Requirements,
    levels: &Levels,
    said: &[Said],
    applies: &Applies,
) -> Vec<Finding> {
    let mut out = Vec::new();
    for whole in said {
        let highest = bounds(&whole.statement.demand, 0);
        let Some((of, limit)) = highest.and_then(|(q, r)| Some((q, r.high?.limit))) else {
            continue;
        };
        let is_shared = match reqs.all[whole.at].quantities.get(of) {
            Some(Kind::Unit(unit)) => {
                let unit = DimVal::from_unit(unit);
                let mut shared = SHARED.iter();
                shared.any(|s| DimVal::from_unit(s).compatible(unit))
            }
            _ => false,
        };
        // The strictest limit of each part.
        let mut parts: BTreeMap<&str, (f64, usize)> = BTreeMap::new();
        let is_below =
            |s: &&Said| levels.above(s.at).contains(&whole.at) && applies.covers(s.at, whole.at);
        for s in said.iter().filter(is_below) {
            let high = bounds(&s.statement.demand, 0).and_then(|(q, r)| Some((q, r.high?.limit)));
            if let Some((q, high)) = high.filter(|(q, _)| q.name == of.name && q.item != of.item) {
                let known = parts.entry(&q.item).or_insert((high, s.at));
                if high < known.0 {
                    *known = (high, s.at);
                }
            }
        }
        let total: f64 = parts.values().map(|(high, _)| high).sum();
        if !is_shared || parts.len() < 2 || total <= limit * (1.0 + 1e-9) {
            continue;
        }
        let with: Vec<_> = parts.values().map(|(_, at)| reqs.place(*at)).collect();
        let named: Vec<_> = with.iter().map(|p| format!("`{}`", p.label)).collect();
        let more = (total / limit - 1.0) * 100.0;
        let problem = format!(
            "the limits of {} together are {more:.0} % above `{}`: each part can keep its own and the whole is too much",
            named.join(" and "),
            whole.statement.text
        );
        let fix = "give the parts smaller limits, so that they fit into that of the whole";
        let mut f = warning(reqs, whole.at, "req_parts_exceed_whole", problem, fix);
        f.with = with;
        out.push(f);
    }
    out
}

/// Without a stakeholder, where others have one.
fn nobody_wants(reqs: &Requirements, levels: &Levels) -> Vec<Finding> {
    let has_one = |at: usize| !reqs.all[at].decl.stakeholders.is_empty();
    let all = 0..reqs.all.len();
    let is_used = all.clone().any(has_one);
    let is_wanted = |at: &usize| has_one(*at) || levels.above(*at).iter().any(|a| has_one(*a));
    let is_remark = |at: &usize| reqs.all[*at].decl.strength.as_deref() == Some("info");
    let without = all.filter(|at| is_used && !is_wanted(at) && !is_remark(at));
    without
        .map(|at| {
            let label = reqs.all[at].label();
            let problem = format!("nobody is named who wants `{label}`, as others have it");
            let fix = "write who can explain or change it: `stakeholder pilot : Pilot;`";
            warning(reqs, at, "req_no_stakeholder", problem, fix)
        })
        .collect()
}
