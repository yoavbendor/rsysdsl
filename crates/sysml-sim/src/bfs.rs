//! Prototype multi-core explicit-state BFS model checker (`warpspec`-inspired).
//!
//! Architecture patterns adapted from `praveenperera/warpspec` (Apache-2.0):
//! - Lock-free open-addressed 64-bit fingerprint table (`AtomicU64`, `Ordering::Relaxed`,
//!   bounded linear probing, fail-closed on table full).
//! - Single-emit-site successor expansion (`FnMut(Action, State)`) with zero per-state
//!   heap allocations on the hot path.
//! - Chunked per-thread frontiers (`Chunks<T>`) + `std::thread::scope` dynamic chunk
//!   claiming (`par_over`) with zero external concurrency dependencies.
//! - Zero-overhead trace reconstruction: the main BFS stores no parent pointers; only
//!   when violations are found does a bounded re-BFS reconstruct shortest traces.
//! - `continue_past_violations` mode: explores the full reachable state space, counts
//!   failing states per invariant/deadlock, and reconstructs a shortest trace for each.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Maximum linear-probe distance before declaring the fingerprint table full (fail-closed).
const MAX_PROBE: usize = 1024;
/// Number of frontier states claimed at a time by each worker thread.
const PAR_CHUNK: usize = 1024;
/// Fixed capacity of each chunk in a per-thread frontier buffer (avoids 2x Vec doubling).
const FRONTIER_CHUNK_CAP: usize = 65_536;

/// SplitMix64 finalizer — fast 64-bit avalanche mixer for bit-packed state words.
#[inline]
pub fn mix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Hash a slice of packed `u64` state words into a nonzero 64-bit fingerprint.
#[inline]
pub fn fingerprint_words(words: &[u64]) -> u64 {
    let mut h = 0x9e37_79b9_7f4a_7c15_u64;
    for &w in words {
        h = mix64(h ^ w.wrapping_add(0x9e37_79b9_7f4a_7c15));
    }
    if h == 0 { 1 } else { h }
}

/// A finite-state discrete model checked by [`check_bfs`].
///
/// For best throughput, pack `State` into a small `Copy` type (e.g. `u64` or `[u64; N]`)
/// with no heap pointers.
pub trait BfsModel: Sync {
    type State: Copy + Eq + Send + Sync + 'static;
    type Action: Copy + Eq + Send + Sync + 'static;

    /// Populate all initial states (depth 0).
    fn init(&self, out: &mut Vec<Self::State>);

    /// 64-bit fingerprint of `state` (need not be nonzero; the table normalizes `0 -> 1`).
    fn fingerprint(&self, state: &Self::State) -> u64;

    /// Single-emit-site successor generator: invoke `emit(action, next_state)` for every
    /// enabled transition out of `state`. Emitting zero successors is a deadlock.
    fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State));

    /// Return `Some(invariant_name)` if `state` violates a safety invariant / requirement,
    /// or `None` if all invariants hold.
    fn check_invariants(&self, state: &Self::State) -> Option<&'static str>;

    /// Human-readable rendering of a state (used only during trace reconstruction).
    fn fmt_state(&self, state: &Self::State) -> String;

    /// Human-readable rendering of an action (used only during trace reconstruction).
    fn fmt_action(&self, action: &Self::Action) -> String;
}

/// Configuration for [`check_bfs`].
#[derive(Debug, Clone)]
pub struct BfsConfig {
    /// Worker thread count (clamped to `>= 1`).
    pub threads: usize,
    /// Fingerprint table capacity in slots (rounded up to a power of two; 8 bytes/slot).
    pub slots: usize,
    /// Optional depth cap (`None` = exhaustive search).
    pub max_depth: Option<usize>,
    /// Whether states with zero outgoing transitions are reported as deadlocks.
    pub check_deadlocks: bool,
    /// If `true` (`warpspec --continue`), explore the full reachable state space instead
    /// of stopping at the first violation, counting every violation class.
    pub continue_past_violations: bool,
    /// Whether to run shortest-path counterexample trace reconstruction on violations.
    pub reconstruct_traces: bool,
    /// Maximum states retained during trace reconstruction.
    pub trace_limit: usize,
}

