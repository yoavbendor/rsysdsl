# Implementation Plan: Pure-Rust Discrete-Event Simulation (`sysml-sim::des`) & PTP/TSN Switching Pilot

## Goal Description

Extend `rsysdsl`'s pure-Rust, zero-external-dependency verification suite (`crates/sysml-sim`) with a **nanosecond-resolution Discrete-Event Simulation (DES) kernel (`sysml-sim::des`)** and a **PTP / TSN switched-network reference model + dual-engine runner (`ptp_switch` + `ptp_switch_sim`)**.

Today `crates/sysml-sim` provides two zero-dependency engines:
1. **Fixed-step continuous ODE runner** (`sysml_sim::Scenario`, `rk4_step`, `ZeroCrossing`) — suited for thermal, power, and flight dynamics.
2. **Multi-core explicit-state BFS/DFID model checker** (`sysml_sim::bfs`) — suited for exhaustive untimed protocol/failover verification.

Neither fits **timed packet-switched / IEEE 802.1AS (gPTP) networks**, where nanosecond–microsecond packet arrivals, egress strict-priority queuing, and residence-time jitter interact with second-scale PI clock servos and clock-aligned bursts.

This plan adds:
- **`sysml_sim::des`**: a compact (~250–350 LOC), deterministic, integer-nanosecond (`u64`) DES engine reusing existing `Monitor`, `Trace`, `RunResult`, `Verdict`, and `Registry` types (zero breaking changes to `rsysdsl verify` or `trace-matrix`).
- **`SysmlStdTiming`** in `crates/sysml-std`: reusable abstract PTP/TSN blocks, directed master/slave ports, and Ethernet timing link types (following the no-placeholder-defaults policy).
- **`examples/ptp_switch` + `examples/ptp_switch_sim`**: a dual-verified reference system that runs **both** `sysml_sim::bfs` (exhaustive BMCA / GM-loss failover safety) and `sysml_sim::des` (gPTP convergence + strict-priority QoS contention), **cross-validated against `yoavbendor/syncsim`'s published `baselines/*.json`** without taking Docker or ns-3 as a runtime dependency.

> [!NOTE]
> **Why Pure-Rust first, `syncsim` bridge second?**
> Bridging `rsysdsl` directly to `syncsim` at runtime pulls in Docker + ns-3.45 C++ builds, couples `sysml-ir` to `syncsim`'s implicit YAML conventions (derived IPs `10.<hops>.<nodeId>.1`, link-order port indices), and prevents mid-run co-simulation with `#[sysml::state]` machines. Instead, we use `syncsim/baselines/{gptp-spike,qos-test}.json` as a **numerical validation oracle** for the pure-Rust DES, and keep a standalone `syncsim` YAML exporter as an optional Phase 2 work package (`WP6`).

---

## User Review Required

> [!IMPORTANT]
> **1. Example location (`examples/ptp_switch` vs out-of-source `~/my_sys/ptp_switch`):**
> This plan places `ptp_switch` and `ptp_switch_sim` under `examples/` (matching `microwave` + `microwave_sim`) so they can be registered in `rsysdsl verify` and `rsysdsl model-check` and run in workspace CI. Confirm if you prefer them in `examples/` as an official repo showcase, or out-of-source first.

> [!IMPORTANT]
> **2. `sysml-std` placement (`SysmlStdTiming` vs extending `SysmlStdComms`):**
> This plan adds a dedicated `crates/sysml-std/src/timing.rs` (`SysmlStdTiming` package) rather than bloating `SysmlStdComms`, so existing models importing `SysmlStdComms::*` see zero diff. Confirm if you prefer a separate `SysmlStdTiming` package.

---

## Architecture & Agent Delegation Matrix (Budget-Aware)

To conserve high-tier model budget, every work package below is scoped with **explicit file boundaries, exact Rust signatures, and deterministic compiler/test gates** so smaller/cheaper agents (**Helium / Sonnet**) can implement and verify most of the plan autonomously.

