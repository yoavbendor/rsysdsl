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
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysml_ir::{Model, StateDef, VerificationReport, VerificationStatus, VerificationVerdict};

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
    if h == 0 {
        1
    } else {
        h
    }
}

/// Sequential bit-packer into a single `u64` word. Eliminates manual bit-shift arithmetic
/// when packing `#[sysml::state]` enums, `@FMEA` fault booleans, and bounded counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct BitPacker {
    word: u64,
    offset: u32,
}

impl BitPacker {
    #[inline]
    pub const fn new() -> Self {
        Self { word: 0, offset: 0 }
    }

    /// Pack a single boolean flag (1 bit).
    #[inline]
    pub fn push_bool(&mut self, value: bool) -> &mut Self {
        debug_assert!(self.offset < 64, "BitPacker overflow (>64 bits)");
        if value {
            self.word |= 1u64 << self.offset;
        }
        self.offset += 1;
        self
    }

    /// Pack an unsigned integer in `0..(1 << bits)` using `bits` bits (`1..=64`).
    #[inline]
    pub fn push_bits(&mut self, value: u64, bits: u32) -> &mut Self {
        debug_assert!((1..=64).contains(&bits), "bits must be in 1..=64");
        debug_assert!(self.offset + bits <= 64, "BitPacker overflow (>64 bits)");
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        self.word |= (value & mask) << self.offset;
        self.offset += bits;
        self
    }

    /// Return the packed `u64` word.
    #[inline]
    pub const fn finish(self) -> u64 {
        self.word
    }
}

/// Sequential bit-unpacker mirroring [`BitPacker`] in the exact same field order.
#[derive(Clone, Copy, Debug)]
pub struct BitUnpacker {
    word: u64,
    offset: u32,
}

impl BitUnpacker {
    #[inline]
    pub const fn new(word: u64) -> Self {
        Self { word, offset: 0 }
    }

    /// Unpack a single boolean flag (1 bit).
    #[inline]
    pub fn next_bool(&mut self) -> bool {
        debug_assert!(self.offset < 64, "BitUnpacker overflow (>64 bits)");
        let v = ((self.word >> self.offset) & 1) != 0;
        self.offset += 1;
        v
    }

    /// Unpack an unsigned integer of `bits` bits (`1..=64`).
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> u64 {
        debug_assert!((1..=64).contains(&bits), "bits must be in 1..=64");
        debug_assert!(self.offset + bits <= 64, "BitUnpacker overflow (>64 bits)");
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        let v = (self.word >> self.offset) & mask;
        self.offset += bits;
        v
    }
}

/// A finite-state discrete model checked by [`check_bfs`] or [`check_dfid`].
///
/// For best throughput, pack `State` into a small `Copy` type (e.g. `u64` via [`BitPacker`]
/// or `[u64; N]`) with no heap pointers.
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

/// Overall outcome of a BFS or DFID check.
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

/// Complete JSON-serializable report returned by [`check_bfs`] and [`check_dfid`].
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
    /// Was every reachable state seen? Only then does "no violation" mean that there is none. `false`
    /// after a depth limit, a full table, or a stop at the first violation.
    pub exhaustive: bool,
}