impl Default for BfsConfig {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        Self {
            threads,
            slots: 1 << 20, // 1,048,576 slots (~8 MiB)
            max_depth: None,
            check_deadlocks: true,
            continue_past_violations: false,
            reconstruct_traces: true,
            trace_limit: 1 << 20,
        }
    }
}

/// Overall outcome of a BFS check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BfsStatus {
    Ok,
    Violations,
    TableFull,
}

/// Classification of a discrete safety/liveness failure.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "snake_case")]
pub enum ViolationKind {
    Invariant(String),
    Deadlock,
}

/// One step in a shortest counterexample trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStep {
    pub depth: usize,
    pub action: Option<String>,
    pub state: String,
}

/// Aggregated report for one distinct violation kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViolationReport {
    pub kind: ViolationKind,
    /// Number of distinct states (or failing transitions) exhibiting this violation.
    pub failing_states: u64,
    /// Shortest depth from an initial state at which this violation occurs.
    pub first_depth: usize,
    /// Shortest counterexample trace from an initial state to a violating state.
    pub trace: Option<Vec<TraceStep>>,
}

/// Complete JSON-serializable report returned by [`check_bfs`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BfsReport {
    pub status: BfsStatus,
    pub distinct_states: u64,
    pub generated_states: u64,
    pub depth: usize,
    pub threads: usize,
    pub elapsed_ms: f64,
    pub states_per_sec: f64,
    pub violations: Vec<ViolationReport>,
}

/// Lock-free open-addressed 64-bit fingerprint set (`0` = empty sentinel).
struct FingerprintTable {
    slots: Box<[AtomicU64]>,
    mask: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InsertResult {
    Present,
    Inserted,
    TableFull,
}

impl FingerprintTable {
    fn new(requested_slots: usize) -> Self {
        let cap = requested_slots.max(16).next_power_of_two();
        let slots: Box<[AtomicU64]> = (0..cap).map(|_| AtomicU64::new(0)).collect();
        Self {
            slots,
            mask: cap - 1,
        }
    }

    #[inline]
    fn insert(&self, raw_fp: u64) -> InsertResult {
        let fp = if raw_fp == 0 { 1 } else { raw_fp };
        let mut idx = (fp as usize) & self.mask;
        let probes = MAX_PROBE.min(self.slots.len());
        for _ in 0..probes {
            let slot = &self.slots[idx];
            let cur = slot.load(Ordering::Relaxed);
            if cur == fp {
                return InsertResult::Present;
            }
            if cur == 0 {
                match slot.compare_exchange(0, fp, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => return InsertResult::Inserted,
                    Err(seen) if seen == fp => return InsertResult::Present,
                    Err(_) => {}
                }
            }
            idx = (idx + 1) & self.mask;
        }
        InsertResult::TableFull
    }
}

/// Append-only chunked buffer for per-thread frontiers (avoids 2x Vec doubling spikes).
struct Chunks<T>(Vec<Vec<T>>);

impl<T> Chunks<T> {
    fn new() -> Self {
        Self(Vec::new())
    }

    #[inline]
    fn push(&mut self, item: T) {
        match self.0.last_mut() {
            Some(c) if c.len() < FRONTIER_CHUNK_CAP => c.push(item),
            _ => {
                let mut c = Vec::with_capacity(FRONTIER_CHUNK_CAP.min(1024));
                c.push(item);
                self.0.push(c);
            }
        }
    }

    fn into_vecs(self) -> Vec<Vec<T>> {
        self.0
    }
}

/// Parallel work-stealing over chunked frontier segments using `std::thread::scope`.
fn par_over<T: Sync, S: Send>(
    segs: &[Vec<T>],
    threads: usize,
    init: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, &T) + Sync,
) -> Vec<S> {
    let chunks: Vec<(usize, usize)> = segs
        .iter()
        .enumerate()
        .flat_map(|(g, v)| (0..v.len()).step_by(PAR_CHUNK).map(move |a| (g, a)))
        .collect();

    if threads <= 1 || chunks.len() <= 1 {
        let mut st = init();
        for seg in segs {
            for item in seg {
                f(&mut st, item);
            }
        }
        return vec![st];
    }

    let next_chunk = AtomicUsize::new(0);
    let active_threads = threads.min(chunks.len());
    std::thread::scope(|sc| {
        let handles: Vec<_> = (0..active_threads)
            .map(|_| {
                sc.spawn(|| {
                    let mut st = init();
                    loop {
                        let k = next_chunk.fetch_add(1, Ordering::Relaxed);
                        let Some(&(g, a)) = chunks.get(k) else { break };
                        let seg = &segs[g];
                        let end = (a + PAR_CHUNK).min(seg.len());
                        for item in &seg[a..end] {
                            f(&mut st, item);
                        }
                    }
                    st
                })
            })
            .collect();

        handles
            .into_iter()
            .map(|h| h.join().expect("BFS worker panicked"))
            .collect()
    })
}

