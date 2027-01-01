//! The longest path through the timed stages of a model, and its slowest stage.

use super::*;
use crate::roles::{links, merge_part_usages};
use sysml_ir::names::path_root;

/// A chain of stages, and how long a signal takes through it.
#[derive(Clone, Default)]
struct Chain {
    ms: f64,
    stages: Vec<Stage>,
}

#[derive(Clone)]
struct Stage {
    name: String,
    /// `None` for a part without a latency: it only hands over.
    ms: Option<f64>,
}

impl Chain {
    fn of(name: &str, ms: Option<f64>) -> Self {
        let stages = vec![Stage {
            name: name.to_string(),
            ms,
        }];
        Self {
            ms: ms.unwrap_or(0.0),
            stages,
        }
    }

    /// The longer one; the first of two that are equal.
    fn or_longer(self, other: Self) -> Self {
        match other.ms > self.ms {
            true => other,
            false => self,
        }
    }
}

/// A part as it is used: with the values and the parts that its use gives it.
struct Used<'i, 'a> {
    /// `None` for `part box { .. }`.
    def: Option<&'a PartDef>,
    attributes: &'i [&'a AttributeUsage],
    parts: &'i [&'a PartUsage],
    links: &'i [(&'a str, &'a str)],
}

/// Walks the parts of the model. A part that is there several times takes its time once.
struct Walker<'i, 'a> {
    idx: &'i RoleIndex<'a>,
    reached: Vec<&'a PartDef>,
    /// Each stage with a latency, by its path; the slowest of those with the same path.
    timed: BTreeMap<String, f64>,
    untracked: Vec<UntrackedAttr>,
    unresolved: Vec<UntrackedAttr>,
}

/// The path is one over parts: more instances of a stage do not make it longer.
pub(super) fn timing(idx: &RoleIndex<'_>, model: &Model, limits: &BudgetLimits) -> TimingBudget {
    let mut walker = Walker {
        idx,
        reached: Vec::new(),
        timed: BTreeMap::new(),
        untracked: Vec::new(),
        unresolved: Vec::new(),
    };
    let longest = walker.model(model);
    let slowest = walker.slowest();
    let fps = slowest.map(|(_, ms)| (1000.0 / ms * 100.0).round() / 100.0);
    let of_path = longest.stages.iter();
    let of_path: Vec<_> = of_path
        .filter_map(|s| Some((s.name.clone(), s.ms?)))
        .collect();

    // Without a usable value for every stage, a figure within its limit proves nothing.
    let has_all_values = !walker.timed.is_empty();
    let is_complete = walker.untracked.is_empty() && walker.unresolved.is_empty() && has_all_values;
    let within = |ok: Option<bool>| match ok {
        Some(false) => Verdict::Fail,
        Some(true) if is_complete => Verdict::Pass,
        _ => Verdict::Unknown,
    };
    let latency = limits
        .max_latency_ms
        .map(|max| Some(longest.ms <= max + 1e-9));
    let rate = limits.min_fps.map(|min| fps.map(|fps| fps + 1e-9 >= min));
    TimingBudget {
        critical_path_ms: round2(longest.ms),
        latency_limit_ms: limits.max_latency_ms,
        latency_margin_ms: limits.max_latency_ms.map(|max| round2(max - longest.ms)),
        pipeline_fps: fps,
        fps_bottleneck_stage: slowest.map(|(name, _)| name.to_string()),
        min_fps_limit: limits.min_fps,
        stage_hot_spots: build_hot_spots(&of_path, longest.ms),
        critical_path_nodes: longest.stages.into_iter().map(|s| s.name).collect(),
        status: Verdict::all(latency.into_iter().chain(rate).map(within)),
        untracked: walker.untracked,
        unresolved: walker.unresolved,
    }
}