impl BfsReport {
    /// Convert this BFS/DFID report into a [`sysml_ir::VerificationReport`] suitable for
    /// `rsysdsl trace-matrix` and safety audit pipelines.
    ///
    /// Each entry in `requirements` is `(req_id, req_name, satisfied_by)`. Any violation
    /// whose invariant name starts with `req_id` (e.g. `"MW-004:..."`) fails that
    /// requirement; a `TableFull` run marks all requirements as `Fail`. A requirement without a violation
    /// passes only when the search was exhaustive, and is `Skipped` otherwise.
    pub fn to_verification_report(
        &self,
        model: &str,
        scenario: &str,
        requirements: &[(&str, &str, &str)],
    ) -> VerificationReport {
        let mut verdicts = Vec::with_capacity(requirements.len() + 1);
        for &(req_id, req_name, satisfied_by) in requirements {
            let hit = self.violations.iter().find(|v| match &v.kind {
                ViolationKind::Invariant(name) => {
                    name == req_id || name.starts_with(&format!("{req_id}:"))
                }
                ViolationKind::Deadlock => false,
            });
            let (status, message, evidence) = if self.status == BfsStatus::TableFull {
                (
                    VerificationStatus::Fail,
                    format!(
                        "BFS fingerprint table full after {} distinct states",
                        self.distinct_states
                    ),
                    serde_json::json!({
                        "distinct_states": self.distinct_states,
                        "generated_states": self.generated_states,
                        "depth": self.depth,
                        "status": "table_full"
                    }),
                )
            } else if let Some(v) = hit {
                (
                    VerificationStatus::Fail,
                    format!(
                        "{} violated in {} state(s) (shortest counterexample depth {})",
                        req_id, v.failing_states, v.first_depth
                    ),
                    serde_json::json!({
                        "distinct_states": self.distinct_states,
                        "generated_states": self.generated_states,
                        "failing_states": v.failing_states,
                        "first_depth": v.first_depth,
                        "trace": v.trace
                    }),
                )
            } else if !self.exhaustive {
                (
                    VerificationStatus::Skipped,
                    format!(
                        "{} is not decided: the search stopped after {} states (depth {})",
                        req_id, self.distinct_states, self.depth
                    ),
                    serde_json::json!({
                        "distinct_states": self.distinct_states,
                        "generated_states": self.generated_states,
                        "depth": self.depth
                    }),
                )
            } else {
                (
                    VerificationStatus::Pass,
                    format!(
                        "{} holds across all {} reachable states (depth {})",
                        req_id, self.distinct_states, self.depth
                    ),
                    serde_json::json!({
                        "distinct_states": self.distinct_states,
                        "generated_states": self.generated_states,
                        "depth": self.depth
                    }),
                )
            };
            verdicts.push(VerificationVerdict {
                req_id: req_id.to_string(),
                req_name: req_name.to_string(),
                status,
                scenario: scenario.to_string(),
                satisfied_by: satisfied_by.to_string(),
                evidence,
                message,
            });
        }
        VerificationReport::from_verdicts(model, verdicts)
    }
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
        // `vec![0u64; cap]` routes through `calloc` so OS zero-pages are demand-faulted
        // in parallel by worker threads rather than eagerly zeroed on thread 0 (`warpspec` trick).
        let zeros: Box<[u64]> = vec![0u64; cap].into_boxed_slice();
        // SAFETY: `AtomicU64` has the exact same size, alignment, and valid zero-bit
        // representation as `u64` (guaranteed by `core::sync::atomic::AtomicU64`).
        let slots: Box<[AtomicU64]> =
            unsafe { Box::from_raw(Box::into_raw(zeros) as *mut [AtomicU64]) };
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
            let mut cur = slot.load(Ordering::Relaxed);
            if cur == 0 {
                match slot.compare_exchange(0, fp, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => return InsertResult::Inserted,
                    // Another thread was faster, perhaps with the same state.
                    Err(theirs) => cur = theirs,
                }
            }
            if cur == fp {
                return InsertResult::Present;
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
                    record(
                        &mut all_violations,
                        ViolationKind::Invariant(inv.to_string()),
                        1,
                        0,
                    );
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
                                let kind = ViolationKind::Invariant(inv.to_string());
                                record(&mut acc.violations, kind, 1, next_depth);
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
                    record(&mut acc.violations, ViolationKind::Deadlock, 1, depth);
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
                record(&mut all_violations, kind, cnt, first_d);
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
        reconstruct_traces(
            model,
            &all_violations,
            config.check_deadlocks,
            config.trace_limit,
        )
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

    let (elapsed_ms, states_per_sec) = speed(distinct_states, t0.elapsed());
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
        elapsed_ms,
        states_per_sec,
        violations,
        exhaustive: frontier.is_empty() && !stop_flag.into_inner(),
    }
}

/// Milliseconds, and states in a second.
fn speed(states: u64, elapsed: Duration) -> (f64, f64) {
    let seconds = elapsed.as_secs_f64();
    let per_second = if seconds > 0.0 {
        states as f64 / seconds
    } else {
        states as f64
    };
    (seconds * 1_000.0, per_second)
}

