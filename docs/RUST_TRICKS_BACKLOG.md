# Rust & Systems Tricks Backlog (`rsysdsl`)

A living backlog of concrete, low-dependency Rust and systems-programming techniques worth adopting across `rsysdsl` (especially `sysml-sim`, `sysml-cli`, `sysml-emit`, and `sysml-lift`).

**Rule:** Don't implement speculatively. Pick up an item when touching that area or when a real bottleneck/use-case hits its trigger condition, then check it off with the commit/file link.

---

## Implemented (from `warpspec` study & `proto/bfs-model-checker`)

- [x] **Lock-free open-addressed 64-bit fingerprint table (`AtomicU64`, `Ordering::Relaxed`, bounded linear probing, fail-closed `TableFull`)**
  - *Origin:* `praveenperera/warpspec` (`host/src/generated.rs`).
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`FingerprintTable`).
- [x] **`calloc`-backed zero-page demand-paged `FingerprintTable`**
  - *Origin:* `praveenperera/warpspec` (`host/src/generated.rs`).
  - *Why:* `vec![0u64; cap]` hits `calloc` on Linux/macOS so untouched pages stay unmapped (O(1) allocation, parallel page faults across worker threads instead of single-threaded eager zeroing).
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`FingerprintTable::new`).
- [x] **Zero-dep parallel work-stealing (`std::thread::scope` + `AtomicUsize` chunk claiming) & chunked per-thread frontiers (`Chunks<T>`)**
  - *Origin:* `praveenperera/warpspec` (`host/src/generated.rs` — `par_over` + `Chunks`).
  - *Why:* Avoids `rayon` dependency and prevents `Vec` doubling from briefly 2x-ing peak RAM on large BFS levels.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`par_over`, `Chunks`).
- [x] **Single-emit-site successor callback (`FnMut(Action, State)`)**
  - *Origin:* `praveenperera/warpspec` (`GenSink` / `One emit site`).
  - *Why:* Zero per-state `Vec` allocations on the BFS hot loop.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`BfsModel::successors`).
- [x] **Zero-overhead shortest counterexample trace reconstruction**
  - *Origin:* `praveenperera/warpspec` (`host/src/trace.rs`).
  - *Why:* Main BFS stores zero parent pointers; only on failure does a depth-bounded re-BFS reconstruct shortest traces.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`reconstruct_traces`).
- [x] **`--continue` exhaustive violation cataloging**
  - *Origin:* `praveenperera/warpspec` (`host/src/continue_check.rs`).
  - *Why:* Explores the full reachable graph in one pass, counting every distinct violated requirement/deadlock and reconstructing a shortest trace for each.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`BfsConfig::continue_past_violations`).
- [x] **Bounded-depth DFID (`check_dfid`)**
  - *Origin:* `praveenperera/warpspec` (`host/src/dfid.rs`).
  - *Why:* Checks all behaviors up to depth `N` with almost zero frontier RAM, pulling shortest counterexamples directly from the DFS stack.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`check_dfid`).
- [x] **Ergonomic bit-packing into `u64` (`BitPacker` / `BitUnpacker`)**
  - *Why:* Eliminates error-prone manual bit shifts/masks when packing `#[sysml::state]` enums + `@FMEA` fault booleans + bounded counters into fixed `Copy` state words.
  - *Where:* `crates/sysml-sim/src/bfs.rs` (`BitPacker`, `BitUnpacker`).
- [x] **Zero-dep integer-nanosecond Discrete-Event Simulation kernel (`sysml-sim::des`)**
  - *Why:* Enables multi-scale timed packet/gPTP/switch-queue simulation (`SimTimeNs(u64)`, deterministic `(time_ns, seq)` min-heap `EventQueue`, periodic compact trace sampling) reusing `Monitor`, `RunResult`, and `Registry` without Docker or ns-3 runtime dependencies.
  - *Where:* `crates/sysml-sim/src/des.rs`, `examples/ptp_switch_sim/src/des_ptp.rs`.

---

## Backlog (pick up when triggered)

- [ ] **Compact 6-byte/state bucketed visited set (`cset`) + 3-phase level expansion**
  - *Origin:* `praveenperera/warpspec` (`model/cset.rs`).
  - *Trigger:* Checking models with >50M distinct states where 8 bytes/slot at <=50% load (>800 MB) becomes RAM-bound.
  - *Idea:* Store truncated fingerprints in fixed-width cache-line buckets (~6 bytes/state at high load), expanding each level into a small temporary dedup table, filtering against the compact set, then batch-inserting.

- [ ] **Dynamic model ABI (`cdylib` vtable) for `rsysdsl model-check --lib <path>`**
  - *Origin:* `praveenperera/warpspec` (`host/src/model_abi.rs`).
  - *Trigger:* Out-of-source user crates (`~/my_sys/<name>`) wanting to run compiled `BfsModel` checks through the installed `rsysdsl` binary without recompiling `sysml-cli`.
  - *Idea:* Export a small `#[repr(C)]` vtable (`init`, `successors`, `invariants`, `fingerprint`, `fmt_state`, `fmt_action`) from a user `*_sim` crate compiled as `cdylib`, loaded via `libloading` behind an optional feature.

- [ ] **Compiled bitmask action dispatch + compile-time constant folding for `#[sysml::state]`**
  - *Origin:* `praveenperera/warpspec` (`docs/architecture.md` — "Staged evaluation" & "One emit site").
  - *Trigger:* Auto-generating `BfsModel` implementations directly from `#[sysml::state]` + `#[sysml::fmea]` via proc-macro or `sysml-emit`.
  - *Idea:* Compute an enabled-transition `u64` bitmask per state and iterate set bits via `mask.trailing_zeros()` / `mask &= mask - 1` so branch predictors stay hot.