```mermaid
flowchart LR
    subgraph Model["Declarative SysML v2 Model (No Sim Deps)"]
        STD["WP1: sysml-std::timing<br/>(SysmlStdTiming)"]
        MOD["WP2: examples/ptp_switch<br/>(Parts, Variants, States, Reqs)"]
        STD --> MOD
    end

    subgraph Engines["crates/sysml-sim (Pure Rust, 0 External Deps)"]
        DES["WP0: sysml_sim::des<br/>(u64 ns EventQueue + DesScenario)"]
        BFS["Existing: sysml_sim::bfs<br/>(Multi-core BFS/DFID)"]
    end

    subgraph Runner["examples/ptp_switch_sim"]
        R_BFS["WP3: bfs_bmca.rs<br/>(BMCA / GM-Loss Safety)"]
        R_DES["WP4: des_ptp.rs<br/>(gPTP Servo + QoS Queues)"]
    end

    ORACLE["syncsim/baselines/*.json<br/>(Validation Oracle Only)"]

    MOD --> R_BFS
    MOD --> R_DES
    BFS --> R_BFS
    DES --> R_DES
    ORACLE -.->|"cross-check"| R_DES
    R_BFS --> CLI["WP5: sysml-cli Wiring<br/>(verify + model-check)"]
    R_DES --> CLI
```

| WP | Scope | Recommended Agent | Why Safe to Delegate | Primary Deterministic Gate |
| --- | --- | --- | --- | --- |
| **WP0** | `crates/sysml-sim/src/des.rs` + `lib.rs` export | **Sonnet** | Exact trait/struct signatures given below; pure Rust stdlib (`BinaryHeap`, `Reverse`); self-contained unit tests. | `cargo test -p sysml-sim` |
| **WP1** | `crates/sysml-std/src/timing.rs` + `lib.rs` | **Helium or Sonnet** | Exact `#[sysml::*]` skeleton given; `rustc` + OMG stdlib audit (`sysml_std_validates_zero_errors_zero_warnings_against_omg_stdlib`) catches every mistake. | `cargo test -p sysml-std` |
| **WP2** | `examples/ptp_switch/` (model crate) | **Helium or Sonnet** | `rsysdsl check` + `rustc` + `audit --stdlib --strict` + `lint --strict` act as a complete oracle (see `MINI_SKILL.md`). | `rsysdsl check examples/ptp_switch` |
| **WP3** | `examples/ptp_switch_sim/src/bfs_bmca.rs` | **Sonnet** | Mirrors `examples/microwave_sim/src/bfs_proto.rs` directly using `BitPacker`/`BfsModel`. | `cargo test -p ptp-switch-sim bfs` |
| **WP4a** | `examples/ptp_switch_sim/src/des_ptp.rs` (clock + PI servo + 2-class priority queue) | **Sonnet** *(Architect review if tuning servo)* | Well-defined discrete-event physics; validated numerically against `syncsim/baselines/{gptp-spike,qos-test}.json`. | `cargo test -p ptp-switch-sim des` |
| **WP4b** | Extra scenarios, fault tests, evidence JSON formatting | **Helium** | Pure test/scenario expansion once `des_ptp.rs` core passes. | `cargo test -p ptp-switch-sim` |
| **WP5** | `Cargo.toml` + `crates/sysml-cli/src/main.rs` registration + backlog doc update | **Helium** | Mechanical 1-to-1 copy of `microwave_sim` registration lines. | `cargo test --workspace` + `rsysdsl verify --scenario all` + `rsysdsl model-check --check all` |
| **WP6** *(Phase 2, deferred)* | Optional `export-syncsim` YAML emitter | **Sonnet** | Only pick up if pcap / L3 TCAM / IPv6 wire-level parity is needed later. | `syncsim` CI check |

> [!TIP]
> **Delegation rule for Helium / Sonnet runs:** Give each agent **one WP at a time**, point it to this plan file + the single reference file listed in that WP, and require it to paste the exact gate command output before moving on.

---

## Proposed Changes

### WP0 — `sysml-sim::des` Core Discrete-Event Kernel
*Recommended agent: **Sonnet** | Reference: `crates/sysml-sim/src/lib.rs`, `crates/sysml-sim/src/monitor.rs`*

#### [NEW] [des.rs](file:///home/antigravity/yoavbendor/rsysdsl/crates/sysml-sim/src/des.rs)
#### [MODIFY] [lib.rs](file:///home/antigravity/yoavbendor/rsysdsl/crates/sysml-sim/src/lib.rs)

Add `pub mod des;` to `crates/sysml-sim/src/lib.rs` (no new Cargo dependencies).

