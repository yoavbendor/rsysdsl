//! The longest chain through parts that hand over to each other.

use std::collections::BTreeMap;

use sysml_ir::names::{as_path_name, path_names};

/// A chain of stages, and how long a signal takes through it.
#[derive(Clone, Default)]
pub(super) struct Chain {
    pub ms: f64,
    pub stages: Vec<Stage>,
}

#[derive(Clone)]
pub(super) struct Stage {
    pub name: String,
    /// `None` for a part without a latency: it only hands over.
    pub ms: Option<f64>,
}

impl Chain {
    pub fn of(name: &str, ms: Option<f64>) -> Self {
        let name = name.to_string();
        Self {
            ms: ms.unwrap_or(0.0),
            stages: vec![Stage { name, ms }],
        }
    }

    /// The longer one; the first of two that are equal.
    pub fn or_longer(self, other: Self) -> Self {
        match other.ms > self.ms {
            true => other,
            false => self,
        }
    }
}

/// The parts below one part at the top, and which hands over to which.
#[derive(Default)]
pub(super) struct Parts {
    /// `None` is a side of an assembly: where a signal comes in or goes out.
    stages: Vec<Option<Stage>>,
    next: Vec<Vec<usize>>,
    by_path: BTreeMap<String, usize>,
    /// The side where a signal comes into an assembly (`false`), or goes out of it.
    sides: BTreeMap<(usize, bool), usize>,
}

/// How many steps to look for the longest way through parts that are connected in a loop.
const STEPS: usize = 100_000;

/// The path of `name` in the part with the path `at`.
pub(super) fn join(at: &str, name: &str) -> String {
    let name = as_path_name(name);
    match at {
        "" => name,
        at => format!("{at}.{name}"),
    }
}

impl Parts {
    fn node(&mut self, stage: Option<Stage>) -> usize {
        self.stages.push(stage);
        self.next.push(Vec::new());
        self.stages.len() - 1
    }

    pub fn add(&mut self, path: &str, ms: Option<f64>) {
        let name = path.to_string();
        let node = self.node(Some(Stage { name, ms }));
        self.by_path.insert(path.to_string(), node);
    }

    /// Connects two features, such as `eye.cam.out`, of the part with the path `at`, whose own
    /// parts are all there.
    pub fn connect(&mut self, at: &str, from: &str, to: &str) {
        let (Some(from), Some(to)) = (self.find(at, from), self.find(at, to)) else {
            return;
        };
        if from != to {
            let (from, to) = (self.side(from, true), self.side(to, false));
            self.next[from].push(to);
        }
    }

    /// The innermost part on the way to a feature.
    fn find(&self, at: &str, feature: &str) -> Option<String> {
        let (mut path, mut found) = (at.to_string(), None);
        for name in path_names(feature) {
            path = join(&path, name);
            match self.by_path.contains_key(&path) {
                true => found = Some(path.clone()),
                false => break,
            }
        }
        found
    }

    /// Where a signal leaves or enters a part. A port of an assembly does not say which part in it
    /// that is, so it can be each of them.
    fn side(&mut self, path: String, is_out: bool) -> usize {
        let whole = self.by_path[&path];
        let inner = format!("{path}.");
        let of = self.by_path.range(inner.clone()..);
        let of = of.take_while(|(p, _)| p.starts_with(&inner));
        let inside: Vec<usize> = of.map(|(_, node)| *node).collect();
        if inside.is_empty() {
            return whole;
        }
        if let Some(side) = self.sides.get(&(whole, is_out)) {
            return *side;
        }
        let side = self.node(None);
        self.sides.insert((whole, is_out), side);
        for part in [whole].into_iter().chain(inside) {
            let (from, to) = if is_out { (part, side) } else { (side, part) };
            self.next[from].push(to);
        }
        side
    }

    fn ms(&self, node: usize) -> f64 {
        let stage = self.stages[node].as_ref();
        stage.and_then(|s| s.ms).unwrap_or(0.0)
    }

    /// The longest chain. A part in a loop is gone through once.
    pub fn longest(&self) -> Chain {
        let mut search = Search {
            parts: self,
            number: vec![0; self.stages.len()],
            count: 0,
            open: Vec::new(),
            best: vec![None; self.stages.len()],
            steps: 0,
        };
        for node in 0..self.stages.len() {
            if search.number[node] == 0 {
                search.visit(node);
            }
        }
        let mut longest = (0.0, Vec::new());
        for way in search.best.into_iter().flatten() {
            if way.0 > longest.0 {
                longest = way;
            }
        }
        let stages = longest.1.into_iter().rev();
        Chain {
            ms: longest.0,
            stages: stages.filter_map(|n| self.stages[n].clone()).collect(),
        }
    }
}

/// How long a way takes, and its parts from the last to the first.
type Way = (f64, Vec<usize>);

/// Finds the parts that are in a loop together (Tarjan), the last of a chain first: so the way on
/// from there is known already.
struct Search<'p> {
    parts: &'p Parts,
    /// In which order the parts were seen, from 1.
    number: Vec<usize>,
    count: usize,
    open: Vec<usize>,
    /// The longest way from each part that is done.
    best: Vec<Option<Way>>,
    steps: usize,
}

impl Search<'_> {
    /// The lowest number that can be reached from `node` and is still open.
    fn visit(&mut self, node: usize) -> usize {
        self.count += 1;
        self.number[node] = self.count;
        let (own, mut low) = (self.count, self.count);
        self.open.push(node);
        for &to in &self.parts.next[node] {
            if self.number[to] == 0 {
                low = low.min(self.visit(to));
            } else if self.best[to].is_none() {
                low = low.min(self.number[to]);
            }
        }
        if low == own {
            let first = self.open.iter().rposition(|n| *n == node).unwrap_or(0);
            let group = self.open.split_off(first);
            self.close(&group);
        }
        low
    }

    fn close(&mut self, group: &[usize]) {
        self.steps = 0;
        let ways: Vec<Way> = group
            .iter()
            .map(|n| self.way(*n, &mut Vec::new()))
            .collect();
        if self.steps <= STEPS {
            for (node, way) in group.iter().zip(ways) {
                self.best[*node] = Some(way);
            }
            return;
        }
        // Too many ways to try: no one takes longer than all parts of the loop together.
        let mut all = (0.0, Vec::new());
        for to in group.iter().flat_map(|n| &self.parts.next[*n]) {
            if let Some(way) = self.best[*to].as_ref().filter(|way| way.0 > all.0) {
                all = way.clone();
            }
        }
        all.0 += group.iter().map(|n| self.parts.ms(*n)).sum::<f64>();
        all.1
            .extend(group.iter().filter(|n| self.parts.ms(**n) > 0.0));
        for node in group {
            self.best[*node] = Some(all.clone());
        }
    }

    /// The longest way from `node` on that does not go through `before`.
    fn way(&mut self, node: usize, before: &mut Vec<usize>) -> Way {
        self.steps += 1;
        let mut rest = (0.0, Vec::new());
        before.push(node);
        for &to in &self.parts.next[node] {
            let way = match &self.best[to] {
                Some(way) => way.clone(),
                None if before.contains(&to) || self.steps > STEPS => continue,
                None => self.way(to, before),
            };
            if way.0 > rest.0 {
                rest = way;
            }
        }
        before.pop();
        rest.0 += self.parts.ms(node);
        rest.1.push(node);
        rest
    }
}