struct WorkerAcc<St> {
    next: Chunks<St>,
    generated: u64,
    distinct: u64,
    table_full: bool,
    violations: BTreeMap<ViolationKind, (u64, usize)>,
}

impl<St> WorkerAcc<St> {
    fn new() -> Self {
        Self {
            next: Chunks::new(),
            generated: 0,
            distinct: 0,
            table_full: false,
            violations: BTreeMap::new(),
        }
    }

    fn record_violation(&mut self, kind: ViolationKind, depth: usize) {
        self.violations
            .entry(kind)
            .and_modify(|(count, first_d)| {
                *count += 1;
                if depth < *first_d {
                    *first_d = depth;
                }
            })
            .or_insert((1, depth));
    }
}

/// Run multi-core level-synchronous explicit-state BFS on `model`.
pub fn check_bfs<M: BfsModel>(model: &M, config: &BfsConfig) -> BfsReport {
    let t0 = Instant::now();
    let threads = config.threads.max(1);
    let visited = FingerprintTable::new(config.slots);

    let mut init_states = Vec::new();
    model.init(&mut init_states);

    let mut frontier: Vec<Vec<M::State>> = Vec::new();
    let mut init_chunk = Vec::with_capacity(init_states.len());
    let mut generated_states: u64 = 0;
    let mut distinct_states: u64 = 0;
    let mut table_full = false;
    let mut all_violations: BTreeMap<ViolationKind, (u64, usize)> = BTreeMap::new();

    for st in init_states {
        generated_states += 1;
        match visited.insert(model.fingerprint(&st)) {
            InsertResult::Present => continue,
            InsertResult::TableFull => {
                table_full = true;
                break;
            }
            InsertResult::Inserted => {
                distinct_states += 1;
                if let Some(inv) = model.check_invariants(&st) {
                    record_global(&mut all_violations, ViolationKind::Invariant(inv.to_string()), 0);
                    if !config.continue_past_violations {
                        break;
                    }
                }
                init_chunk.push(st);
            }
        }
    }
    if !init_chunk.is_empty() {
        frontier.push(init_chunk);
    }

    let mut depth: usize = 0;
    let stop_flag = AtomicBool::new(
        table_full || (!config.continue_past_violations && !all_violations.is_empty()),
    );

    while !frontier.is_empty() && !stop_flag.load(Ordering::Relaxed) {
        if let Some(max_d) = config.max_depth {
            if depth >= max_d {
                break;
            }
        }
        let next_depth = depth + 1;
        let check_deadlocks = config.check_deadlocks;
        let cont = config.continue_past_violations;

        let workers = par_over(
            &frontier,
            threads,
            WorkerAcc::<M::State>::new,
            |acc, state| {
                if !cont && stop_flag.load(Ordering::Relaxed) {
                    return;
                }
                let mut succ_count: u32 = 0;
                model.successors(state, &mut |_action, next_st| {
                    succ_count += 1;
                    acc.generated += 1;
                    if acc.table_full {
                        return;
                    }
                    match visited.insert(model.fingerprint(&next_st)) {
                        InsertResult::Present => {}
                        InsertResult::TableFull => {
                            acc.table_full = true;
                            stop_flag.store(true, Ordering::Relaxed);
                        }
                        InsertResult::Inserted => {
                            acc.distinct += 1;
                            if let Some(inv) = model.check_invariants(&next_st) {
                                acc.record_violation(
                                    ViolationKind::Invariant(inv.to_string()),
                                    next_depth,
                                );
                                if !cont {
                                    stop_flag.store(true, Ordering::Relaxed);
                                    return;
                                }
                            }
                            acc.next.push(next_st);
                        }
                    }
                });

                if check_deadlocks && succ_count == 0 && !acc.table_full {
                    acc.record_violation(ViolationKind::Deadlock, depth);
                    if !cont {
                        stop_flag.store(true, Ordering::Relaxed);
                    }
                }
            },
        );

        let mut next_frontier = Vec::new();
        for w in workers {
            generated_states += w.generated;
            distinct_states += w.distinct;
            if w.table_full {
                table_full = true;
            }
            for (kind, (cnt, first_d)) in w.violations {
                all_violations
                    .entry(kind)
                    .and_modify(|(c, d)| {
                        *c += cnt;
                        if first_d < *d {
                            *d = first_d;
                        }
                    })
                    .or_insert((cnt, first_d));
            }
            for chunk in w.next.into_vecs() {
                if !chunk.is_empty() {
                    next_frontier.push(chunk);
                }
            }
        }

        if !next_frontier.is_empty() {
            depth = next_depth;
        }
        frontier = next_frontier;
    }

    // Reconstruct shortest traces for every violation kind discovered.
    let traces = if config.reconstruct_traces && !all_violations.is_empty() {
        reconstruct_traces(model, &all_violations, config.check_deadlocks, config.trace_limit)
    } else {
        HashMap::new()
    };

    let violations: Vec<ViolationReport> = all_violations
        .into_iter()
        .map(|(kind, (failing_states, first_depth))| {
            let trace = traces.get(&kind).cloned();
            ViolationReport {
                kind,
                failing_states,
                first_depth,
                trace,
            }
        })
        .collect();

    let elapsed_s = t0.elapsed().as_secs_f64();
    let status = if table_full {
        BfsStatus::TableFull
    } else if !violations.is_empty() {
        BfsStatus::Violations
    } else {
        BfsStatus::Ok
    };

    BfsReport {
        status,
        distinct_states,
        generated_states,
        depth,
        threads,
        elapsed_ms: elapsed_s * 1_000.0,
        states_per_sec: if elapsed_s > 0.0 {
            distinct_states as f64 / elapsed_s
        } else {
            distinct_states as f64
        },
        violations,
    }
}