Core types and trait in `crates/sysml-sim/src/des.rs`:
```rust
/// Monotonic simulation timestamp in integer nanoseconds (exact, no f64 drift).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SimTimeNs(pub u64);

impl SimTimeNs {
    pub const ZERO: Self = Self(0);
    pub const fn from_us(us: u64) -> Self { Self(us * 1_000) }
    pub const fn from_ms(ms: u64) -> Self { Self(ms * 1_000_000) }
    pub const fn from_s(s: u64) -> Self { Self(s * 1_000_000_000) }
    pub fn as_s(self) -> f64 { self.0 as f64 * 1e-9 }
}

/// Deterministic min-heap event queue ordered by `(time_ns, seq)`.
pub struct EventQueue<E> { /* BinaryHeap<Reverse<Scheduled<E>>> + next_seq: u64 */ }

impl<E> EventQueue<E> {
    pub fn new() -> Self;
    pub fn schedule(&mut self, at: SimTimeNs, event: E);
    pub fn schedule_after(&mut self, now: SimTimeNs, delay_ns: u64, event: E);
    pub fn pop(&mut self) -> Option<(SimTimeNs, E)>;
    pub fn peek_time(&self) -> Option<SimTimeNs>;
    pub fn is_empty(&self) -> bool;
    pub fn len(&self) -> usize;
}

/// Discrete-event verification scenario.
/// Reuses `Monitor<Self>`, `Trace`, `RunResult`, `Verdict`, and `RegisteredScenario`.
pub trait DesScenario: Sized + 'static {
    type Event;

    fn name(&self) -> &str;
    fn duration_ns(&self) -> SimTimeNs;
    fn requirement_ids(&self) -> Vec<String> {
        self.monitors().iter().map(|m| m.requirement_id().to_string()).collect()
    }
    /// Schedule initial events (timers, traffic generators, fault injections).
    fn initialize(&mut self, queue: &mut EventQueue<Self::Event>);
    /// Process one event at `now`; may schedule follow-up events on `queue`.
    fn handle_event(&mut self, now: SimTimeNs, event: Self::Event, queue: &mut EventQueue<Self::Event>);
    /// Optional periodic trace/monitor sampling interval (None = sample on every event).
    /// Recommended for high-rate packet sims (e.g., 125 ms) so `Trace` stays compact.
    fn sample_interval_ns(&self) -> Option<u64> { None }
    fn is_done(&self, _now: SimTimeNs) -> bool { false }
    fn finalize(&mut self, _now: SimTimeNs) {}
    fn signals(&self) -> Vec<(&'static str, f64)> { Vec::new() }
    fn mode(&self) -> Option<&str> { None }
    fn monitors(&self) -> Vec<Monitor<Self>>;
}

/// Execute a `DesScenario` to `duration_ns()`, empty queue, or `is_done`.
pub fn run_des<S: DesScenario>(scenario: &mut S) -> RunResult;
```

Key design constraints:
- **Deterministic tie-breaking:** Same-timestamp events pop in exact FIFO insertion order (`seq: u64`).
- **Compact trace policy (inspired by `syncsim`):** When `sample_interval_ns()` is `Some(dt_ns)` (e.g. `125_000_000` ns = 125 ms), `run_des` records `Trace` samples and `EveryStep` monitors on those boundaries (plus `t = 0` and `t = end`), avoiding multi-million-sample `Trace` blowups during 100+ Mbps packet bursts.
- **Zero changes to `Monitor` or `VerificationReport`:** `run_des` reuses `MonitorState` from `monitor.rs` (make `pub(crate)` visibility work cleanly inside `sysml-sim`). `RunResult.dt_s` records `sample_interval_ns().unwrap_or(0) as f64 * 1e-9` and `RunResult.steps` records total events processed.

---

### WP1 — `sysml-std` Timing & Switched-Network Library
*Recommended agent: **Helium or Sonnet** | Reference: `crates/sysml-std/src/comms.rs`, `crates/sysml-std/src/lib.rs`*

#### [NEW] [timing.rs](file:///home/antigravity/yoavbendor/rsysdsl/crates/sysml-std/src/timing.rs)
#### [MODIFY] [lib.rs](file:///home/antigravity/yoavbendor/rsysdsl/crates/sysml-std/src/lib.rs)

Add `#[sysml::package(library, name = "SysmlStdTiming")]` importing `ScalarValues::*`, `SI::*`, `SysmlStdFlows::*`, `SysmlStdComms::*`, and register it in `std_packages()` + `prelude`.

Follow `sysml-std`'s **no-placeholder-defaults policy** on all abstract bases and flow items:
- **Items:**
  - `PtpSyncFrame` (`specializes(InfoFlow)`): `correction_field [s]`, `origin_timestamp [s]`.
  - `EthernetFrame` (`specializes(InfoFlow)`): `frame_bytes` (`dimensionless`), `priority_class` (`dimensionless`).
