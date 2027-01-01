//! The longest path through the timed stages of a model, and its slowest stage.

use super::chain::{join, Chain, Parts};
use super::*;
use crate::roles::{links, merge_part_usages};
use sysml_ir::names::as_path_name;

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
    /// What is below the part at the top where the walk is.
    parts: Parts,
}

/// The path is one over parts: more instances of a stage do not make it longer.
pub(super) fn timing(idx: &RoleIndex<'_>, model: &Model, limits: &BudgetLimits) -> TimingBudget {
    let mut walker = Walker {
        idx,
        reached: Vec::new(),
        timed: BTreeMap::new(),
        untracked: Vec::new(),
        unresolved: Vec::new(),
        parts: Parts::default(),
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
            self.inside(&used, "", &mut vec![&def.name]);
            let inside = self.longest();
            if inside.ms > 0.0 {
                let own = part_items(&def.name, &idx.effective_attributes(def)).latency;
                let own = Chain::of(&def.name, self.stage(&def.name, own));
                out = out.or_longer(inside).or_longer(own);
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
            self.part(&used, &as_path_name(&name), &mut Vec::new());
            out = out.or_longer(self.longest());
        }
        let reached = self.reached.iter().flat_map(|d| idx.lineage(d));
        let reached: BTreeSet<&str> = reached.map(|d| d.name.as_str()).collect();
        let is_alone = self.timed.is_empty();
        for p in concrete {
            let own = part_items(&p.name, &idx.effective_attributes(p));
            if is_alone {
                let ms = self.stage(&p.name, own.latency);
                out = out.or_longer(Chain::of(&p.name, ms));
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

    /// The longest chain below the part at the top, and nothing for the next one.
    fn longest(&mut self) -> Chain {
        std::mem::take(&mut self.parts).longest()
    }

    /// Adds the parts of `used`, which has the path `at`, and what they hand over.
    fn inside(&mut self, used: &Used<'_, 'a>, at: &str, stack: &mut Vec<&'a str>) {
        let idx = self.idx;
        let mut parts = Vec::new();
        merge_part_usages(&mut parts, used.parts.iter().copied());
        let lineage = used.def.map(|d| idx.lineage(d)).unwrap_or_default();
        for def in &lineage {
            merge_part_usages(&mut parts, &def.parts);
        }
        for p in parts {
            let used = Used {
                def: p.type_name.as_deref().and_then(|t| idx.get(t)),
                attributes: &p.attributes,
                parts: &p.nested_parts,
                links: &p.links,
            };
            self.part(&used, &join(at, &p.key), stack);
        }
        let of_def = lineage
            .into_iter()
            .flat_map(|d| links(&d.connections, &d.flows));
        for (from, to) in of_def.chain(used.links.iter().copied()) {
            self.parts.connect(at, from, to);
        }
    }

    fn part(&mut self, used: &Used<'_, 'a>, path: &str, stack: &mut Vec<&'a str>) {
        let idx = self.idx;
        let name = used.def.map_or(path, |def| &def.name);
        let of_def = used.def.map(|def| idx.effective_attributes(def));
        let attributes = idx.overlay_attributes(of_def.unwrap_or_default(), used.attributes, name);
        let items = part_items(name, &attributes);
        let ms = self.stage(path, items.latency);
        self.parts.add(path, ms);
        self.notes(items);
        let Some(def) = used.def else {
            return self.inside(used, path, stack);
        };
        self.reached.push(def);
        if stack.contains(&def.name.as_str()) {
            return;
        }
        stack.push(&def.name);
        self.inside(used, path, stack);
        for v in def.variants.iter().filter(|_| def.is_variation) {
            let def = idx.get(&v.type_name);
            self.part(&Used { def, ..*used }, &join(path, &v.name), stack);
        }
        stack.pop();
    }

    /// Keeps the latency of a stage, and gives it in ms.
    fn stage(&mut self, path: &str, seconds: Option<f64>) -> Option<f64> {
        let ms = seconds? * 1000.0;
        let slowest = self.timed.entry(path.to_string()).or_insert(ms);
        *slowest = slowest.max(ms);
        Some(ms)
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
