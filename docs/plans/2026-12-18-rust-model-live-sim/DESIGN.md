# Rust model, live simulation: design note

Status: proposal, 2026-12-18; built in part (see Status, below section 10).

**Goal:** model the system and simulate it hand in hand. The rsysdsl Rust model is the
source of truth, and the network simulator runs straight from it, with no SysML input and no
string-typed intermediate on the way. Every simulated object carries its model instance, holding
all its values, static and dynamic. Packets are model instances too.

## 1. Decisions

1. **The Rust model is the source of truth.** It compiles only when it is consistent. SysML is
   an optional import and export, not an input to the simulator.
2. **No string-typed seam on the simulation path.** The simulator reads typed Rust values, not
   `sysml_ir::Model`, whose attributes are names and value strings matched at run time.
3. **Definition and instance are kept apart.**
   - A *definition* is a Rust type: attributes, their defaults, their laws.
   - An *instance* is a live value of that type, one per part (or per packet) per run.
   - Definitions are shared and never change. Instances change as the simulation runs.
4. **Every simulated object holds its model instance.**
   - The instance holds every value the model declares, static (price, shaping rate) and
     dynamic (temperature, queue occupancy, clock offset).
   - The simulator keeps only private scratch beside it (pending events, random-number state).
5. **Packets are item instances.**
   - The first bytes of each packet (its header window) are stored eagerly and are the header
     fields' storage.
   - The rest of the payload is built only when asked for.
6. **Drafts are allowed and visible.** An unfinished model compiles with warnings, simulates,
   and `net-check` lists what is still a draft.

## 2. Where we are