- **Ports:**
  - `PtpMasterPort` (directed `out_item: PtpSyncFrame`) — connects to `Conjugated<PtpMasterPort>` on slave ports so master→slave clock tree direction is **checked by `rustc`**.
  - `SwitchedEthernetPort` (`symmetric`, `inout_item: EthernetFrame`).
- **Interfaces:**
  - `PtpLink` (`abstract`, `specializes(DigitalBusChannel)`): `propagation_delay [s]`, `asymmetry [s]`, `queue_capacity` (`dimensionless`).
- **Abstract Parts:**
  - `PtpClockNode` (`abstract`): `oscillator_drift_ppm` (`dimensionless`), `sync_interval [s]`, `pdelay_interval [s]`.
  - `PtpGrandmaster` (`abstract`, `specializes(PtpClockNode)`): `master_port: PtpMasterPort`.
  - `TimeAwareBridge` (`abstract`, `specializes(PtpClockNode)`): `queue_capacity` (`dimensionless`), `untagged_priority_class` (`dimensionless`), `residence_time_budget [s]`, `slave_port: Conjugated<PtpMasterPort>`, `master_port: PtpMasterPort`.
  - `PtpEndStation` (`abstract`, `specializes(PtpClockNode)`): `slave_port: Conjugated<PtpMasterPort>`.
- **Pure `#[sysml::calc]` helpers:**
  - `serialization_delay_s(frame_bytes: f64, bit_rate_hz: f64) -> f64 { (frame_bytes * 8.0) / bit_rate_hz }`
  - `drift_offset_s(dt_s: f64, drift_ppm: f64) -> f64 { dt_s * drift_ppm * 1e-6 }`

---

### WP2 — Reference Model Crate `examples/ptp_switch/`
*Recommended agent: **Helium or Sonnet** | Reference: `examples/microwave/`, `.agents/skills/rsysdsl-modeling/MINI_SKILL.md`*

#### [NEW] [Cargo.toml](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch/Cargo.toml)
#### [NEW] [lib.rs](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch/src/lib.rs)
#### [NEW] [emit_ptp_switch.rs](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch/src/bin/emit_ptp_switch.rs)

Declarative SysML v2 model (zero sim dependencies) modeling a time-sensitive Ethernet LAN with:
- **Packages:** `PtpSwitchTypes`, `PtpSwitchRequirements`, `PtpSwitchArchitecture` (cleanly layered, 0 `rsysdsl lint --strict` warnings).
- **Parts & Connections:**
  - Primary & Backup `GrandmasterClock` (`drift_ppm = 0.0`), `CoreTimeAwareSwitch` (`drift_ppm = 50.0`, `queue_capacity = 10`, `untagged_priority_class = 0`), `SinkStation` (`drift_ppm = 150.0`), `HighPrioSensor` (`drift_ppm = 126.61`), `BestEffortNodeA` (`drift_ppm = -52.37`), `BestEffortNodeB` (`drift_ppm = 175.62`).
  - Wired via `FastEthernetPtpLink` (`bit_rate = 100e6 Hz`, `propagation_delay = 1e-6 s`, `queue_capacity = 10`).
  - `#[sysml::variation(of = CoreTimeAwareSwitch)]` `PtpQueuePolicyOption`: `PtpHighPrioritySwitch` (`untagged_priority_class = 0`) vs `PtpBestEffortSwitch` (`untagged_priority_class = 1`) — directly modeling the QoS tradeoff from `syncsim/ns3/sim/scenarios/qos-test.yaml`.
- **State Machine & FMEA:**
  - `#[sysml::state(subject = CoreTimeAwareSwitch)]` `PtpPortRole`: `Listening` (`#[sysml::initial]`), `Slave`, `Master`, `Passive`, `Holdover`, `Faulty`.
  - `#[sysml::fmea]` on `GrandmasterClock` (`GmSignalLoss`), `FastEthernetPtpLink` (`LinkDown`), and `CoreTimeAwareSwitch` (`EgressQueueOverflow`).