/// Count `n` more states with this violation. The search goes level by level, so the first depth seen is
/// the smallest.
fn record(
    found: &mut BTreeMap<ViolationKind, (u64, usize)>,
    kind: ViolationKind,
    n: u64,
    depth: usize,
) {
    found.entry(kind).or_insert((0, depth)).0 += n;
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

// =============================================================================
// Bounded-Depth Iterative Deepening (DFID) — low-RAM alternative to BFS
// =============================================================================

/// The steps from an initial state: each state, and the action that led to it.
type Path<St, Act> = Vec<(Option<Act>, St)>;

/// Depth-first iterative deepening (`warpspec --dfid N` style): explores all behaviors
/// up to `max_depth` transitions with zero BFS frontier in RAM, stopping at the first
/// invariant or deadlock violation with a guaranteed shortest counterexample directly
/// from the DFS stack.
pub fn check_dfid<M: BfsModel>(model: &M, max_depth: usize, check_deadlocks: bool) -> BfsReport {
    let t0 = Instant::now();
    // Map fingerprint -> shortest depth at which it was discovered.
    let mut best_depth: HashMap<u64, usize> = HashMap::new();
    let mut generated_states: u64 = 0;

    let mut init_states = Vec::new();
    model.init(&mut init_states);

    let mut unique_inits = Vec::new();
    for st in init_states {
        generated_states += 1;
        let fp = model.fingerprint(&st);
        if best_depth.contains_key(&fp) {
            continue;
        }
        best_depth.insert(fp, 0);
        if let Some(inv) = model.check_invariants(&st) {
            let distinct = best_depth.len() as u64;
            let (elapsed_ms, states_per_sec) = speed(distinct, t0.elapsed());
            return BfsReport {
                status: BfsStatus::Violations,
                distinct_states: distinct,
                generated_states,
                depth: 0,
                threads: 1,
                elapsed_ms,
                states_per_sec,
                exhaustive: false,
                violations: vec![ViolationReport {
                    kind: ViolationKind::Invariant(inv.to_string()),
                    failing_states: 1,
                    first_depth: 0,
                    trace: Some(vec![TraceStep {
                        depth: 0,
                        action: None,
                        state: model.fmt_state(&st),
                    }]),
                }],
            };
        }
        unique_inits.push(st);
    }

    struct DfidOutcome<St, Act> {
        violation: Option<(ViolationKind, Path<St, Act>)>,
        found_new_at_limit: bool,
    }

    #[allow(clippy::too_many_arguments)]
    fn dfs<M: BfsModel>(
        model: &M,
        state: M::State,
        depth: usize,
        limit: usize,
        check_deadlocks: bool,
        best_depth: &mut HashMap<u64, usize>,
        generated: &mut u64,
        stack: &mut Vec<(Option<M::Action>, M::State)>,
        out: &mut DfidOutcome<M::State, M::Action>,
    ) {
        if out.violation.is_some() || depth >= limit {
            return;
        }
        let mut succs: Vec<(M::Action, M::State)> = Vec::new();
        model.successors(&state, &mut |act, next| {
            *generated += 1;
            succs.push((act, next));
        });
        if check_deadlocks && succs.is_empty() {
            out.violation = Some((ViolationKind::Deadlock, stack.clone()));
            return;
        }
        for (act, next) in succs {
            if out.violation.is_some() {
                return;
            }
            let fp = model.fingerprint(&next);
            let next_d = depth + 1;
            match best_depth.get(&fp).copied() {
                Some(prev_d) if prev_d < next_d => continue, // already reached strictly shallower
                Some(_) => {
                    // Reached at same depth in an earlier iteration; re-expand only if deeper limit remains.
                    if next_d < limit {
                        stack.push((Some(act), next));
                        dfs(
                            model,
                            next,
                            next_d,
                            limit,
                            check_deadlocks,
                            best_depth,
                            generated,
                            stack,
                            out,
                        );
                        stack.pop();
                    }
                }
                None => {
                    best_depth.insert(fp, next_d);
                    out.found_new_at_limit = true;
                    stack.push((Some(act), next));
                    if let Some(inv) = model.check_invariants(&next) {
                        out.violation =
                            Some((ViolationKind::Invariant(inv.to_string()), stack.clone()));
                        stack.pop();
                        return;
                    }
                    dfs(
                        model,
                        next,
                        next_d,
                        limit,
                        check_deadlocks,
                        best_depth,
                        generated,
                        stack,
                        out,
                    );
                    stack.pop();
                }
            }
        }
    }

    let mut reached_depth = 0usize;
    let mut final_violation: Option<ViolationReport> = None;
    let mut exhaustive = false;

    for limit in 1..=max_depth {
        let mut out = DfidOutcome {
            violation: None,
            found_new_at_limit: false,
        };
        for &init in &unique_inits {
            let mut stack = vec![(None, init)];
            dfs(
                model,
                init,
                0,
                limit,
                check_deadlocks,
                &mut best_depth,
                &mut generated_states,
                &mut stack,
                &mut out,
            );
            if out.violation.is_some() {
                break;
            }
        }
        if let Some((kind, path)) = out.violation {
            let first_depth = path.len().saturating_sub(1);
            reached_depth = first_depth;
            let trace = path
                .into_iter()
                .enumerate()
                .map(|(d, (act, st))| TraceStep {
                    depth: d,
                    action: act.map(|a| model.fmt_action(&a)),
                    state: model.fmt_state(&st),
                })
                .collect();
            final_violation = Some(ViolationReport {
                kind,
                failing_states: 1,
                first_depth,
                trace: Some(trace),
            });
            break;
        }
        if out.found_new_at_limit {
            reached_depth = limit;
        } else {
            exhaustive = true; // no new state: all were seen
            break;
        }
    }

    let distinct = best_depth.len() as u64;
    let (elapsed_ms, states_per_sec) = speed(distinct, t0.elapsed());
    let (status, violations) = match final_violation {
        Some(v) => (BfsStatus::Violations, vec![v]),
        None => (BfsStatus::Ok, Vec::new()),
    };
    BfsReport {
        status,
        distinct_states: distinct,
        generated_states,
        depth: reached_depth,
        threads: 1,
        elapsed_ms,
        states_per_sec,
        violations,
        exhaustive,
    }
}

// =============================================================================
// Registry for `rsysdsl model-check`
// =============================================================================

/// Metadata + runner for one registered discrete model check (mirrors `RegisteredScenario`).
#[derive(Serialize)]
pub struct RegisteredBfsCheck {
    /// Primary CLI name (e.g. `"microwave-single-fault"`).
    pub name: &'static str,
    /// Short aliases accepted by `--check`.
    pub aliases: &'static [&'static str],
    /// SysML v2 model package name.
    pub model: &'static str,
    /// Human-readable description.
    pub description: &'static str,
    /// Expected outcome (`BfsStatus::Ok` for safe configs, `BfsStatus::Violations` for
    /// fault-injection cut-set demonstrations).
    pub expect_status: BfsStatus,
    /// Runner callback receiving `(BfsConfig, Option<usize /* dfid_depth */>)`.
    #[serde(skip)]
    pub run: fn(BfsConfig, Option<usize>) -> BfsReport,
}