fn record_global(
    map: &mut BTreeMap<ViolationKind, (u64, usize)>,
    kind: ViolationKind,
    depth: usize,
) {
    map.entry(kind)
        .and_modify(|(c, d)| {
            *c += 1;
            if depth < *d {
                *d = depth;
            }
        })
        .or_insert((1, depth));
}

struct TraceNode<St, Act> {
    state: St,
    parent: Option<usize>,
    action: Option<Act>,
    depth: usize,
}

/// Targeted level-order re-BFS to reconstruct one guaranteed shortest trace per violation kind.
fn reconstruct_traces<M: BfsModel>(
    model: &M,
    targets: &BTreeMap<ViolationKind, (u64, usize)>,
    check_deadlocks: bool,
    trace_limit: usize,
) -> HashMap<ViolationKind, Vec<TraceStep>> {
    let max_target_depth = targets.values().map(|&(_, d)| d).max().unwrap_or(0);
    let mut remaining: HashSet<ViolationKind> = targets.keys().cloned().collect();
    let mut found: HashMap<ViolationKind, Vec<TraceStep>> = HashMap::new();

    let mut nodes: Vec<TraceNode<M::State, M::Action>> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();

    let mut init_states = Vec::new();
    model.init(&mut init_states);
    for st in init_states {
        if nodes.len() >= trace_limit {
            break;
        }
        let fp = model.fingerprint(&st);
        if !seen.insert(fp) {
            continue;
        }
        let idx = nodes.len();
        nodes.push(TraceNode {
            state: st,
            parent: None,
            action: None,
            depth: 0,
        });
        if let Some(inv) = model.check_invariants(&st) {
            let k = ViolationKind::Invariant(inv.to_string());
            if remaining.remove(&k) {
                found.insert(k, unwind_trace(model, &nodes, idx));
            }
        }
    }

    let mut cursor = 0usize;
    while cursor < nodes.len() && !remaining.is_empty() {
        let cur_state = nodes[cursor].state;
        let cur_depth = nodes[cursor].depth;

        if cur_depth > max_target_depth {
            break;
        }

        let mut succ_count = 0u32;
        model.successors(&cur_state, &mut |action, next_st| {
            succ_count += 1;
            if cur_depth >= max_target_depth || nodes.len() >= trace_limit {
                return;
            }
            let fp = model.fingerprint(&next_st);
            if !seen.insert(fp) {
                return;
            }
            let next_idx = nodes.len();
            nodes.push(TraceNode {
                state: next_st,
                parent: Some(cursor),
                action: Some(action),
                depth: cur_depth + 1,
            });
            if let Some(inv) = model.check_invariants(&next_st) {
                let k = ViolationKind::Invariant(inv.to_string());
                if remaining.remove(&k) {
                    found.insert(k, unwind_trace(model, &nodes, next_idx));
                }
            }
        });

        if check_deadlocks && succ_count == 0 && remaining.remove(&ViolationKind::Deadlock) {
            found.insert(ViolationKind::Deadlock, unwind_trace(model, &nodes, cursor));
        }

        cursor += 1;
    }

    found
}