- **Requirements (all satisfied, 0 orphans, evidence attrs have no default):**
  - `PTP-001` (`SteadyStateSyncReq`): `actual_final_offset_s <= max_final_offset_s` (`2e-6 s`)
  - `PTP-002` (`CongestedPeakOffsetReq`): `actual_peak_offset_s <= max_peak_offset_s` (`150e-6 s`)
  - `PTP-003` (`ZeroPtpFrameDropsReq`): `actual_ptp_drops <= max_ptp_drops` (`0.0`, dimensionless)
  - `PTP-004` (`BmcaSingleMasterReq`): safety requirement for failover (no dual-master split-brain; enters `Holdover` on GM loss)

---

### WP3 — Exhaustive BMCA / Failover Model Check (`bfs_bmca.rs`)
*Recommended agent: **Sonnet** | Reference: `examples/microwave_sim/src/bfs_proto.rs`, `crates/sysml-sim/src/bfs.rs`*

#### [NEW] [Cargo.toml](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch_sim/Cargo.toml)
#### [NEW] [lib.rs](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch_sim/src/lib.rs)
#### [NEW] [bfs_bmca.rs](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch_sim/src/bfs_bmca.rs)

Implement `BmcaFailoverModel: BfsModel`:
- Pack state into a single `u64` via `BitPacker`:
  - `gm1_alive: bool`, `gm2_alive: bool`, `gm1_link_up: bool`, `gm2_link_up: bool`
  - `gm1_role: 2 bits`, `gm2_role: 2 bits`, `sw_port_role: 3 bits` (`PtpPortRole`)
  - `active_master_id: 2 bits` (`0=None/Holdover, 1=GM1, 2=GM2`)
  - `fault_budget_used: 2 bits` (bounded fault injection)
- **Invariants (`check_invariants`):**
  1. `PTP-004/no_dual_master`: `!(gm1_role == Master && gm2_role == Master)`
  2. `PTP-004/holdover_on_total_gm_loss`: when neither GM is reachable, `sw_port_role` must not claim `Slave` to a dead GM without transitioning to `Holdover`
- **Two registered `RegisteredBfsCheck`s:**
  1. `ptp_bmca_failover_nominal` (`expect_status: Ok`) — proves all reachable single/double-fault interleavings satisfy `PTP-004`.
  2. `ptp_bmca_broken_tiebreak` (`expect_status: Violations`) — disables priority tie-break between GM1 & GM2; proves BFS finds the dual-master split-brain violation with a shortest counterexample trace.

---

### WP4 — Pure-Rust gPTP + Strict-Priority Queue DES Runner (`des_ptp.rs`)
*Recommended agent: **Sonnet** for WP4a (core clock/servo/queue), **Helium** for WP4b (scenarios & tests) | Reference: `examples/microwave_sim/src/lib.rs`, `syncsim/baselines/{gptp-spike,qos-test}.json`*

#### [NEW] [des_ptp.rs](file:///home/antigravity/yoavbendor/rsysdsl/examples/ptp_switch_sim/src/des_ptp.rs)

1. **Pure-Rust gPTP + Switch Primitives (WP4a):**
   - `SteerableClock`: tracks `true_time_ns`, `local_offset_ns: f64`, `natural_drift_ppm: f64`, `servo_adj_ppm: f64`, `integral_err_ns: f64`, and a PI servo (`kp`, `ki`) updated on each `Sync` arrival after accounting for link `propagation_delay` + bridge `residence_time`.
   - `StrictPriorityPort`: 2 FIFO queues (`q0` high priority, `q1` best effort) with per-queue `capacity` (packets), `busy_until_ns: SimTimeNs`, `untagged_class: usize`, and counters (`enqueued`, `dequeued`, `dropped`, `ptp_dropped`, `max_sojourn_ns`). Serialization time uses `SysmlStdTiming::serialization_delay_s`.
   - `PtpNetworkScenario` implementing `sysml_sim::des::DesScenario`: pulls all node drifts, link rates/delays, queue capacities, and `untagged_priority_class` directly from `ptp_switch` model defaults!