impl RegisteredBfsCheck {
    pub fn matches(&self, query: &str) -> bool {
        self.name == query || self.aliases.contains(&query)
    }

    pub fn meets_expectation(&self, report: &BfsReport) -> bool {
        report.status == self.expect_status
    }
}

/// Collection of registered executable discrete model checks.
#[derive(Default)]
pub struct BfsRegistry {
    checks: Vec<RegisteredBfsCheck>,
}

impl BfsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn extend(&mut self, checks: impl IntoIterator<Item = RegisteredBfsCheck>) {
        self.checks.extend(checks);
    }

    pub fn iter(&self) -> impl Iterator<Item = &RegisteredBfsCheck> {
        self.checks.iter()
    }

    pub fn find(&self, query: &str) -> Option<&RegisteredBfsCheck> {
        self.checks.iter().find(|c| c.matches(query))
    }
}

// =============================================================================
// IR-level StateDef Reachability & Deadlock Checker (works on any `.sysml`)
// =============================================================================

/// Result of running explicit-state BFS on one SysML v2 `state def` in a [`sysml_ir::Model`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrStateMachineReport {
    pub package: String,
    pub state_machine: String,
    pub initial_state: Option<String>,
    pub declared_states: usize,
    pub reachable_states: usize,
    pub unreachable_states: Vec<String>,
    /// States with 0 outgoing transitions (deadlocks / sinks).
    pub sink_states: Vec<String>,
    /// Sink states that do NOT match any `@SafetyGoal { safeState = ... }` in the model.
    pub non_safe_sink_states: Vec<String>,
    pub bfs: BfsReport,
}