- [ ] **Disk-spilled frontiers (`spill.rs`) & resumable checkpoints (`checkpoint.rs`)**
  - *Origin:* `praveenperera/warpspec` (`host/src/spill.rs`, `host/src/checkpoint.rs`).
  - *Trigger:* Long-running exhaustive sweeps (>100M states) on CI or laptops with bounded RAM.

- [ ] **On-the-fly CPU liveness / fairness checking (lasso detection)**
  - *Origin:* `praveenperera/warpspec` (`host/src/liveness.rs`).
  - *Trigger:* Verifying "always eventually returns to `Standby` / `SafeState`" (`[]<> P`) properties on SysML v2 mode machines (e.g., watchdog recovery, bus arbitration).

- [ ] **Arena / interned strings for `sysml-ir` & `sysml-lift` hot paths**
  - *Trigger:* Lifting or auditing large (>50-file) SysML v2 corpora where `String` cloning dominates wall time.
  - *Idea:* Intern package/type/port identifiers into `u32` handles during `audit` and `lint`, keeping `String` only at the JSON/SysML boundary.

---

## Backlog — Compile-Time Verification Oracle Patterns (Non-Rust Domains)

Patterns drawn from sibling projects that use `rustc` as a deterministic verification oracle for hardware, protocols, and workflows:

- [ ] **Phantom domain-tagged signals (`Signal<T, Domain>`) for safety & isolation crossings**
  - *Origin:* `samitbasu/rhdl` (`rhdl-core/src/types/signal.rs`, `domain.rs` — clock-domain crossing safety).
  - *Trigger:* Promoting `rsysdsl lint` rule `E004` (AI/QM data flowing into ASIL-C/D without a `SafetyGuardrail`) or galvanic power-domain isolation (`Hv230V` vs `Logic5V`) from CLI lint to `rustc` compile time.
  - *Idea:* Parameterize ports/items with a zero-sized domain marker so crossing domains without an explicit guardrail/isolator adapter is a `rustc` type error.

- [ ] **Automatic `#[derive(PackedState)]` bit-width & bit-packing for `BfsModel`**
  - *Origin:* `samitbasu/rhdl` (`#[derive(Digital)]` in `rhdl-core/src/types/digital.rs`).
  - *Trigger:* Adding 3+ executable `BfsModel` runners where hand-written `BitPacker`/`BitUnpacker` boilerplate becomes repetitive.
  - *Idea:* Derive exact `BITS: usize` and zero-allocation `pack(&self) -> [u64; N]` / `unpack` for structs and payload-bearing enums (including `#[sysml::state]` + `@FMEA` fault flags).

- [ ] **Hierarchical superstates (`SubstateOf` trait) + dual typestate/dynamic dispatch for `#[sysml::state]`**
  - *Origin:* `state-machines/state-machines-rs` (`SubstateOf` + `DynamicMachine` + non-consuming `can_<event>()`).
  - *Trigger:* Modeling SysML v2 composite/nested state machines (e.g., `Active::{Fill, Wash, Rinse}` sharing a single polymorphic `from: Active -> Fault` transition).
  - *Idea:* Emit `SubstateOf<Super>` trait bounds for compile-time polymorphic transitions alongside the existing `#![no_std]` runtime `dispatch_with()` / `step_with()` API.

- [ ] **Global choreography → local role projection & exclusive physical resource ownership**
  - *Origin:* `zakcutner/rumpsteak` / `rumpsteak-aura` (`choreography!` session types) & `svd2rust`/`embedded-hal` (pin ownership via move semantics).
  - *Trigger:* Verifying multi-subsystem message/handshake sequences (SysML v2 interactions) or enforcing 1-to-1 physical hardware pin / bus-slot allocation at `rustc` compile time.
  - *Idea:* Use Rust's affine move semantics so claiming a physical pin/slot or advancing a protocol step consumes the prior state and makes double-allocation or out-of-order handshakes compile errors. *(Note: enforces exclusivity only, not mandatory completion — see Guardrails below.)*

- [ ] **Compile-time static budget & FTTI checks via inline `const { assert!(...) }`**
  - *Origin:* Rust 1.79+ inline `const` blocks (CTFE).
  - *Trigger:* Catching violated static FTTI (`primary_latency + relay_latency <= ftti_ms`) or mass/power limits during `cargo check` without waiting for `rsysdsl budget` or `cargo test`.
  - *Idea:* Emit value-level `const { assert!(...); }` blocks from `#[sysml::require_constraint]` over `#[sysml::attr(default = ...)]` constants. Never use type-level `generic_const_exprs`.

---

## Guardrails — Where `rustc` Stops (Design Boundaries)

When adding new `rustc`-as-a-verification-oracle tricks to `rsysdsl`, respect three structural boundaries of Rust:

1. **Affine ≠ Linear (exclusivity yes, mandatory completion no):** Rust's move semantics enforce *at-most-once* (preventing double-allocation of a pin or double-send on a channel), **not** *exactly-once* — safe Rust can always drop or `mem::forget` a value. Never rely on `Drop` for safety obligations; use `rsysdsl audit`, `lint`, and `model-check` (BFS/DFID) for completeness, reachability, and "must reach safe state" proofs.
2. **Never use type-level `generic_const_exprs` for arithmetic:** Rust's type unifier cannot decide `N + M == M + N`. Keep compile-time numeric checks in value-level inline `const { assert!(...) }` blocks (CTFE) or `rsysdsl budget`/`refute`.
3. **Stay in the flat, terminating trait subset:** Rust's general trait solver is Turing-complete (`E0275` recursion limit). Keep generated contracts strictly non-recursive (flat marker traits, phantom domain tags, simple `const` asserts) so `cargo check` stays fast, predictable, and legible to small LLMs.