2. **Three Registered Scenarios (WP4b, exposed via `scenarios() -> Vec<RegisteredScenario>`):**
   - **`ptp_gptp_spike`** (`expect_pass: true`, 20 s): 4-node topology (`gm -> sw(80ppm) -> {client1(200ppm), client2(-350ppm)}`).
     - Verifies `PTP-001` (`final_offset_us <= 2.0`) and checks qualitative + quantitative agreement with `syncsim/baselines/gptp-spike.json` (peaks ordered `|client2| > |client1| > |sw|`, all converging to `~0 us`).
   - **`ptp_qos_protected`** (`expect_pass: true`, 20 s, `PtpHighPrioritySwitch` with `untagged_class = 0`): 6-node oversubscribed egress (~142 Mbps into 100 Mbps, matching `qos-test.yaml`).
     - Verifies `PTP-002` (`peak_offset <= 150 us`) and `PTP-003` (`ptp_drops == 0`), cross-checked against `syncsim/baselines/qos-test.json` (`0` drops, `108.6 us` peak).
   - **`ptp_qos_unprotected`** (`expect_pass: false`, 20 s, `PtpBestEffortSwitch` with `untagged_class = 1`): same oversubscribed egress, but gPTP shares the best-effort bucket.
     - Proves monitors detect `PTP-002` / `PTP-003` violation (mirroring `syncsim`'s measured `670` gPTP drops and `1377.6 us` peak offset).

---

### WP5 — Workspace, CLI Wiring & Backlog Update
*Recommended agent: **Helium** | Reference: `Cargo.toml`, `crates/sysml-cli/src/main.rs`*

#### [MODIFY] [Cargo.toml](file:///home/antigravity/yoavbendor/rsysdsl/Cargo.toml)
- Add `examples/ptp_switch` and `examples/ptp_switch_sim` to `[workspace].members` and `[workspace.dependencies]`.

#### [MODIFY] [main.rs](file:///home/antigravity/yoavbendor/rsysdsl/crates/sysml-cli/src/main.rs)
- Register `ptp_switch_sim::scenarios()` in `verify_registry()`.
- Register `ptp_switch_sim::bfs_checks()` in `bfs_registry()`.
- Wire `ptp-switch` into `--verify` lookup (for `rsysdsl audit --model ptp-switch --verify` and `rsysdsl trace-matrix --model ptp-switch --verify`).

#### [MODIFY] [RUST_TRICKS_BACKLOG.md](file:///home/antigravity/yoavbendor/rsysdsl/docs/RUST_TRICKS_BACKLOG.md)
- Add a brief implemented bullet for `sysml-sim::des` (`u64` ns `BinaryHeap` deterministic DES kernel).

---

### WP6 (Deferred — Phase 2, Not in Initial Implementation)
- Optional `rsysdsl export-syncsim --files <model.sysml> -o <scenario.yaml>` subcommand or `sysml-sim-syncsim` crate for users who have `syncsim` / Docker installed and want ns-3.45 pcap + L3 TCAM/IPv6 verification. Explicitly deferred until Phase 1 (`WP0–WP5`) is proven in daily use.

---

## Verification Plan

### Automated Tests (Per-WP Gates)

```bash
# WP0: DES kernel determinism, tie-breaking, sampling, monitors
cargo test -p sysml-sim

# WP1: SysmlStdTiming OMG stdlib 0-error / 0-warning audit + calcs
cargo test -p sysml-std

# WP2: Declarative model compile, emit, strict OMG audit, strict lint
cargo test -p ptp-switch
cargo run -q -p sysml-cli -- check examples/ptp_switch --format markdown

# WP3 + WP4: Exhaustive BFS BMCA checks + pure-Rust gPTP/QoS DES checks (<1 s total)
cargo test -p ptp-switch-sim

# WP5: Full workspace + CLI integration
cargo test --workspace
cargo run -q -p sysml-cli -- verify --scenario ptp_gptp_spike
cargo run -q -p sysml-cli -- verify --scenario ptp_qos_protected
cargo run -q -p sysml-cli -- verify --scenario ptp_qos_unprotected
cargo run -q -p sysml-cli -- verify --scenario all
cargo run -q -p sysml-cli -- model-check --check all
cargo run -q -p sysml-cli -- trace-matrix --model ptp-switch --verify --format markdown
```

### Manual Verification
1. Inspect `rsysdsl trace-matrix --model ptp-switch --verify --format markdown` to confirm all 4 requirements (`PTP-001`..`PTP-004`) show live verification verdicts and evidence.
2. Generate the interactive diagram with trace playback (`rsysdsl verify --scenario ptp_qos_protected --trace target/ptp_qos.json` + `rsysdsl view --model ptp-switch --trace target/ptp_qos.json -o target/ptp_switch.html`) and verify signals render cleanly.
3. Compare `ptp_gptp_spike` and `ptp_qos_protected` vs `ptp_qos_unprotected` evidence numbers against `yoavbendor/syncsim/baselines/{gptp-spike,qos-test}.json`.
