//! The longest path through the timed stages of a model, and its slowest stage.

use super::*;
use sysml_ir::names::path_root;

/// Which stage hands over to which: parts by the name that an assembly gives them.
#[derive(Default)]
struct Stages {
    names: BTreeSet<String>,
    next: BTreeMap<String, Vec<String>>,
    latency_ms: BTreeMap<String, f64>,
}

/// The path is one over definitions: more instances of a stage do not make it longer.
pub(super) fn timing(
    idx: &RoleIndex<'_>,
    concrete: &[&PartDef],
    limits: &BudgetLimits,
) -> TimingBudget {
    let (mut untracked, mut unresolved) = (Vec::new(), Vec::new());
    let mut latencies = BTreeMap::new();
    for p in concrete {
        let own = part_items(&p.name, &idx.effective_attributes(p));
        untracked.extend(own.time_untracked);
        unresolved.extend(own.time_unresolved);
        latencies.extend(own.latency.map(|s| (p.name.clone(), s * 1000.0)));
    }
    let stages = Stages::new(concrete, latencies);
    let (path_ms, path) = longest_dag_path(&stages.names, &stages.next, &stages.latency_ms);
    let slowest = stages.slowest();
    let fps = slowest.map(|(_, ms)| (1000.0 / ms * 100.0).round() / 100.0);
    let of_path = path
        .iter()
        .filter_map(|n| stages.latency_ms.get_key_value(n));
    let of_path: Vec<_> = of_path.map(|(n, ms)| (n.clone(), *ms)).collect();

    // Without a usable value for every stage, a figure within its limit proves nothing.
    let has_all_values = !stages.latency_ms.is_empty();
    let is_complete = untracked.is_empty() && unresolved.is_empty() && has_all_values;
    let within = |ok: Option<bool>| match ok {
        Some(false) => Verdict::Fail,
        Some(true) if is_complete => Verdict::Pass,
        _ => Verdict::Unknown,
    };
    let latency = limits.max_latency_ms.map(|max| Some(path_ms <= max + 1e-9));
    let rate = limits.min_fps.map(|min| fps.map(|fps| fps + 1e-9 >= min));
    TimingBudget {
        critical_path_ms: round2(path_ms),
        latency_limit_ms: limits.max_latency_ms,
        latency_margin_ms: limits.max_latency_ms.map(|max| round2(max - path_ms)),
        pipeline_fps: fps,
        fps_bottleneck_stage: slowest.map(|(name, _)| name.clone()),
        min_fps_limit: limits.min_fps,
        stage_hot_spots: build_hot_spots(&of_path, path_ms),
        critical_path_nodes: path,
        status: Verdict::all(latency.into_iter().chain(rate).map(within)),
        untracked,
        unresolved,
    }
}

impl Stages {
    /// Without a connection between timed parts, each definition is a stage of its own.
    fn new(concrete: &[&PartDef], latencies: BTreeMap<String, f64>) -> Self {
        let mut out = Self::default();
        let by_name: BTreeMap<&str, &PartDef> =
            concrete.iter().map(|p| (p.name.as_str(), *p)).collect();
        for assembly in by_name.values() {
            out.assembly(assembly, &latencies);
        }
        if out.names.is_empty() {
            out.names = latencies.keys().cloned().collect();
            out.latency_ms = latencies;
        }
        out
    }

    fn assembly(&mut self, assembly: &PartDef, latencies: &BTreeMap<String, f64>) {
        let mut parts = BTreeSet::new();
        for part in &assembly.parts {
            if let (Some(name), Some(ty)) = (&part.name, part.type_names.first()) {
                parts.insert(name.as_str());
                if let Some(ms) = latencies.get(ty) {
                    self.names.insert(name.clone());
                    self.latency_ms.insert(name.clone(), *ms);
                }
            }
        }
        for c in &assembly.connections {
            let (Some(from), Some(to)) = (&c.from, &c.to) else {
                continue;
            };
            let [from, to] = [from, to].map(|end| path_root(end));
            if from != to && parts.contains(from) && parts.contains(to) {
                self.names.extend([from, to].map(str::to_string));
                let next = self.next.entry(from.to_string()).or_default();
                next.push(to.to_string());
            }
        }
    }

    /// The stage that sets the pace: the first of the slowest.
    fn slowest(&self) -> Option<(&String, f64)> {
        let mut out = None;
        for (name, &ms) in &self.latency_ms {
            if ms > out.map_or(0.0, |(_, slowest)| slowest) {
                out = Some((name, ms));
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

fn longest_dag_path(
    nodes: &BTreeSet<String>,
    edges: &BTreeMap<String, Vec<String>>,
    weights: &BTreeMap<String, f64>,
) -> (f64, Vec<String>) {
    let mut best_cost = 0.0;
    let mut best_path = Vec::new();

    for start in nodes {
        let mut visited = BTreeSet::new();
        let (c, p) = dfs_longest(start, edges, weights, &mut visited);
        if c > best_cost {
            best_cost = c;
            best_path = p;
        }
    }
    (best_cost, best_path)
}

fn dfs_longest(
    cur: &str,
    edges: &BTreeMap<String, Vec<String>>,
    weights: &BTreeMap<String, f64>,
    visited: &mut BTreeSet<String>,
) -> (f64, Vec<String>) {
    if !visited.insert(cur.to_string()) {
        return (0.0, Vec::new());
    }
    let w = weights.get(cur).copied().unwrap_or(0.0);
    let mut sub_best = 0.0;
    let mut sub_path = Vec::new();
    if let Some(nexts) = edges.get(cur) {
        for nxt in nexts {
            let (c, p) = dfs_longest(nxt, edges, weights, visited);
            if c > sub_best {
                sub_best = c;
                sub_path = p;
            }
        }
    }
    visited.remove(cur);
    let mut path = vec![cur.to_string()];
    path.extend(sub_path);
    (w + sub_best, path)
}
