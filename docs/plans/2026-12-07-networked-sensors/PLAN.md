# Execution plan: networked, gPTP-synchronized sensors with closed-loop control

Status: ready to execute (2026-12-07). Baseline: rsysdsl main 674e9f2.

Files:
- `crates/sysml-net/sysml/SysmlStdNet.sysml`: the library (shipped since P1; it was a draft in this folder);
- `crates/sysml-net/sysml/NetSensorsRef.sysml`: the Baseline8 reference configuration;
- `GAPS.md` (this folder): measured rsysdsl gaps and the status of each phase.

**Status (2026-12-07):** P0 done. P1 done, except the prefixed units (G8). P3 skeleton and the P5 state registry are done, with the acceptance numbers in `GAPS.md`. Usage: `crates/sysml-net/README.md`.

Both `.sysml` files validate with 0 errors and 0 warnings against the OMG stdlib (`rsysdsl validate --stdlib`).

## 1. Target system (as I read the request; editable)

| Dimension | Range | Notes |
|---|---|---|
| Sensors | 8, 16, 24, 32 | mixed classes |
| Sensor data rate | 2, 8, 32, 128 Mbit/s | 2/8 on 100BASE-T1, 32/128 on 1000BASE-T1 by default |
| Frame rate | 10, 20, 30 fps | hyperperiod 100 ms |
| Transmission | data spread over **90 %** of each frame slot (`activeFraction = 0.9`) | `paced`, `perLineBurst` or `singleBurst` |
| Transport | UDP over IPv4 or IPv6, some datagrams > MTU, so **IP fragmentation** | IPv4 in-path fragments, IPv6 source fragment header |
| Switches | 1, 2, 4, 6 | time-aware (802.1AS relay) or transparent |
| ECUs | 1, 2, 4 | all gPTP slaves except the GM. They consume streams and close loops to actuators. |
| Time sync | **one gPTP domain, P2P delay mechanism** | static GM (automotive style) or BMCA |
| Control | ECU loop: sensor → ECU → actuator → plant | time-triggered, event-triggered or LET; optional delay compensation from gPTP release timestamps |
| Requirements | everything editable and configurable; **all internal states observable** | |

I read "be" as *bandwidth*, "1,24 excuse" as *1/2/4 ECUs* and "eatable" as *editable*. Correct me if any of these is wrong.

### Reference numbers (Baseline8)

These are the golden values for the P2 analysis tests. Overhead = UDP/IP/VLAN/Ethernet headers plus preamble and inter-frame gap (IFG).

| Class | Bytes/frame | Datagrams/frame | Fragments/datagram | Wire overhead | Wire rate while active |
|---|---|---|---|---|---|
| A 2 Mbit/s @10 fps, 1472 B | 25 000 | 17 | 1 | 4.8 % | 2.3 Mbit/s |
| B 8 Mbit/s @20 fps, IPv6 8 KiB | 50 000 | 7 | 6 | 6.7 % | 9.5 Mbit/s |
| C 32 Mbit/s @30 fps, 1472 B | 133 333 | 91 | 1 | 4.8 % | 37.2 Mbit/s |
| D 128 Mbit/s @30 fps, 63 KiB | 533 333 | 9 | **44** | 4.3 % | 148.3 Mbit/s |

- **ecu1 link** (6 sensing streams): 276 Mbit/s average, 307 Mbit/s during the active window.
- **Coherent `singleBurst` at sw1 → ecu1:** backlog ≈ **608 kB**, last-byte delay ≈ **9.7 ms**. This is the critical instant at the 100 ms hyperperiod.
- **Coherent `perLineBurst`:** two D lines of 4167 B each give backlog ≈ 4.2 kB, i.e. ≈ 33 µs extra delay. **`paced`** is near zero.
- **gPTP at the highest priority is still blocked by one non-preemptable MTU frame:**
  - **12.3 µs per hop at 1 GbE**;
  - **123 µs at 100 Mbit/s**;
  - **≈ 1.1 µs with 802.3br preemption**.

  With *transparent* switches, the 1 µs sync requirement is therefore unreachable. With time-aware bridges, residence-time correction removes the blocking, leaving residence × rate-ratio error (1 ms × 10 ppm = 10 ns).
- **Fragment loss amplification:** a D datagram is lost if any one of its 44 fragments is lost, so P(datagram lost) ≈ 44 × P(frame lost). The receiver's reassembly timeout and buffer also become a resource that can overflow.

## 2. Architecture decisions (fixed for this plan)

1. **The SysML v2 text is the source of truth.**
   - Library: `SysmlStdNet`.
   - Configs: packages like `NetSensorsRef`.
   - The simulator reads the **IR lifted from SysML**. It does not wait for Rust DSL support (G13).