| What | Today |
|---|---|
| Rust DSL | `#[sysml::part]`, `port`, `interface`, `connect`, `allocate`, `item`, `requirement`, `tbd`, … A part is a plain Rust struct whose fields are its attributes. `default = …` becomes `Default`, so `GrandmasterClock::default()` is the model's instance (`examples/ptp_switch`). |
| Rust model → Rust simulator | `examples/ptp_switch_sim` reads the model's types directly. It is hand-written for a few scenarios (one congested port, two queues). |
| Generic network simulator | `crates/sysml-net` (PR #79, #80, #81): full 802.1AS, Pdelay on both ends, multicast, NIC shaping, pcapng, configuration checks, burst bounds. Its input is `sysml_ir::Model`; its network vocabulary (`SysmlStdNet`) and Baseline8 exist only as SysML text, lifted at run time. `elaborate` turns IR into the typed `NetSpec`, which the simulator, checks and bounds read. |
| Run state | Lives in simulator structs (`PortRt`, `NodeRt`, `StreamRt`) under the library's names, recorded by path in the `Observer`. |
| Packets | The simulator moves compact frames (size, priority, route, protocol values). `wire.rs` builds the exact, valid bytes only when a capture asks. Packet formats are hard-coded there, not in the model. |
| Units | `Quantity<f64>` carries its unit as a run-time string (`sysml-core`). |
| Hooks to reuse | `#[sysml::tbd]` (to-be-determined parts, listed by `rsysdsl tbd`); `evidence` attributes (values the simulation fills in for a requirement); compiler warnings from a proc macro on stable Rust through a deprecated item (`sysml-macros/src/logic.rs`); `sysml_net::model` (typed contracts checked in `const`, e.g. `EgressQueuePolicy`). |

## 3. Parts

### 3.1 Definitions

The network vocabulary becomes Rust part definitions: end station, NIC, Ethernet port, egress
queue, bridge, link, clock and servo, gPTP domain, stream and traffic pattern, environment. The
attributes are the ones `SysmlStdNet` declares today, with the same defaults, so nothing the
simulator uses comes from anywhere else.

Two kinds of attribute:

- **static** (`#[sysml::attr]`, as today): price, link speed, shaping rate, thermal resistance.
  "Static" means no law changes it. An event in a scenario may still set it (a link degrades,
  a shaper is reconfigured).
- **dynamic**: a value that evolves during a run, with an initial value. Temperature,
  queue occupancy, clock offset, bandwidth served. The marker needs a new name:
  `#[sysml::state]` already means a state machine. The proposal is
  `#[sysml::attr(dynamic, initial = 25.0, unit = "°C")]`.

```rust
#[sysml::part]
#[sysml::specializes(Nic)]
pub struct SensorNic {
    #[sysml::attr(default = 12.0, unit = "USD")]
    pub price: Quantity<f64>,
    #[sysml::attr(redefines = "shapingRate", default = 300.0e6, unit = "bit/s")]
    pub shaping_rate: Quantity<f64>,
    #[sysml::attr(default = 8.0, unit = "K/W")]
    pub thermal_resistance: Quantity<f64>,
    #[sysml::attr(default = 2.0, unit = "J/K")]
    pub heat_capacity: Quantity<f64>,
    #[sysml::attr(dynamic, initial = 25.0, unit = "°C")]
    pub temperature: Quantity<f64>,
}
```

### 3.2 Laws and behaviour: methods and traits on the definition

- **Derived values and checks**, often `const fn`: a port's wire time per frame, a stream's
  fragment sizes, "shaping rate below the average data rate", a valid queue policy.
- **Laws for dynamic attributes**: `impl Dynamics for SensorNic` gives each dynamic
  attribute's rate of change from the instance's own values and its inputs. For the NIC,
  `dT/dt = (P(bandwidth served) − (T − T_ambient) / R) / C`. Inputs come from the
  simulation (bandwidth served, measured over a window) and from other parts (ambient from an
  environment part), through typed references the model declares.
- **Behaviour where devices really differ**, as traits with standard implementations in the
  library:
  - `Talker`: how a sensor releases traffic (`singleBurst`, paced, per line, or a model's own);
  - `Shaper`: token bucket today; CBS and TAS later;
  - `Forwarding`: strict priority, cut-through, the classifier;
  - `Servo`: the clock servo.

  A model implements the trait for a device that behaves differently, and that code runs in
  the simulation.

### 3.3 Instances

- **One live instance per part per run.** Each run, sweep point or seed starts from fresh
  instances, built from the model's values. So runs are independent and deterministic: the
  same model and seed give the same run.
- **Every simulator object wraps its instance**, plus private scratch:

  ```rust
  struct NicSim { model: SensorNic, scratch: NicScratch /* pending events, rng */ }
  ```
- **What goes where:**
  - everything the modeller declares lives in the instance (temperature, queue occupancy,
    offsets, counters the model names);
  - everything only the implementation needs stays in scratch.
- **`evidence` attributes are filled from instances.** A requirement's measured value, such as
  `actual_peak_offset_s`, is read from the instances when the run ends.
- **Static analysis reads the definitions or the instances at t = 0:** configuration checks,
  burst bounds, a BOM price roll-up.

### 3.4 Coupling across domains

Because laws are ordinary model code, coupling needs no special machinery. The first example
that matters to this simulator: **crystal drift as a function of temperature.** Today drift is
a fixed number per clock. With a law, a sensor heating up under load drifts more, and gPTP
under load becomes something the simulation shows rather than assumes.

## 4. Packets

### 4.1 Definitions

There is one item definition per layer: Ethernet, VLAN tag, IPv4, IPv6 (with its fragment
header), UDP, each 802.1AS message, and the model's own application payloads (a camera or lidar
packet format with its fields). A stream names the item it sends. What `wire.rs` hard-codes
today moves into these definitions.

### 4.2 Instances: an eager header window, a lazy payload

- **One instance per frame in flight.** It holds:
  - its **header window** as bytes;
  - its dynamic state: hop, ingress time, residence time added, lost or not;
  - a description of its payload (length, fill pattern, or supplied bytes).
- **The header window is the header fields' storage.**
  - Typed fields (addresses, PCP, TTL, sequence numbers, timestamps, the correction field) read
    and write those bytes directly, so there is one source of truth.
  - A bridge pushing a VLAN tag, decrementing a TTL or adding residence time to a Sync's
    correction field edits the bytes, and a classifier sees exactly what is on the wire.
- **Window depth comes from the model.**
  - Each bridge classifier declares its lookup depth (`parserDepth`; switch parsers commonly
    look 64–128 B deep).
  - Packets keep the largest depth any classifier in the model uses, and at least all their
    L2–L4 headers. Ethernet + VLAN + IPv6 + UDP alone is 66 B, and an IPv6 fragment header adds
    8 B.
  - gPTP messages (58–90 B) are kept whole.
- **Checksums are exact without the payload.**
  - The IPv4 header checksum lies inside the window and is computed when the packet is created.
  - The UDP checksum covers the payload, but the payload is a deterministic fill and the
    checksum's one's-complement sum adds up piece by piece. So the fill's sum for each length
    is cached, and the checksum is exact without building the payload.
- **Fragments:** only the first carries the UDP header. A later fragment's window holds its IP
  header followed by its first payload bytes, generated from the same fill.
- **The payload is lazy.** `bytes()` returns the full, valid frame for a capture, an export or a
  raw-byte rule deeper than the window. A recorded packet (`PacketBytes` with `Supplied`
  provenance) is held whole, so a real capture can also be replayed as traffic.
- **Classifiers and TCAM** match on the window's bytes (value and mask at offsets), at their
  modelled depth.

## 5. Time and continuous dynamics

- **Dynamic attributes advance lazily:** when something reads them, at a sampling tick, or when
  an event changes one of their inputs. They are not advanced on every frame.
- **Integrators:** first-order linear laws (the NIC temperature) use their exact exponential
  update between two times; other laws use RK4 with a step bound. This is the hybrid kernel
  PLAN P4 calls for, used first by parts that need it.
- **Determinism:** a law's update depends only on the instance, its inputs and the times
  involved, never on the order in which other parts were advanced.
- **Observability:** the `Observer` reads instances by path. Any value (temperature, price,
  queue occupancy) is available at any time and recorded in the run, as states are today.

## 6. Drafts

- **Draft values.** For example `#[sysml::attr(draft = 1.0e9, unit = "bit/s")]` on a field.
  - The model compiles, with a compiler warning on that field (the deprecated-item mechanism):
    "draft: `cam.eth.link_speed` = 1 Gbit/s assumed, fill in".
  - The value is used in the simulation.
- **Draft parts.** A model missing something the simulator needs (a gPTP domain, a run
  configuration, a port for a connection) gets a draft part.
  - Missing parts are marked with the existing `#[sysml::tbd]`.
  - `rsysdsl net-draft` writes them as Rust into a generated `drafts.rs` module of the model's
    crate, ready to fill in. The modeller's own files are never edited.
- **Reporting:** `net-check`, the simulator and `rsysdsl tbd` report drafts as **warnings**,
  not errors, with a count ("draft: 15 assumptions"). `--deny-drafts` turns them into errors
  for a release gate.
- **Library defaults are not drafts.** A value the vocabulary defines (`link_speed` defaults to
  1 Gbit/s) is model content. Only what neither the model nor the vocabulary gives becomes a
  draft.

## 7. Paths, overrides, sweeps

- **A path registry generated by the macros.** Each part type gets a visitor that yields each
  attribute's model path with typed get and set: `baseline8.sw1.p5.queues[4].capacity`.
- **What uses it:**
  - `--set path=value` and globs (`sw*.p5.capacity`);
  - sweeps;
  - the `Observer`;
  - finding messages;
  - the "every value comes from the model" audit (`code_defaults` today).
- **The hot path never uses it.** Per-frame code reads typed fields
  (`self.model.link_speed`). Paths are for people and tools.

## 8. Performance

- Typed fields everywhere on the per-frame path; no maps of names.
- A header window of 64–128 B per packet, written once at creation and edited in place.
  Packets move between queues without copying.
- Dynamic attributes are integrated on demand, not per event.
- **Guard:** measure Baseline8's events per second (release build) before the change, and
  keep the figure as a test bound with room to spare. Today's number is 0.4–0.7 M events/s in a
  debug build; the release figure has not been measured.

## 9. What stays, what goes

| Today | After |
|---|---|
| `SysmlStdNet.sysml`, `NetSensorsRef.sysml` | test fixtures for the equivalence proof (step 1), then optional SysML import |
| `sysml_ir::Model` on the simulation path | gone from that path. The macros still produce IR for SysML export, `rsysdsl tbd`, trace-matrix and review. |
| `elaborate` (IR → `NetSpec`) | kept only for SysML import |
| `NetSpec` | an adapter during migration, then replaced by the model's instances |
| `PortRt`, `NodeRt`, `StreamRt` run state | model instances plus private scratch |
| `wire.rs` packet formats | item definitions with header windows |
| configuration checks, burst bounds | unchanged in substance; read the model instead of `NetSpec` |

## 10. Steps

Each step ends with every existing `sysml-net` test passing.

1. **Network vocabulary and Baseline8 in Rust.**
   - The part definitions of §3.1 with static attributes.
   - Baseline8 written as a Rust model.
   - A temporary adapter, Rust model → `NetSpec`.
   - **Proof:** the adapter's `NetSpec` equals the one elaborated from `NetSensorsRef.sysml`, and
     the golden tests (608 kB backlog, < 100 ns sync, 1 µs broken by transparent bridges) pass
     from the Rust model.
2. **Live instances.** Simulator objects wrap model instances; the `Observer` reads them; the
   duplicate run-state fields go; `evidence` attributes are filled from instances.
3. **Dynamic attributes and laws.** The `dynamic` marker, `Dynamics`, lazy integration. NIC
   temperature as the example, then crystal drift as a function of temperature.
4. **Packets as items.** Item definitions, header windows, typed field views, lazy payloads,
   classifiers on bytes, captures through `bytes()`. The events-per-second guard applies here.
5. **Drafts and `net-watch`.** Draft values and parts with warnings, `net-draft`, and the loop:
   on save, `cargo check`, then checks and bounds, a short run, and what changed since the last
   save.
6. **SysML becomes import only.** The fixtures stay as the equivalence test.

**Status (2026-12-18).**

1. **Done.**
   - `sysml_net::net` holds plain typed Rust structs.
     - Deviation: they do not use the `#[sysml::part]` macros yet.
     - Units are SI and named in each field (`_s`, `_bps`).
   - `Network::to_spec` lowers a model to a `NetSpec`.
     - Update (2026-12-22): `NetSpec` holds the model's own ports, clocks, host stacks,
       bridges, NICs and gPTP domains instead of copies of them (`tests/shared_types.rs`).
     - Update (2026-12-22): several gPTP domains run at once. A clock is a part of its node,
       tied to a port (`tests/gptp_domains.rs`).
     - `baseline8()`'s spec equals the SysML one field by field.
     - It produces a byte-identical run summary.
2. **Partly done.**
   - Done: `LiveSim` keeps the model live. It runs in pieces, and model changes made between
     pieces are applied through `NetSim::apply_spec`.
   - Update (2026-12-22): changes go through `LiveSim::edit`, run values are read-only, and
     only nodes with laws are published at law steps.
   - Done: run state in the instances. `EthPort.live`, `PtpClock.live` and `Stream.live` are
     written at every law step, before the laws run, and at the end of every `run_until`.
     Requirements get `evidence` when the run ends. A law reads its own part's state
     (`tests/live_state.rs`).
   - Deviation: the simulator still keeps its own typed run state (`PortRt`, `NodeRt`,
     `StreamRt`) and publishes it into the instances.
     - Why: the per-event path stays on flat typed arrays. The instances are behind
       `Box<dyn NetNode>`, and the SysML import path still builds a run from a `NetSpec` alone.
     - Effect: none a reader can see. Values are published at every law step (before the
       laws run) and at the end of every `run_until`, so whoever reads them reads the run's
       state at that moment. Only `served_bps` is an average over the last law step.
     - Folding the run state into the instances is step 6.3, deferred.
3. **Done, with deviations.**
   - Laws are a trait (`Dynamics`), not an attribute marker.
   - They run on a fixed law step, not by lazy integration. Library laws are exact per step.
   - NIC temperature and crystal drift as a function of temperature are both covered.
4. **Done (data, external, and gPTP frames).**
   - `net::packet::Packet` keeps an eager header window with 16 B leading headroom (`HEADROOM = 16`)
     and either a lazy UDP payload (`PayloadDesc::Data`), a zero-copy slice of an immutable shared
     external buffer (`PayloadDesc::Shared(PayloadSlice)` backed by `BufferPool`/`PayloadBuf` that
     recycles on final drop), or an inline/heap whole frame (`PayloadDesc::Whole`).
     - VLAN push/pop/replace, 802.1ad Q-in-Q (`with_service_tag`), TTL decrement, and mirror
       envelope wrap/unwrap (`wrap_mirror_envelope`/`unwrap_mirror_envelope`) edit only the header
       overlay without cloning the payload; exceeding `HEADROOM` falls back cleanly to
       `Window::Heap` while preserving the shared `PayloadBuf`.
     - `block_ranges(block_size_b)`, `read_range(range, dst)`, and `segments()` expose contiguous
       cell views (e.g., 256 B) without materializing the full frame.
     - External full-size frames enter via `inject_external` and leave via
       `set_external_rx_handler` with `RunSummary::{external_delivered, external_dropped}`.
     - The UDP checksum comes from cached fill sums; packets are byte-identical to `wire.rs`.
   - Every data, external, and gPTP frame in flight carries its packet (`Frame.pkt: Option<Arc<Packet>>`),
     shared across multicast copies.
     - Captures read `bytes()`.
     - The header window is as deep as the deepest bridge `parserDepth` (default 128 B).
     - gPTP frames carry real inline `Packet`s (60–76 B in `Window::Inline`), visible to explicit
       TCAM rules matching EtherType `0x88f7` while bypassing `l2.admit`, `l2_forward`, and
       `tcam_only` per IEEE 802.1AS link-local rules.
   - Bridge TCAM rules (`Bridge.tcam`, `parserDepth`) match those bytes at ingress. The first
     matching rule acts: `Drop`, `SetPcp` (rewrites the tag and the egress queue), `SetQueue`,
     `Forward`, `ForwardVector`, or `Count`.
     - Hits are counted under `<bridge>.tcam[<rule>].hits`.
     - A rule past the parser depth gets a warning and never matches (`tests/tcam.rs`).
   - Hardware-accurate queue and switch memory accounting:
     - Optional `cell_size_b` (e.g., `256` B cell quantization: `bytes.div_ceil(cell) * cell`) and
       `max_frames` (per-queue descriptor ring cap) live on `net::Egress` and `spec::PortSpec`.
     - Switch `shared_buffer_b` charges replicated multicast and mirror frames **once** per hop
       via a pooled `SharedSlot` and releases SRAM on `Ev::TxDone` (serialization finish) rather
       than `start_tx`, while per-queue `q_bytes` remains waiting-only (decremented at `start_tx`).
   - Memory-lifecycle fixes and copy tracking:
     - `lose_frame` removes lost entries from `StreamRt::frames` immediately, `GroupRelease` stores
       single-group release timestamps inline (zero heap allocation), `ptp_vals` recycles slots via
       `free_ptp_vals`, `LiveSim::trim_preview_samples` caps both `latencies_ns` and
       `e2e_latencies_ns` at 4,096, and `CopyTracker` runs whenever `l2` is present or multicast is
       non-empty (keeping `None` on pure-unicast runs such as Baseline8).
   - Speed guard: `tests/sim_speed.rs` (ignored; release). It measures Baseline8 for 10 s on
     4 cores, interleaved runs:
     - before packets, median about 6.3 M events/s;
     - with packets, median about 5.0 M events/s.
   - Instructions (callgrind, 2 s): 683 M before packets, 790 M after (+16 %).
     - Shrinking `Frame` (64 → 48 B) by moving gPTP timestamps to a side table won part of the
       cost back, as did copying the fill from a table.
     - The rest is the packet work itself: building the datagram, its checksum, the header and
       the allocation.
   - Verified by `crates/sysml-net/tests/packet_buffer_and_cells.rs` plus unit tests in `sim.rs`
     and `net/packet.rs`.
5. **Partly done.**
   - Done: drafts and their warnings, including automatic drafts and the release gate.
   - Done: `net-watch`.
     - `sysml_net::watch` builds one report per save: lowering warnings, drafts,
       configuration checks and burst bounds, and a short run. `diff` lists the model values
       that changed (nodes, ports and links matched by name), then what changed with them:
       warnings, drafts, findings, verdicts and stream figures.
     - `rsysdsl net-watch` polls the model crate's `.rs` and `Cargo.toml` files. On each save
       it runs `cargo check`, then the crate's `net-watch-report` binary, and prints the
       report and the diff. `--once` runs one round; the last report is kept between runs.
     - The clock offset is reported only when the short run passes the sync settle time.
     - Tests: `tests/net_watch.rs`, and `sysml-cli/tests/net_watch_cli.rs` with fake check and
       report commands.
   - Not done: `net-draft` code generation.
6. **Done except 6.3, which is deferred.** Order:
   1. **Done.** Import: `Network::from_spec` turns any `NetSpec` (from SysML or the
      builder) into a Rust model, with `ImportedPart` keeping each node's part name.
      - `from_spec(spec).to_spec() == spec` is checked over the reference, all 48 builder
        points plus 3 varied ones, and a model with TCAM rules, a parser depth, an exact
        drift and a NIC shaper (`tests/net_import.rs`).
      - `NetSpec` now carries the model's control loops and each stream requirement's
        satisfying element, which it used to drop.
      - A spec value the model cannot hold returns an error naming the value. Examples: a
        queue capacity that differs between queues of one node, or a link speed that is not
        the slower port's.
   2. **Done.** Every network runs as a Rust model, and SysML can become Rust code.
      - `net-sim` and `net-check` import the elaborated spec, lower the model again and
        simulate that (`import::through_model`). A spec the model cannot hold runs as it is,
        with a note.
      - `rsysdsl net-import model.sysml -o model.rs` writes the imported network as Rust
        code, which then becomes the model. The Baseline8 output is checked in
        (`tests/generated/baseline8_import.rs`). It compiles, lowers to the exact reference
        spec, and the generator must reproduce it byte for byte (`tests/net_codegen.rs`).
      - Closed gap: the spec carries the model values the simulator does not use yet, so
        import and generated code keep them. These are a control loop's sample period,
        execution model, delay compensation and maximum input age; an ECU's cores; and a
        NIC's queues, interrupt coalescing and hardware timestamping. A non-default NIC
        value gets a "not simulated yet" warning. A stream's DSCP is now on the wire
        (IPv4 TOS, IPv6 traffic class), so TCAM rules can match it.
   3. **Deferred.** The simulator's own run state folds into the instances where that does
      not slow the per-event path (speed guard).
      - Why later: it was planned against a lag that turned out not to exist (see step 2's
        deviation). Readers of the instances already get the run's current state, so this is
        an internal refactor of the per-event path with a speed risk and no visible change.
      - When to pick it up: when a part needs to change its own run state from a law in a way
        the published copy cannot carry back, or when the SysML path stops building runs from
        a `NetSpec` alone.
      - How: one field at a time, each checked against the speed guard (interleaved
        before/after runs of `examples/speed_probe.rs` and callgrind instruction counts).

## 11. Open questions

1. **Units:** keep `Quantity<f64>` with a run-time unit string, or move to compile-time unit
   types (a NIC's temperature cannot be added to its price)? Compile-time units fit decision 1
   but touch every model.
2. **Home of the vocabulary:** `sysml-std` (beside `SysmlStdTiming`) or `sysml-net`? And should
   `SysmlStdTiming` and `ptp_switch` move onto it, so there is one network vocabulary?
3. **The dynamic-attribute marker:** `#[sysml::attr(dynamic, initial = …)]`, or a separate
   attribute macro?
4. **Behaviour:** trait implementations only, or also closures for one-off devices in a
   scenario?
5. **Default header window:** 64 B, 128 B, or only what the model's classifiers ask for?
6. **Sweeps in parallel:** one thread per run is natural with per-run instances. Does anything
   need to be shared between runs (a cache of fill checksums is safe to share)?