/// Collect all `@SafetyGoal` `safeState` names declared anywhere in `model` (lowercased
/// for case-insensitive matching against `StateUsage.name`, e.g. `doorOpenCutoff` vs `DoorOpenCutoff`).
fn collect_declared_safe_states(model: &Model) -> HashSet<String> {
    fn walk_pkg(pkg: &sysml_ir::Package, safe: &mut HashSet<String>) {
        for m in &pkg.members {
            match m {
                sysml_ir::PackageMember::Package(sub) => walk_pkg(sub, safe),
                sysml_ir::PackageMember::RequirementDef(req) => {
                    if let Some(sg) = &req.safety_goal {
                        if !sg.safe_state.is_empty() {
                            safe.insert(sg.safe_state.to_ascii_lowercase());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut safe = HashSet::new();
    for pkg in &model.packages {
        walk_pkg(pkg, &mut safe);
    }
    safe
}

struct IrFsmModel<'a> {
    state_names: Vec<&'a str>,
    init_idx: usize,
    /// Adjacency list: `adj[src] = Vec<(transition_idx, dst_idx)>`.
    adj: Vec<Vec<(usize, usize)>>,
    trans_labels: Vec<String>,
}

impl<'a> BfsModel for IrFsmModel<'a> {
    type State = u64;
    type Action = u32;

    fn init(&self, out: &mut Vec<Self::State>) {
        out.push(self.init_idx as u64);
    }

    fn fingerprint(&self, state: &Self::State) -> u64 {
        mix64(*state + 1)
    }

    fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State)) {
        let idx = *state as usize;
        if let Some(edges) = self.adj.get(idx) {
            for &(t_idx, dst) in edges {
                emit(t_idx as u32, dst as u64);
            }
        }
    }

    fn check_invariants(&self, _state: &Self::State) -> Option<&'static str> {
        None
    }

    fn fmt_state(&self, state: &Self::State) -> String {
        self.state_names
            .get(*state as usize)
            .copied()
            .unwrap_or("<unknown>")
            .to_string()
    }

    fn fmt_action(&self, action: &Self::Action) -> String {
        self.trans_labels
            .get(*action as usize)
            .cloned()
            .unwrap_or_else(|| format!("t{action}"))
    }
}

/// Check every concrete `StateDef` in `model` using [`check_bfs`], returning reachability
/// and sink/deadlock reports (aware of `@SafetyGoal { safeState = ... }` declarations).
pub fn check_ir_state_machines(model: &Model) -> Vec<IrStateMachineReport> {
    fn walk_pkg(
        pkg: &sysml_ir::Package,
        safe_states: &HashSet<String>,
        reports: &mut Vec<IrStateMachineReport>,
    ) {
        for m in &pkg.members {
            match m {
                sysml_ir::PackageMember::Package(sub) => walk_pkg(sub, safe_states, reports),
                sysml_ir::PackageMember::StateDef(sd)
                    if !sd.is_abstract && !sd.states.is_empty() =>
                {
                    reports.push(check_one_state_def(&pkg.name, sd, safe_states));
                }
                _ => {}
            }
        }
    }
    let safe_states = collect_declared_safe_states(model);
    let mut reports = Vec::new();
    for pkg in &model.packages {
        walk_pkg(pkg, &safe_states, &mut reports);
    }
    reports
}

fn check_one_state_def(
    pkg_name: &str,
    sd: &StateDef,
    safe_states: &HashSet<String>,
) -> IrStateMachineReport {
    let state_names: Vec<&str> = sd.states.iter().map(|s| s.name.as_str()).collect();
    let name_to_idx: HashMap<&str, usize> = state_names
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect();

    let init_idx = sd
        .initial_state
        .as_deref()
        .and_then(|n| name_to_idx.get(n).copied())
        .unwrap_or(0);

    let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); state_names.len()];
    let mut trans_labels: Vec<String> = Vec::with_capacity(sd.transitions.len());

    for (t_idx, tr) in sd.transitions.iter().enumerate() {
        let label = match (&tr.trigger_text(), &tr.guard) {
            (Some(trig), Some(g)) => format!("on {trig} [{g}] -> {}", tr.target),
            (Some(trig), None) => format!("on {trig} -> {}", tr.target),
            (None, Some(g)) => format!("[{g}] -> {}", tr.target),
            (None, None) => format!("-> {}", tr.target),
        };
        trans_labels.push(label);
        if let (Some(&src), Some(&dst)) = (
            name_to_idx.get(tr.source.as_str()),
            name_to_idx.get(tr.target.as_str()),
        ) {
            adj[src].push((t_idx, dst));
        }
    }

    // Track exact reachable indices with a lightweight BFS over `IrFsmModel`.
    let fsm = IrFsmModel {
        state_names: state_names.clone(),
        init_idx,
        adj: adj.clone(),
        trans_labels,
    };
    let bfs = check_bfs(
        &fsm,
        &BfsConfig {
            threads: 1,
            slots: (state_names.len() * 4).max(64).next_power_of_two(),
            check_deadlocks: true,
            continue_past_violations: true,
            reconstruct_traces: true,
            ..BfsConfig::default()
        },
    );

    // Compute exact reachable set to list unreachable & sink state names.
    let mut visited = vec![false; state_names.len()];
    let mut queue = std::collections::VecDeque::new();
    visited[init_idx] = true;
    queue.push_back(init_idx);
    while let Some(u) = queue.pop_front() {
        for &(_, v) in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                queue.push_back(v);
            }
        }
    }

    let unreachable_states: Vec<String> = state_names
        .iter()
        .enumerate()
        .filter(|&(i, _)| !visited[i])
        .map(|(_, &n)| n.to_string())
        .collect();

    let mut sink_states = Vec::new();
    let mut non_safe_sink_states = Vec::new();
    for (i, &name) in state_names.iter().enumerate() {
        if visited[i] && adj[i].is_empty() {
            sink_states.push(name.to_string());
            if !safe_states.contains(&name.to_ascii_lowercase()) {
                non_safe_sink_states.push(name.to_string());
            }
        }
    }

    IrStateMachineReport {
        package: pkg_name.to_string(),
        state_machine: sd.name.clone(),
        initial_state: sd
            .initial_state
            .clone()
            .or_else(|| Some(state_names[init_idx].to_string())),
        declared_states: state_names.len(),
        reachable_states: visited.iter().filter(|&&b| b).count(),
        unreachable_states,
        sink_states,
        non_safe_sink_states,
        bfs,
    }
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

        fn successors(
            &self,
            state: &Self::State,
            emit: &mut impl FnMut(Self::Action, Self::State),
        ) {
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
    fn a_trace_to_a_deadlock_ends_there_whatever_lies_deeper() {
        let m = CounterModel {
            limit: 6,
            deadlock_at: Some(2),
            inv_max: 4,
        };
        let cfg = BfsConfig {
            continue_past_violations: true,
            ..BfsConfig::default()
        };
        let found = check_bfs(&m, &cfg).violations;
        let stuck = found
            .iter()
            .find(|v| v.kind == ViolationKind::Deadlock)
            .unwrap();
        let states: Vec<_> = stuck
            .trace
            .iter()
            .flatten()
            .map(|s| s.state.as_str())
            .collect();
        assert_eq!(states, ["x=0", "x=2"]);
    }

    #[test]
    fn a_state_first_seen_by_a_detour_is_searched_again_by_the_short_way() {
        // 0, 2, 4, 6; the search goes to 2 by way of 1 first.
        let found = check_dfid(
            &CounterModel {
                limit: 6,
                deadlock_at: None,
                inv_max: 5,
            },
            10,
            true,
        );
        assert_eq!(found.violations[0].first_depth, 3);
        // The first state and the step from it.
        let found = check_dfid(
            &CounterModel {
                limit: 1,
                deadlock_at: None,
                inv_max: 1,
            },
            1,
            true,
        );
        assert_eq!((found.generated_states, found.distinct_states), (2, 2));
    }

    #[test]
    fn a_violation_in_the_first_state_ends_the_search_unless_told_to_go_on() {
        /// 0 is wrong; from each state to the next, up to 5.
        struct WrongStart;
        impl BfsModel for WrongStart {
            type State = u64;
            type Action = ();
            fn init(&self, out: &mut Vec<u64>) {
                out.extend([0, 0, 1]);
            }
            fn fingerprint(&self, state: &u64) -> u64 {
                mix64(*state)
            }
            fn successors(&self, state: &u64, emit: &mut impl FnMut((), u64)) {
                emit((), (state + 1).min(5));
            }
            fn check_invariants(&self, state: &u64) -> Option<&'static str> {
                (*state == 0).then_some("NotZero")
            }
            fn fmt_state(&self, state: &u64) -> String {
                state.to_string()
            }
            fn fmt_action(&self, _: &()) -> String {
                "next".into()
            }
        }
        let search = |go_on| {
            let cfg = BfsConfig {
                continue_past_violations: go_on,
                ..BfsConfig::default()
            };
            let found = check_bfs(&WrongStart, &cfg);
            assert_eq!(found.violations.len(), 1);
            assert_eq!(
                (
                    found.violations[0].failing_states,
                    found.violations[0].first_depth
                ),
                (1, 0)
            );
            (found.generated_states, found.distinct_states)
        };
        assert_eq!(search(false), (1, 1));
        // Three first states, of which two are the same, and a step from each of six.
        assert_eq!(search(true), (9, 6));
    }

    #[test]
    fn a_report_gives_each_requirement_its_own_verdict() {
        let m = CounterModel {
            limit: 6,
            deadlock_at: Some(6),
            inv_max: 4,
        };
        let cfg = BfsConfig {
            continue_past_violations: true,
            ..BfsConfig::default()
        };
        let mut found = check_bfs(&m, &cfg);
        let verdicts = |found: &BfsReport| {
            // `Bound` only starts like the violated `BoundOk`.
            let requirements = [
                ("BoundOk", "a", "P"),
                ("Bound", "b", "P"),
                ("R-1", "c", "P"),
            ];
            let report = found.to_verification_report("m", "s", &requirements);
            report
                .verdicts
                .iter()
                .map(|v| v.status == VerificationStatus::Pass)
                .collect::<Vec<_>>()
        };
        assert_eq!(verdicts(&found), [false, true, true]);
        // An invariant can say more after the id of its requirement.
        found.violations[0].kind = ViolationKind::Invariant("R-1: x <= 4".into());
        found.violations.truncate(1);
        assert_eq!(verdicts(&found), [true, true, false]);
        found.status = BfsStatus::TableFull;
        assert_eq!(verdicts(&found), [false, false, false]);
    }

    #[test]
    fn a_search_that_was_cut_short_proves_nothing() {
        let m = CounterModel {
            limit: 6,
            deadlock_at: None,
            inv_max: 4,
        };
        let shallow = BfsConfig {
            max_depth: Some(2),
            ..BfsConfig::default()
        };
        // To depth 2 (states 0 to 4) nothing is wrong. State 5 is.
        let seen = check_bfs(&m, &shallow);
        assert_eq!(
            (seen.status, seen.distinct_states, seen.depth),
            (BfsStatus::Ok, 5, 2)
        );
        let undecided = [
            seen,
            check_dfid(&m, 2, true),
            // Stopped at the first violation, of another requirement.
            check_bfs(&m, &BfsConfig::default()),
        ];
        for found in undecided {
            assert!(!found.exhaustive);
            let report = found.to_verification_report("m", "s", &[("Other", "a", "P")]);
            assert_eq!(report.verdicts[0].status, VerificationStatus::Skipped);
            assert!(!report.all_passed);
        }

        let fine = CounterModel { inv_max: 6, ..m };
        for found in [
            check_bfs(&fine, &BfsConfig::default()),
            check_dfid(&fine, 10, true),
        ] {
            assert_eq!((found.status, found.exhaustive), (BfsStatus::Ok, true));
        }
    }

    /// The values that the authors of SplitMix64 publish for seed 0. A weaker mixer still finds every
    /// state, but takes two states for one now and then, and says "proved" for less than it saw.
    #[test]
    fn the_mixer_is_splitmix64() {
        const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
        let outputs = [
            0xe220_a839_7b1d_cdaf,
            0x6e78_9e6a_a1b9_65f4,
            0x06c4_5d18_8009_454f,
        ];
        for (n, out) in (1u64..).zip(outputs) {
            assert_eq!(mix64(STEP.wrapping_mul(n)), out);
        }
    }

    #[test]
    fn a_fingerprint_depends_on_every_word_and_is_never_zero() {
        assert_eq!(fingerprint_words(&[0]), 1, "0 marks an empty slot");
        let mut seen: Vec<u64> = (0..100_000u64)
            .map(|n| fingerprint_words(&[n >> 8, n & 255]))
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 100_000);
        assert_ne!(fingerprint_words(&[1, 2]), fingerprint_words(&[2, 1]));
    }

    #[test]
    fn speed_is_states_in_a_second() {
        assert_eq!(speed(500, Duration::from_millis(250)), (250.0, 2000.0));
        assert_eq!(speed(500, Duration::ZERO), (0.0, 500.0));
    }

    #[test]
    fn a_word_holds_one_64_bit_field() {
        let packed = BitPacker::new().push_bits(u64::MAX - 1, 64).finish();
        assert_eq!(BitUnpacker::new(packed).next_bits(64), u64::MAX - 1);
    }

    /// Threads that insert the same states at the same time: each state is new exactly once.
    #[test]
    fn each_state_is_inserted_once_whoever_comes_first() {
        let table = FingerprintTable::new(1 << 16);
        let start = std::sync::Barrier::new(4);
        let insert_all = || {
            start.wait();
            let new = (1..=20_000).filter(|&n| table.insert(mix64(n)) == InsertResult::Inserted);
            new.count()
        };
        let new: usize = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4).map(|_| s.spawn(insert_all)).collect();
            threads.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert_eq!(new, 20_000);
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

        fn successors(
            &self,
            state: &Self::State,
            emit: &mut impl FnMut(Self::Action, Self::State),
        ) {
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

    #[test]
    fn bit_packer_roundtrips_booleans_and_fields() {
        let mut p = BitPacker::new();
        p.push_bits(3, 2)
            .push_bool(true)
            .push_bool(false)
            .push_bits(42, 6)
            .push_bits(0xbeef, 16);
        let word = p.finish();

        let mut u = BitUnpacker::new(word);
        assert_eq!(u.next_bits(2), 3);
        assert!(u.next_bool());
        assert!(!u.next_bool());
        assert_eq!(u.next_bits(6), 42);
        assert_eq!(u.next_bits(16), 0xbeef);
    }

    #[test]
    fn dfid_finds_shortest_counterexample_without_bfs_frontier() {
        let m = CounterModel {
            limit: 6,
            deadlock_at: Some(6),
            inv_max: 4,
        };
        // Within depth 2, max reachable is x=4 (0 -> 2 -> 4), so no violation yet.
        let r2 = check_dfid(&m, 2, true);
        assert_eq!(r2.status, BfsStatus::Ok);
        assert_eq!(r2.distinct_states, 5); // {0,1,2,3,4}

        // Within depth 5, finds x=5 at exact shortest depth 3.
        let r5 = check_dfid(&m, 5, true);
        assert_eq!(r5.status, BfsStatus::Violations);
        assert_eq!(r5.violations.len(), 1);
        assert_eq!(
            r5.violations[0].kind,
            ViolationKind::Invariant("BoundOk".into())
        );
        assert_eq!(r5.violations[0].first_depth, 3);
        let trace = r5.violations[0].trace.as_ref().expect("dfid trace");
        assert_eq!(trace.len(), 4);
        assert_eq!(trace.last().unwrap().state, "x=5");
    }

    #[test]
    fn ir_state_machine_checker_detects_unreachable_and_sink_states() {
        use sysml_ir::{Package, StateUsage, Transition};
        let sd = StateDef {
            name: "DemoFsm".into(),
            initial_state: Some("Idle".into()),
            states: vec![
                StateUsage {
                    name: "Idle".into(),
                    ..Default::default()
                },
                StateUsage {
                    name: "Active".into(),
                    ..Default::default()
                },
                StateUsage {
                    name: "Orphan".into(),
                    ..Default::default()
                },
                StateUsage {
                    name: "Stuck".into(),
                    ..Default::default()
                },
            ],
            transitions: vec![
                Transition {
                    source: "Idle".into(),
                    target: "Active".into(),
                    trigger: Some("Start".into()),
                    ..Default::default()
                },
                Transition {
                    source: "Active".into(),
                    target: "Stuck".into(),
                    trigger: Some("Fault".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let model = Model::new(vec![Package {
            name: "DemoPkg".into(),
            members: vec![sysml_ir::PackageMember::StateDef(sd)],
            ..Default::default()
        }]);
        let reports = check_ir_state_machines(&model);
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert_eq!(r.declared_states, 4);
        assert_eq!(r.reachable_states, 3);
        assert_eq!(r.unreachable_states, vec!["Orphan"]);
        assert_eq!(r.sink_states, vec!["Stuck"]);
        assert_eq!(r.non_safe_sink_states, vec!["Stuck"]);
    }

    /// Two ways lead through the machine to `Off`, the shorter one with a guard; `Off` is a safe state.
    #[test]
    fn a_state_machine_in_a_nested_package_is_searched_with_its_safe_states() {
        use sysml_ir::{
            Package, PackageMember, RequirementDef, SafetyGoalMeta, StateUsage, Transition,
        };
        let step =
            |source: &str, trigger: Option<&str>, guard: Option<&str>, target: &str| Transition {
                source: source.into(),
                trigger: trigger.map(Into::into),
                guard: guard.map(Into::into),
                target: target.into(),
                ..Default::default()
            };
        let state = |name: &str| StateUsage {
            name: name.into(),
            ..Default::default()
        };
        let machine = StateDef {
            name: "Lamp".into(),
            initial_state: Some("On".into()),
            states: ["Off", "On", "Dim"].map(state).into(),
            transitions: vec![
                step("On", None, None, "Dim"),
                step("Dim", None, Some("dark"), "Off"),
                step("On", Some("Press"), Some("x > 1"), "Off"),
            ],
            ..Default::default()
        };
        let goal = RequirementDef {
            name: "Safe".into(),
            safety_goal: Some(SafetyGoalMeta {
                safe_state: "off".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let not_checked = [
            StateDef {
                name: "Empty".into(),
                ..Default::default()
            },
            StateDef {
                is_abstract: true,
                ..machine.clone()
            },
        ];
        let mut members = vec![
            PackageMember::RequirementDef(goal),
            PackageMember::StateDef(machine),
        ];
        members.extend(not_checked.map(PackageMember::StateDef));
        let inner = Package {
            name: "Inner".into(),
            members,
            ..Default::default()
        };
        let outer = Package {
            members: vec![PackageMember::Package(inner)],
            ..Default::default()
        };

        let reports = check_ir_state_machines(&Model::new(vec![outer]));
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert_eq!((r.package.as_str(), r.reachable_states), ("Inner", 3));
        assert_eq!(
            (r.sink_states.as_slice(), r.non_safe_sink_states.len()),
            (&["Off".to_string()][..], 0)
        );
        // The search says the same as the count, and how one gets there.
        assert_eq!((r.bfs.distinct_states, r.bfs.exhaustive), (3, true));
        let trace = r.bfs.violations[0].trace.as_ref().unwrap();
        let steps: Vec<_> = trace
            .iter()
            .map(|t| (t.action.as_deref(), t.state.as_str()))
            .collect();
        assert_eq!(
            steps,
            [(None, "On"), (Some("on Press [x > 1] -> Off"), "Off")]
        );
    }

    #[test]
    fn a_registered_check_is_found_by_name_and_alias() {
        let run = |cfg: BfsConfig, _: Option<usize>| {
            check_bfs(
                &CounterModel {
                    limit: 3,
                    deadlock_at: None,
                    inv_max: 3,
                },
                &cfg,
            )
        };
        let check = |name, aliases, expect_status| RegisteredBfsCheck {
            name,
            aliases,
            model: "M",
            description: "",
            expect_status,
            run,
        };
        let mut all = BfsRegistry::new();
        all.extend([
            check("fine", &["f"], BfsStatus::Ok),
            check("broken", &["b"], BfsStatus::Violations),
        ]);
        assert_eq!(all.iter().count(), 2);
        assert!(all.find("x").is_none());
        let met = |query| {
            let found = all.find(query).unwrap();
            (
                found.name,
                found.meets_expectation(&(found.run)(BfsConfig::default(), None)),
            )
        };
        assert_eq!(
            (met("fine"), met("f"), met("b")),
            (("fine", true), ("fine", true), ("broken", false))
        );
    }
}