2. **One generic network simulator, built from the IR**, in a new crate `sysml-net`. It runs on the existing nanosecond kernel `sysml-sim::des` (`SimTimeNs`, `EventQueue`) and returns the existing `RunResult` / `Verdict` / `VerificationReport` contract. That way `rsysdsl verify` and `trace-matrix` work unchanged.
3. **Every simulator parameter is a SysmlStdNet attribute.** Any value can be overridden with `--set <qualified.path>=<value>`, and sweeps are `SweepAxis` lists. There are no hidden constants.
4. **Static analysis comes first and is reused.** `rsysdsl net-check` computes bounds. The simulator must stay within them (an oracle test), and `review` surfaces them as findings.
5. **Determinism.** Integer nanoseconds, SplitMix64 per entity seeded from `(seed, entity path)`, and identical output for an identical (config, seed) pair.

## 3. Phases

Each phase ends green in CI. CI includes the corpus Tier 2 harness: the lesson from PR #50 is to gate on Tier 2 ≥ baseline.

### P0: Model coverage and honest round-trip

Covers GAPS **G1–G7, G10–G12**. This is the prerequisite: without it the model can't carry streams, paths or bindings.

- **IR changes:**
  - add `MetadataUsage`, `FlowDef`, and `FlowUsage.{type_name, attributes, metadata}`;
  - add `AllocationUsage` in part defs and usages;
  - add `RefUsage` with `bound_to`;
  - add `attributes` on `PortUsage` and `ConnectionUsage`.
- **lift / emit / compare:** cover all of the above. Unit expressions must be emitted unquoted. Unknown members are always logged, and logged-unsupported means **not** fidelity_ok.
- **review:** library packages are exempt from orphan/unverified checks, and `satisfy` inside part usages counts.
- **Acceptance:**
  - `NetSensorsRef.sysml` + `SysmlStdNet.sysml` give `roundtrip-check` fidelity_ok **with** 0 unsupported;
  - re-emitted text re-validates with 0 errors and 0 warnings;
  - `review` gives PASS or NEEDS_FIXES with no false errors;
  - a regression test for every row of the GAPS table.

### P1: Library and configuration builder

- Move `SysmlStdNet.sysml` into a shipped library (done: `crates/sysml-net/sysml/`, auto-loaded by `validate`/`review`/`net-sim` when a file imports it).
- Add the `SysmlStdUnits` prefixed units (G8).
- **`rsysdsl net-config`** generates `NetSensorsRef`-shaped SysML for any point in the target space:

  ```
  --sensors 8|16|24|32
  --mix A:B:C:D
  --switches 1|2|4|6
  --topology star|line|tree|ring
  --ecus 1|2|4
  --gm ecu1
  --ip v4|v6|mixed
  --phases coherent|staggered|random
  --pattern ...
  --set path=value ...
  ```

  It writes explicit parts, links, `#stream` flows and allocations, with routing by shortest path, so the output is editable text.
- **Acceptance:**
  - every generated point validates with 0 errors and 0 warnings and round-trips losslessly;
  - Baseline8 regenerated by the builder is equivalent to the checked-in `NetSensorsRef.sysml`, compared on the elaborated network (nodes, links, streams, gPTP, run settings and requirements) rather than on the text.

### P2: `rsysdsl net-check` (static interference and bounds)

Checks per link, per egress port and per traffic class:

| Check | What it computes or flags |
|---|---|
| `link_overload` | average and active-window load vs link speed |
| `coherent_burst_backlog` | at each convergence port, using the critical instant over the hyperperiod |
| `buffer_overflow_risk` | per-queue and shared buffer |
| `sync_blocking` | non-preemptive blocking per hop vs the `SyncAccuracy` budget. Severity depends on the bridge kind and preemption. |
| `gptp_class_unprotected` | gPTP mapped to the same queue as bulk traffic |
| `fragmentation_amplification` | fragment count, loss amplification, reassembly buffer demand |
| `deadline_bound` | network-calculus delay bound (token-bucket arrival per stream, rate-latency service per class) vs `Stream.deadline` |
| `path_discontinuity` | allocations that don't form a connected path from source to target |

Output uses the review finding format, so the loop gate and the dossier get it for free.

**Acceptance:** golden tests reproduce every number in §1 to ±1 %, and the closed-form unit tests pass.

### P3: `sysml-net` generic network DES

| Entity | Behaviour |
|---|---|
| Talker | frame release on its **local `PtpClock`** (so sync error moves the bursts); patterns `paced`, `perLineBurst`, `singleBurst`; UDP packetization; IPv4/IPv6 fragmentation |
| Host | the `HostStack` latency distributions; NIC interrupt coalescing |
| Link | propagation, asymmetry, bit error rate (BER), full duplex |
| Bridge | store-and-forward or cut-through; fabric latency; **8 queues**; strict priority, credit-based (802.1Qav) and time-aware (802.1Qbv) shapers, with the gate control list phase-locked to its local clock; 802.3br preemption; per-queue and **shared buffer**; drops |
| gPTP (802.1AS, P2P) | full messages: Sync/Follow_Up and Pdelay_Req/Resp/Resp_Follow_Up; `neighborRateRatio`, `meanLinkDelay`; **residence-time correction** in time-aware bridges and none in transparent ones; timestamp point (PHY/MAC/software), resolution and jitter; servo state machine unlocked→locking→locked→holdover; `syncReceiptTimeout`; static GM or BMCA (reusing `examples/ptp_switch_sim/src/bfs_bmca.rs`) |
| Listener | fragment reassembly with timeout and buffer; per-frame delivery, deadline and loss accounting |