impl<'a> Walker<'_, 'a> {
    /// The longest chain in the parts at the top of the model. Where none of them has timed parts,
    /// each definition is a stage of its own.
    fn model(&mut self, model: &'a Model) -> Chain {
        let idx = self.idx;
        let concrete = concrete_user_parts(model);
        let (defs, usages) = find_roots(model);
        let has_top = !(defs.is_empty() && usages.is_empty());
        let mut out = Chain::default();
        for def in if has_top { defs } else { concrete.clone() } {
            let used = Used {
                def: Some(def),
                attributes: &[],
                parts: &[],
                links: &[],
            };
            let inside = self.inside(&used, "", &mut vec![&def.name]);
            if !inside.stages.is_empty() {
                let own = part_items(&def.name, &idx.effective_attributes(def)).latency;
                out = out.or_longer(inside).or_longer(self.stage(&def.name, own));
            }
        }
        for u in usages {
            let def = u.type_names.first().and_then(|t| idx.get(t));
            let used = Used {
                def,
                attributes: &u.attributes.iter().collect::<Vec<_>>(),
                parts: &u.nested_parts.iter().collect::<Vec<_>>(),
                links: &links(&u.connections, &u.flows).collect::<Vec<_>>(),
            };
            let name = part_key(u).or_else(|| Some(def?.name.clone()));
            let name = name.unwrap_or_default();
            out = out.or_longer(self.part(&used, &name, &mut Vec::new()));
        }
        let reached = self.reached.iter().flat_map(|d| idx.lineage(d));
        let reached: BTreeSet<&str> = reached.map(|d| d.name.as_str()).collect();
        let is_alone = self.timed.is_empty();
        for p in concrete {
            let own = part_items(&p.name, &idx.effective_attributes(p));
            if is_alone {
                out = out.or_longer(self.stage(&p.name, own.latency));
            }
            if !reached.contains(p.name.as_str()) {
                self.notes(own);
            }
        }
        out
    }

    /// Keeps what a limit cannot be checked without.
    fn notes(&mut self, of: PartItems) {
        for e in of.time_untracked {
            DomainAcc::push_unique(&mut self.untracked, e);
        }
        for e in of.time_unresolved {
            DomainAcc::push_unique(&mut self.unresolved, e);
        }
    }

    /// The longest chain through the parts of `used`, which has the path `at`.
    fn inside(&mut self, used: &Used<'_, 'a>, at: &str, stack: &mut Vec<&'a str>) -> Chain {
        let idx = self.idx;
        let mut chains = BTreeMap::new();
        let mut parts = Vec::new();
        merge_part_usages(&mut parts, used.parts.iter().copied());
        let lineage = used.def.map(|d| idx.lineage(d)).unwrap_or_default();
        for def in &lineage {
            merge_part_usages(&mut parts, &def.parts);
        }
        for p in parts {
            let path = match at {
                "" => p.key.clone(),
                at => format!("{at}.{}", p.key),
            };
            let used = Used {
                def: p.type_name.as_deref().and_then(|t| idx.get(t)),
                attributes: &p.attributes,
                parts: &p.nested_parts,
                links: &p.links,
            };
            let chain = self.part(&used, &path, stack);
            chains.insert(p.key, chain);
        }
        let of_def = lineage
            .into_iter()
            .flat_map(|d| links(&d.connections, &d.flows));
        let mut next: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (from, to) in of_def.chain(used.links.iter().copied()) {
            let [from, to] = [from, to].map(path_root);
            if from != to && chains.contains_key(from) && chains.contains_key(to) {
                next.entry(from).or_default().push(to);
            }
        }
        let starts = chains.keys().map(|start| {
            let mut visited = BTreeSet::new();
            longest_from(start, &next, &chains, &mut visited)
        });
        starts.fold(Chain::default(), Chain::or_longer)
    }

    /// A part with a latency of its own is one stage, unless what is in it takes longer.
    fn part(&mut self, used: &Used<'_, 'a>, path: &str, stack: &mut Vec<&'a str>) -> Chain {
        let idx = self.idx;
        let name = used.def.map_or(path, |def| &def.name);
        let of_def = used.def.map(|def| idx.effective_attributes(def));
        let attributes = idx.overlay_attributes(of_def.unwrap_or_default(), used.attributes, name);
        let items = part_items(name, &attributes);
        let own = self.stage(path, items.latency);
        self.notes(items);
        let Some(def) = used.def else {
            return own.or_longer(self.inside(used, path, stack));
        };
        self.reached.push(def);
        if stack.contains(&def.name.as_str()) {
            return own;
        }
        stack.push(&def.name);
        let mut out = own.or_longer(self.inside(used, path, stack));
        for v in def.variants.iter().filter(|_| def.is_variation) {
            let def = idx.get(&v.type_name);
            let path = format!("{path}.{}", v.name);
            out = out.or_longer(self.part(&Used { def, ..*used }, &path, stack));
        }
        stack.pop();
        out
    }

    fn stage(&mut self, path: &str, ms: Option<f64>) -> Chain {
        let ms = ms.map(|s| s * 1000.0);
        if let Some(ms) = ms {
            let slowest = self.timed.entry(path.to_string()).or_insert(ms);
            *slowest = slowest.max(ms);
        }
        Chain::of(path, ms)
    }

    /// The stage that sets the pace: the first of the slowest.
    fn slowest(&self) -> Option<(&str, f64)> {
        let mut out = None;
        for (name, &ms) in &self.timed {
            if ms > out.map_or(0.0, |(_, slowest)| slowest) {
                out = Some((name.as_str(), ms));
            }
        }
        out
    }
}

pub(super) fn build_hot_spots(items: &[(String, f64)], total: f64) -> Vec<HotSpot> {
    if total <= 0.0 {
        return Vec::new();
    }
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    sorted
        .into_iter()
        .take(3)
        .map(|(element, value)| HotSpot {
            element,
            value: round2(value),
            pct_of_total: ((value / total) * 1000.0).round() / 10.0,
        })
        .collect()
}

/// The longest chain that starts at `cur`. A loop is gone through once.
fn longest_from<'n>(
    cur: &'n str,
    next: &BTreeMap<&'n str, Vec<&'n str>>,
    chains: &BTreeMap<String, Chain>,
    visited: &mut BTreeSet<&'n str>,
) -> Chain {
    if !visited.insert(cur) {
        return Chain::default();
    }
    let mut rest = Chain::default();
    for to in next.get(cur).into_iter().flatten() {
        rest = rest.or_longer(longest_from(to, next, chains, visited));
    }
    visited.remove(cur);
    let mut out = chains[cur].clone();
    out.ms += rest.ms;
    out.stages.extend(rest.stages);
    out
}