fn unwind_trace<M: BfsModel>(
    model: &M,
    nodes: &[TraceNode<M::State, M::Action>],
    mut idx: usize,
) -> Vec<TraceStep> {
    let mut rev = Vec::new();
    loop {
        let n = &nodes[idx];
        rev.push(TraceStep {
            depth: n.depth,
            action: n.action.map(|a| model.fmt_action(&a)),
            state: model.fmt_state(&n.state),
        });
        match n.parent {
            Some(p) => idx = p,
            None => break,
        }
    }
    rev.reverse();
    rev
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple bounded counter + fault-flag model to test invariants, deadlocks,
    /// `--continue` mode, and shortest-trace reconstruction.
    struct CounterModel {
        limit: u8,
        deadlock_at: Option<u8>,
        inv_max: u8,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CounterAct {
        Inc,
        Reset,
        JumpTwo,
    }

    impl BfsModel for CounterModel {
        type State = u64;
        type Action = CounterAct;

        fn init(&self, out: &mut Vec<Self::State>) {
            out.push(0);
        }

        fn fingerprint(&self, state: &Self::State) -> u64 {
            mix64(*state)
        }

        fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State)) {
            let x = *state as u8;
            if self.deadlock_at == Some(x) {
                return;
            }
            if x < self.limit {
                emit(CounterAct::Inc, (x + 1) as u64);
            }
            if x + 2 <= self.limit {
                emit(CounterAct::JumpTwo, (x + 2) as u64);
            }
            if x > 0 {
                emit(CounterAct::Reset, 0);
            }
        }

        fn check_invariants(&self, state: &Self::State) -> Option<&'static str> {
            if (*state as u8) > self.inv_max {
                Some("BoundOk")
            } else {
                None
            }
        }

        fn fmt_state(&self, state: &Self::State) -> String {
            format!("x={state}")
        }

        fn fmt_action(&self, action: &Self::Action) -> String {
            match action {
                CounterAct::Inc => "Inc".into(),
                CounterAct::Reset => "Reset".into(),
                CounterAct::JumpTwo => "JumpTwo".into(),
            }
        }
    }

    #[test]
    fn clean_model_explores_all_states_with_no_violations() {
        let m = CounterModel {
            limit: 10,
            deadlock_at: None,
            inv_max: 10,
        };
        let rep = check_bfs(&m, &BfsConfig::default());
        assert_eq!(rep.status, BfsStatus::Ok);
        assert_eq!(rep.distinct_states, 11);
        assert!(rep.violations.is_empty());
    }

    #[test]
    fn continue_mode_finds_both_invariant_and_deadlock_with_shortest_traces() {
        let m = CounterModel {
            limit: 6,
            deadlock_at: Some(6),
            inv_max: 4,
        };
        let cfg = BfsConfig {
            threads: 2,
            continue_past_violations: true,
            ..BfsConfig::default()
        };
        let rep = check_bfs(&m, &cfg);
        assert_eq!(rep.status, BfsStatus::Violations);
        assert_eq!(rep.distinct_states, 7);
        assert_eq!(rep.violations.len(), 2);

        let inv = rep
            .violations
            .iter()
            .find(|v| v.kind == ViolationKind::Invariant("BoundOk".into()))
            .expect("BoundOk violation");
        // States 5 and 6 violate x <= 4; shortest path to 5 is 0 -> 2 -> 4 -> 5 (depth 3)
        // or 0 -> 2 -> 3 -> 5 (depth 3).
        assert_eq!(inv.failing_states, 2);
        assert_eq!(inv.first_depth, 3);
        let inv_trace = inv.trace.as_ref().expect("trace");
        assert_eq!(inv_trace.len(), 4);
        assert_eq!(inv_trace.first().unwrap().state, "x=0");
        assert_eq!(inv_trace.last().unwrap().state, "x=5");

        let dl = rep
            .violations
            .iter()
            .find(|v| v.kind == ViolationKind::Deadlock)
            .expect("Deadlock violation");
        // Shortest path to 6 is 0 -> 2 -> 4 -> 6 (depth 3).
        assert_eq!(dl.failing_states, 1);
        assert_eq!(dl.first_depth, 3);
        let dl_trace = dl.trace.as_ref().expect("trace");
        assert_eq!(dl_trace.len(), 4);
        assert_eq!(dl_trace.last().unwrap().state, "x=6");
    }

    #[test]
    fn table_full_fails_closed() {
        let m = CounterModel {
            limit: 100,
            deadlock_at: None,
            inv_max: 100,
        };
        let cfg = BfsConfig {
            slots: 16,
            threads: 1,
            ..BfsConfig::default()
        };
        let rep = check_bfs(&m, &cfg);
        assert_eq!(rep.status, BfsStatus::TableFull);
    }

    /// Multi-core throughput test on a 4D discrete grid (32^4 = 1,048,576 states? Let's use
    /// 20^4 = 160,000 states so `cargo test` stays fast even in debug mode, while still
    /// exercising multi-core work stealing and lock-free deduplication).
    struct Grid4D(u8);

    impl BfsModel for Grid4D {
        type State = u64;
        type Action = u8;

        fn init(&self, out: &mut Vec<Self::State>) {
            out.push(0);
        }

        fn fingerprint(&self, state: &Self::State) -> u64 {
            mix64(*state)
        }

        fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State)) {
            let s = *state;
            let n = self.0 as u64;
            for dim in 0..4u8 {
                let shift = (dim as u64) * 8;
                let v = (s >> shift) & 0xff;
                if v + 1 < n {
                    emit(dim, s + (1u64 << shift));
                }
            }
        }

        fn check_invariants(&self, _state: &Self::State) -> Option<&'static str> {
            None
        }

        fn fmt_state(&self, state: &Self::State) -> String {
            format!("{state:#x}")
        }

        fn fmt_action(&self, action: &Self::Action) -> String {
            format!("dim{action}")
        }
    }

    #[test]
    fn multicore_matches_singlecore_exact_state_count() {
        let m = Grid4D(16); // 16^4 = 65,536 distinct states
        let r1 = check_bfs(
            &m,
            &BfsConfig {
                threads: 1,
                slots: 1 << 18,
                check_deadlocks: false,
                ..BfsConfig::default()
            },
        );
        let r4 = check_bfs(
            &m,
            &BfsConfig {
                threads: 4,
                slots: 1 << 18,
                check_deadlocks: false,
                ..BfsConfig::default()
            },
        );
        assert_eq!(r1.status, BfsStatus::Ok);
        assert_eq!(r4.status, BfsStatus::Ok);
        assert_eq!(r1.distinct_states, 65_536);
        assert_eq!(r4.distinct_states, 65_536);
        assert_eq!(r1.generated_states, r4.generated_states);
        assert_eq!(r1.depth, 60);
        assert_eq!(r4.depth, 60);
    }

    #[test]
    #[ignore]
    fn bench_1m_states_multicore_scaling() {
        let m = Grid4D(32); // 32^4 = 1,048,576 distinct states, ~4.06M transitions
        let max_t = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let mut thread_counts = vec![1, 2, 4, 8];
        thread_counts.retain(|&t| t <= max_t);
        if !thread_counts.contains(&max_t) {
            thread_counts.push(max_t);
        }
        for t in thread_counts {
            let rep = check_bfs(
                &m,
                &BfsConfig {
                    threads: t,
                    slots: 1 << 22, // 4,194,304 slots (~32 MiB, ~25% load factor)
                    check_deadlocks: false,
                    ..BfsConfig::default()
                },
            );
            assert_eq!(rep.status, BfsStatus::Ok);
            assert_eq!(rep.distinct_states, 1_048_576);
            println!(
                "BENCH_1M: threads={t:2} distinct={} generated={} elapsed_ms={:7.2} states_per_sec={:10.0}",
                rep.distinct_states, rep.generated_states, rep.elapsed_ms, rep.states_per_sec
            );
        }
    }
}