**Acceptance:**
1. Matches the `syncsim` baselines (`gptp-spike`, `qos-test`) within their published tolerances.
2. Never exceeds the P2 bounds in 1000 random seeds (oracle).
3. Reproduces §1:
   - Baseline8 coherent `singleBurst` backlog is 608 kB ± 5 %;
   - transparent switches give a sync error of ≥ 12 µs per hop;
   - time-aware bridges give < 100 ns.
4. Throughput: ≥ 1 M events/s on one core. Baseline8 for 10 s ≈ 2.5 M events, so it runs in a few seconds; 32 sensors × 6 switches stays under a minute.

### P4: Closed loop

- Hybrid kernel: the plant (`StateSpaceRepresentation` semantics, integrated with RK4 from one event to the next and with zero-crossing events) runs inside the DES.
- Controller per `ControlLoop`: time-triggered on the ECU's **local clock**, or event-triggered, or LET. Optional delay compensation uses the datagram's `releaseTimestamp`.
- Actuator: `commandTimeout` triggers the safe state.
- Reference plant: a lateral vehicle (bicycle model) or a generic second-order system.
- **Acceptance:**
  - IAE and stale-input count are reported per loop;
  - with zero network delay the loop matches an ideal discrete controller (to 1e-9);
  - delay compensation measurably reduces IAE under coherent bursts.

### P5: Total observability

- **State registry.** Every entity exposes its internal state under its **SysML qualified name**. For example:
  - `baseline8.sw1.egress[5].queues[4].occupancy`
  - `baseline8.c1.clock.servo.servoState`
  - `…offsetFromGm`, `…rateRatio`
  - gate state, CBS credit, reassembly buffers, loop state and plant state.
- **Levels** (`TraceLevel`; per-element override with `@Probe`):

  | Level | Content |
  |---|---|
  | `summary` | KPIs only |
  | `events` | state changes and drops |
  | `full` | every frame enqueue/dequeue/fragment/deliver, every gPTP message and timestamp |

- **Sinks:**
  - JSONL (compatible with the existing `RSYSDSL_TRACE` / `trace_watch`);
  - **columnar binary** (Arrow/Parquet behind a feature flag) for `full`: 32 sensors for 10 s at `full` is on the order of 10⁷ events, too much for JSONL;
  - **pcapng** of the frames, with synthetic headers, so Wireshark's gPTP and IPv4/IPv6 dissectors work;
  - a **capture window** (ring buffer flushed ± Δt around any monitor violation), so `full` detail is kept only where it matters.
- **Acceptance:**
  - any state at any time in a run can be queried (`rsysdsl net-sim query <run> <path> --at t`);
  - the pcap opens in Wireshark with gPTP decoded;
  - the same seed gives byte-identical traces.

### P6: Sweeps, worst-case search and report

- `rsysdsl net-sim --config <pkg> --sweep` covers the full target space, with N replications.
- **Worst-case phase search:** coherent phases, then a search over phase offsets and a clock step on the GM (which realigns every sensor) for the maximum backlog and maximum sync error.
- **Faults:**
  - link flap;
  - GM loss leading to holdover;
  - a node that floods the network (with and without 802.1Qci policing);
  - BER bursts;
  - reassembly-buffer exhaustion.
- **Mitigation matrix**, each item a config delta:
  - phase staggering;
  - Qbv windows aligned to the release times;
  - gPTP in its own class;
  - preemption;
  - paced vs burst transmission;
  - no fragmentation;
  - time-aware vs transparent bridges;
  - LET vs event-triggered control;
  - delay compensation.
- **Report:** a dashboard showing sync error, deadline misses, loss and loop IAE per configuration.
- **Acceptance:** a one-command run reproduces the report from the checked-in configs.

## 4. Order and parallelism

```
P0 ──► P1 ──► P2 ──────────────► P6
         └──► P3 ──► P4 ──► P5 ──┘
```

- P0 is the only hard blocker and is small: mostly IR, lift, emit and compare plumbing.
- P2 and P3 can run in parallel once P1 lands. P2's numbers become P3's oracle.
- The Rust DSL support (G13) runs in parallel and isn't on the critical path.

## 5. First concrete tasks (start now)

1. **P0-a:** IR plus lift for `FlowUsage` bodies and typing, and `MetadataUsage` (`#stream`). Add tests from `NetSensorsRef.sysml` lines with `#stream`.
2. **P0-b:** lift `allocate` and `ref :>>` in part defs and usages. Add tests.
3. **P0-c:** carry attributes on port and connection usages. Emit unit expressions unquoted (`bit/s`). Add tests.
4. **P0-d:** compare covers all of these, and logged-unsupported means not fidelity_ok. Add a test showing that the two plan files fail fidelity today and pass after P0-a..c.
5. **P2-a (can start in parallel, from hand-built IR):** the `net-check` packetization and load calculations, with golden tests from §1.
