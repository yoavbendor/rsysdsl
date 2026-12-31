# sysml-net

The networked-sensor domain of rsysdsl. It covers time-synchronized sensors (gPTP, IEEE
802.1AS, P2P delay mechanism) on switched Ethernet with TSN queues, UDP over IPv4/IPv6 with
fragmentation, and the ECUs and actuators that consume their data.

A network is modelled in Rust (`src/net/`, see "Rust model and live runs" below) or in SysML
v2 text. Both give the same resolved `NetSpec`, so every parameter is a model value you can
edit. Nothing is a hidden constant.

```
Rust model (sysml_net::net::Network) ------------------to_spec--> NetSpec --sim--> RunSummary
SysML (SysmlStdNet + your config) --lift--> IR --elaborate--/               \-> Observer (every state, by path)
```

## Files

| | |
|---|---|
| `src/net/vocabulary.rs` | **The definition.** Every setting of a network, once: its Rust field, SysML name, unit, default and doc. The SysML library, the reader, the writer and the Rust generator are derived from it. |
| `sysml/SysmlStdNet.sysml` | The SysML library, generated from the vocabulary (do not edit). Every simulator knob is an attribute with a visible `default`. |
| `sysml/SysmlStdNetRest.sysml` | What only SysML has, merged into the library: formulas, requirement templates, metadata, settings that are not simulated. |
| `sysml/NetSensorsRef.sysml` | Baseline8: 8 sensors (2 per class), 2 time-aware bridges, 2 ECUs, 1 actuator. |
| `src/net/` | The Rust model: the SysmlStdNet vocabulary as typed parts (`mod.rs`), lowering to `NetSpec` (`lower.rs`), Baseline8 in Rust (`reference.rs`), laws (`dynamics.rs`), drafts (`draft.rs`). |
| `src/sim/domains.rs` | gPTP domains: trees, a clock per node and domain, time steps. |
| `src/net/management.rs`, `src/sim/mcu.rs` | A switch's management controller: the model, and the CPU in the run. |
| `src/sim/startup.rs` | Nodes and links that come up late or go away. |
| `src/sim/live.rs` | `LiveSim`: a run that keeps its Rust model live; mid-run changes and laws. |
| `src/net/from_sysml.rs`, `to_sysml.rs` | SysML → `Network` (specialization, redefinitions, `:> ports` subsetting, `--set`) and `Network` → SysML. |
| `src/net/typed.rs`, `src/rules.rs` | `network!`: a network whose structure rustc checks; the rules on numbers it shares with the simulator. |
| `src/elaborate.rs` | SysML text → `NetSpec`: lift, `Network::from_sysml`, `Network::to_spec`. |
| `src/builder.rs` | `net-config`: the Rust model and its SysML for any target-space point. |
| `src/sim.rs`, `src/sim/` | The discrete-event network simulator (integer ns, deterministic): the state and event loop in `sim.rs`, then a file per subject (`setup`, `transmit`, `receive`, `ptp`, `clock`, `record`, `external`, `summary`, ...). |
| `src/observe.rs` | The state registry, change log, JSONL run file and queries. |
| `src/view.rs`, `src/view.html` | `net-view`: run directory -> bucketed bundle -> one offline HTML page. |
| `src/columnar.rs` | Run directories: the streamed `states` / `changes` / `events` tables (Parquet or Arrow IPC) and `net-query` over them. |

## Commands

```sh
# 1. A configuration: 32 sensors, 6 switches in a tree, 4 ECUs, coherent single bursts
rsysdsl net-config --sensors 32 --switches 6 --topology tree --ecus 4 \
    --pattern singleBurst --phases coherent -o net32.sysml
rsysdsl validate --stdlib net32.sysml            # SysmlStdNet is added automatically

# 2. Simulate it; verdicts and KPIs go to stdout as JSON, every state change to the run
rsysdsl net-sim net32.sysml --out run                   # run directory of Parquet tables
rsysdsl net-sim net32.sysml --out run --format arrows   # the same as Arrow IPC
rsysdsl net-sim net32.sysml --out run.jsonl             # one JSONL file
rsysdsl net-sim net32.sysml --set 'sw*.kind=transparent' --set sim.duration=4 --strict
rsysdsl net-sim net32.sysml --spec               # the elaborated network, without simulating
rsysdsl net-sim net32.sysml --pcapng sw1.pcapng --capture '*.sw1.*'   # full frames at sw1's ports

# 3. Any internal state at any time (a JSONL file or a run directory)
rsysdsl net-query run '*.clock.servo.servoState' --at 0.2
# A failed requirement prints the state and the time to look at: `more: rsysdsl net-query run ...`
rsysdsl net-query run.jsonl 'net.sw1.egress[p1].queues[*].occupancy' --at '2000.5 [ms]'

# 4. The run as one offline HTML page (a run directory at trace level `events` or `full`)
rsysdsl net-view run -o run.html                 # --buckets 600 (default), --extract bundle.json
```

`net-view` folds the run into time buckets and draws two panels with one time scrubber.
The topology panel colours each link by how busy it was in the bucket (the busier direction)
and shows each node's servo state, its highest queue occupancy, and frames dropped in the bucket.
The clocks panel has one row per clock, grouped by gPTP domain when there are several (a clock that
follows two domains has two rows): the worst |offset from the grandmaster| per bucket on a
log scale, over a strip of servo states. Hover for values and click a node to select it.
Tables below the panels list every port and clock at the scrubbed time. A live page also counts the
frames and bytes that the chosen port sent, where they were received, and its time messages. The page has a dark
mode and makes no network requests. Its size depends on the network, not on the run's length: Baseline8 is
0.5 MB and the 32x6 tree is 1.9 MB at 600 buckets. A bucket is a summary of its span: the mean
of `txBusy`, the highest occupancy of any queue, the extremes of `trueOffsetFromGm`, and the
servo state and drop counts at the end. The layout places nodes in columns by hops from the
grandmaster. In large trees, links from a switch with many ports can cross other columns.

The `--set` path is relative to the system part. Its first segment may be a glob
(`*.release.pattern=paced`, `sw*.kind=transparent`). A value may carry a unit
(`d1.release.phase="4 [ms]"`). A path that matches nothing is an error.

## What is modelled

- **Clocks.** Each node has a free-running oscillator and a disciplined clock.
  - The oscillator's drift is drawn in ±`nominalDriftPpm`, and its initial offset in ±`initialOffset`, from (seed, SysML path); `driftPpm` and `startOffset` on a clock set them exactly (`--set cam1.clock.driftPpm=12.5`), leaving every other clock's draw as it was. Random-walk wander is optional.
  - Every gPTP timestamp is taken on the oscillator (802.1AS LocalClock), quantized to `timestampResolution`, with jitter added.
  - `timestampPoint`: `phy` stamps at the wire, so the ports' `phyTxLatency`/`phyRxLatency` are compensated; `mac` stamps at the MAC, so PHY latency becomes link delay and any asymmetry becomes time error; `software` is warned about and stamped at the MAC (stack latency is not simulated).
  - Talkers release their frames on the disciplined clock, so sync error moves the bursts.
- **gPTP.**
  - Pdelay (`meanLinkDelay`, `neighborRateRatio`) on every gPTP port, as 802.1AS: each link is
    measured from both ends, and a port answers its neighbour's requests as well as sending its
    own. The upstream port's measurement corrects Sync; each port's result is in the run summary
    (`ports[].pdelay`) and as `<port>.meanLinkDelay` / `.neighborRateRatio` / `.pdelayLost`.
    The request timer runs on the port's free-running oscillator (LocalClock), not on the
    synchronized time, so neighbours' requests drift apart at their oscillators' ppm difference.
    Each port's first request falls at a point of the first interval drawn from (seed, port
    path) (`tests/pdelay.rs`).
  - Two-step Sync/Follow_Up from the static grandmaster.
  - Time-aware bridges correct for residence time and rate ratio. Transparent bridges forward gPTP like data, so their queueing becomes time error.
  - A PI servo with the `unlocked → locking → locked → holdover` state machine and the sync receipt timeout.
    The law and the states are in the model (`ServoLoop`, `SteerClock`, `ServoState` in `SysmlStdNet`), and
    the simulator runs those: change them in `src/net/vocabulary.rs` and both change
    (`tests/servo_model.rs`).
  - asCapable: static by default (`asCapableStatic`, the automotive profile). Set it false for 802.1AS behaviour: a port carries Sync only after Pdelay has measured it within `neighborPropDelayThresh` (upstream: Sync is taken; downstream: Sync is sent), and stops after more than `allowedLostResponses` lost responses in a row (`<port>.asCapable`). `neighborRateRatioWindow` sets how many Pdelay exchanges the rate ratio spans.
  - The fixed roles above are the automotive profile (`AutomotiveGptpProfile`, the default): no
    Announce and no best-clock selection. `StandardGptpProfile` has the 802.1AS defaults; its
    BMCA is not simulated, so the grandmaster stays the modelled one and the run warns.
  - Several domains at once, and several clocks per node: see [Several clocks](#several-clocks).
- **Traffic.**
  - Release patterns: `paced`, `perLineBurst`, `singleBurst`, over `activeFraction` of each period.
  - UDP datagrams of `udpPayloadPerDatagram`. IPv4 fragments at 1480 B; IPv6 uses a fragment header, at 1448 B.
  - VLAN PCP → queue mapping.
  - **Multicast.** A talker's streams with the same `group` (`:>> group = "front";`) are released
    and sent once, to the group MAC (`01:00:5e:…` from `239.1.0.n`, or `33:33:…` from
    `ff3e::8000:n`), and replicated by the bridges' multicast forwarding tables. A table's entries
    are the union of the member streams' paths (shortest or allocated), which must form a tree.
    A member whose path leaves the tree, whose traffic differs from the first member's, or whose
    listener already listens is sent as unicast, with a warning. `multicastEntries` on a bridge
    caps its table (groups in model order); a group without an entry there is counted in
    `<bridge>.multicastTable.misses` and flooded to every other connected port
    (`unknownMulticast = flood`, the default, as a switch without IGMP/MLD snooping) or dropped
    (`drop`). Delivery, latency,
    deadlines and loss stay per listener: a copy lost on one branch is lost only for the listeners
    below it (`tests/multicast.rs`). The tables are there from the start, unless the switch's
    CPU writes them: see [Multicast directed by the CPU](#multicast-directed-by-the-cpu).
  - **Broadcast.** A stream with `broadcast = true` goes to `ff:ff:ff:ff:ff:ff` (IPv4
    255.255.255.255; IPv6, which has no broadcast, all-nodes `ff02::1`) and every bridge floods
    it. Its `to` end station is the tracked listener. Every other end station receives each copy
    and discards it, counted in `<node>.stack.unwantedFrames`, as is any flooded multicast that
    reaches a station outside its group.
  - **Loops.** No spanning tree is simulated, so flooding in a looped topology circulates like a
    real broadcast storm: links fill up and copies multiply until the run ends. The run warns,
    naming the link that closes the loop.
  - **Bursts and NIC shaping.** Unless shaped, a talker's NIC sends a released burst back to
    back at line rate, and bursts from several talkers with the same phase meet in a switch
    queue; with a finite `egress.queues.capacity` or `sharedBuffer` the excess is tail-dropped,
    and a frame with a dropped datagram is lost. `nic.shapingRate` (bit/s) puts a token bucket
    on an end station's NIC: data frames leave at most at that rate on average, with at most
    `nic.shapingBurst` (default 1542 B, one full frame on the wire) back to back. Bytes count on
    the wire (frame + 20 B preamble and gap). gPTP frames are never held by the shaper. The
    burst then waits in the talker's own NIC queue (its `max_occupancy_b` in the run summary),
    so shaping trades switch drops for talker-side latency. A rate below the node's
    `avgDataRate` is warned about, because that queue then grows without bound.
    `tests/shaping.rs`: on the reference network, with every sensor at `singleBurst` and 64 kB
    per switch queue, aligned unshaped bursts lose frames at both switches. Staggered phases or
    shaped cameras lose none; shaping only some talkers leaves the others' bursts dropping.
- **Bridges.**
  - Store-and-forward, with fabric latency. With `forwarding = cutThrough` a data frame moves on once
    its first 64 bytes are in; a frame for a faster port still waits for its end, and gPTP
    messages are always received whole.
  - 8 queues per egress port, served in strict priority.
  - Per-queue capacity and a shared buffer, with tail drop.
    The capacity is `egress.queues.capacity` (bytes, uniform over the 8 queues; absent means
    unlimited, bounded only by `sharedBuffer`), and `egress.pcpToQueue` is the PCP map. Both are
    read from the bridge's `egress` and apply to every port of that node, because the model has
    no per-port egress binding yet. A port's own `pcpToQueue` is used only when the node has none.
  - Links: per-direction propagation delay with asymmetry, and bit errors. Each port adds its `phyTxLatency` / `phyRxLatency` between its MAC and the wire.
- **Listeners.**
  - Reassembly, with its buffer and timeout, then the receive path (`stack.rxProcessing`), which counts in latency.
  - Each frame's latency is its worst datagram's latency, from the datagram's release to its last byte. `deadline` applies to this.
  - Losses are tracked wherever they happen.
- **Requirements.**
  - `satisfy SyncAccuracy-typed requirement by <gptp domain>` is checked against the true offset of every gPTP member after `settleTime`.
  - `satisfy StreamDeadline-typed requirement by <ControlLoop>` is checked on the loop's input and output streams.

## Observability

Every state is registered under its SysML path, for example:

| Path | Unit |
|---|---|
| `<sys>.<node>.clock.trueOffsetFromGm` | s (ground truth) |
| `<sys>.<node>.clock.measuredOffset`, `.rateRatio`, `.freqAdjPpm`, `.syncCount` | |
| `<sys>.<node>.clock.servo.servoState`, `.integralPpm` | enum, ppm (the state and `integralPpm` of `ServoLoop`) |
| `<sys>.<node>.<port>.meanLinkDelay`, `.neighborRateRatio`, `.pdelayLost` | |
| `<sys>.<node>.egress[<port>].queues[q].occupancy`, `.frames`, `.drops` | B, count |
| `<sys>.<node>.egress[<port>].txBusy`, `.linkErrors` | |
| `<sys>.<bridge>.sharedBufferUsed` | B |
| `<sys>.<bridge>.management.cpuBusy`, `.queue`, `.drops`, `.state` | with a management controller |
| `<sys>.<node>.power.powerState` | `off`, `starting`, `running`; for a node that is not on all the time |
| `<sys>.<link>.linkState` | `down`, `training`, `up`; for a link that is not up all the time |
| `<sys>.<service>.offerState` | `down`, `initialWait`, `repetition`, `main`; a [SOME/IP service](#someip-service-discovery) as its server offers it |
| `<sys>.<service>.clients[<node>].searchState` | `down`, `initialWait`, `repetition`, `listening`, `found` |
| `<sys>.<service>.clients[<node>].subscriptionState` | `notSubscribed`, `subscribed` |
| `<sys>.<node>.stack.reassemblyBytes`, `.reassemblyDrops` | |
| `<sys>.<stream>.framesReleased`, `.framesDelivered`, `.framesLost`, `.deadlineMisses`, `.lastLatency` | |
| `<sys>.<gm>.clock.syncSequence` | |

Trace levels (`sim.traceLevel`):

| Level | What is recorded |
|---|---|
| `summary` | Current value and extremes of each state. |
| `events` | Adds the **exact change log** of every state, so `net-query` can answer for any time. |
| `full` | Adds one record per enqueue, transmit, drop and delivery, and per gPTP message, with its hardware timestamp. |

The same (model, seed) always gives a byte-identical run file or run directory.

### Run output

`--out <path>` with a `.jsonl` / `.json` extension writes one JSONL file: a `run` header, one
`state` record per state, every `change` in time order, every `event` (`full`), and the `summary`.

Any other path is a **run directory**, written while the simulation runs: changes and events
become table rows as they happen, and background threads write them in 64 Ki-row chunks (one
Parquet row group or Arrow IPC batch each). Nothing accumulates in memory.

| File | Columns |
|---|---|
| `run.json` | `run` header, `summary`, `format`, `tables`, `rows` |
| `states.<ext>` | `id`, `path`, `kind` (`num` / `enum`), `unit`, `literals` (JSON array) |
| `changes.<ext>` | `t_ns`, `id`, `v`: the JSONL `change` records, same rows, same order |
| `events.<ext>` (`full`) | `t_ns`, `kind`, `at`, `what`, `seq`, `dgram`, `frag`, `bytes`, `queue`, `ts`, `note`, `lat_ns`, `span_ns` |

`<ext>` is `parquet` (default; ZSTD, dictionary-encoded `kind` / `at` / `what` / `note`) or
`arrows` (`--format arrows`). `kind`, `at`, `what` and `note` are dictionary columns whose values
are fixed before the run, so the simulator writes integers, never strings. A `frameDone` event's
latency and frame span are in `lat_ns` / `span_ns` (JSONL puts them in the note text).

`net-query` reads JSONL runs and both kinds of run directory (Parquet through the bundled
parquet2nanoarrow reader, in builds with the default `parquet` feature). Any other Parquet reader
works too, for example DuckDB:

```sql
SELECT s.path, c.v, c.t_ns
FROM 'run/changes.parquet' c JOIN 'run/states.parquet' s USING (id)
WHERE s.path LIKE '%servoState' AND c.t_ns <= 200000000
QUALIFY row_number() OVER (PARTITION BY c.id ORDER BY c.t_ns DESC) = 1;
```

Cost of the run output at `full` (10 s simulated, median of 3 runs, 4-core container under
light load; peak RSS of the whole process):

| Model | Output | Wall time | Peak RSS | Size |
|---|---|---|---|---|
| Baseline8 | `summary`, no output | 0.37 s | 17 MB | — |
| Baseline8 | JSONL | 5.62 s | 605 MB | 618 MB |
| Baseline8 | Parquet | 0.98 s | 32 MB | 21 MB |
| Baseline8 | Arrow IPC | 0.74 s | 25 MB | 221 MB |
| 32×6 (`net-config --sensors 32 --switches 6 --ecus 4`) | `summary`, no output | 2.22 s | 18 MB | — |
| 32×6 | JSONL | 32.72 s | 3317 MB | 3310 MB |
| 32×6 | Parquet | 4.64 s | 44 MB | 97 MB |
| 32×6 | Arrow IPC | 4.09 s | 31 MB | 1230 MB |

The 32×6 run logs 29.7 M changes and 11.2 M events. Against JSONL, Parquet output is 5.7× (Baseline8)
and 7.0× (32×6) faster end to end, 29× and 34× smaller, and needs 19× and 75× less memory; what remains is mostly the simulation itself
(compare the `summary` rows).

### Packet capture

`net-sim --pcapng FILE` writes every frame seen at the selected ports (`--capture GLOB`, repeatable,
on `<system>.<node>.<port>`; default every port) as full Ethernet bytes, without FCS. Wireshark,
tshark and scapy read it with no errors or warnings: one interface per port, inbound and outbound
flags, nanosecond simulation timestamps in strict time order (egress when the destination MAC starts
leaving the port, ingress when it starts arriving; a frame lost to a bit error leaves but never
arrives). The run header lists the file and ports under `captures`, so `net-view` lists them.
Capturing never changes the run (`tests/sim_capture.rs`).

The bytes (`src/wire.rs`):

- **Addresses** come from model indices: node `n`, port `p` has the locally administered MAC
  `02:00:nn:nn:00:(p+1)`, IPv4 `10.0.x.y` and IPv6 `fd00::(n+1)`.
- **Data** frames are UDP datagrams from port 49152+stream to 5001+stream, fragmented exactly as the
  simulator sizes them (IPv4 offsets or the IPv6 fragment header), with valid IPv4 header and UDP
  checksums, an 802.1Q tag (the stream's PCP, VID 1) when the stream is tagged. The payload starts
  like an iperf3 UDP packet: the talker's UTC send time (its own clock, PTP time minus
  `currentUtcOffset`) in seconds and microseconds, and the packet count; then the stream, frame
  and datagram numbers.
- **gPTP** frames are IEEE 802.1AS-2020 messages, untagged, to `01:80:C2:00:00:0E` (`ptpPcp` is
  only their priority inside a node), so a ptp4l client model can take them as they are:
  - header: majorSdoId 1, PTP 2.1, `domainNumber` from the profile, flags twoStep (Sync,
    Pdelay_Resp) and ptpTimescale, correctionField in 2^-16 ns, sourcePortIdentity = node MAC as
    EUI-64 + port number from 1, controlField as IEEE 1588, logMessageInterval (0x7F on the
    Pdelay responses);
  - Sync (two-step), Follow_Up with preciseOriginTimestamp, the accumulated correction and the
    information TLV (cumulativeScaledRateOffset = (rateRatio − 1)·2^41), Pdelay_Req,
    Pdelay_Resp (t2) and Pdelay_Resp_Follow_Up (t3) with the requestingPortIdentity;
  - **time domains**: each timestamp is on the clock 802.1AS takes it on: preciseOriginTimestamp
    on the grandmaster, t2/t3 on the responder's free-running oscillator (LocalClock), and the
    correction in grandmaster time. All of them are on the PTP (TAI) timescale:
    `GptpDomain.ptpEpoch` (default 2026-01-01 UTC = 1767225637 s TAI) plus the node's local time.
    Timestamps carry whole nanoseconds, and their fraction goes into the correctionField.
    Relays correct by `rateRatio·(residence + meanLinkDelay/neighborRateRatio)`
    (802.1AS 11.2.14);
  - check: tshark computes each link's mean propagation delay from the captured Pdelay
    timestamps alone and gets the modelled cable delay.

Capture timestamps (the pcapng packet times) are elapsed simulation time, not any node's clock.
`--capture-timebase port` writes the clock of the packet's port instead (TAI; an error on a port
without one), and `--capture-timebase host` the UTC of the computer that runs the simulation, which
makes each file different. Records keep the order of the simulation. The comment of each packet has
its elapsed time and that of its port's clock in every file.

## Configuration checks

`sysml_net::check` runs on every elaborated network (`NetSpec.findings`):

| Check | Finding |
|---|---|
| `mac_clash` | one MAC address on two ports in one broadcast domain (same VLAN, connected) |
| `ip_clash` | one IP address on two interfaces in one broadcast domain |
| `shared_port` | two cables in one port |
| `l2_loop` | a cycle of links in a VLAN with a bridge on it whose `loopProtection` is `none` |
| `vlan_mismatch` | a stream's listener is not in the stream's VLAN and discards every frame |
| `processor_overload` | the streams and pipelines of a station with a `Processor` ask for more CPU time than its cores have (error), or for 70% of it (warning) |
| `management_overload` | a switch's management controller is asked for more CPU time than there is (error), or for 70% of it (warning) |

Addresses come from the model when set (`EthPort.macAddress`, `ipAddress`, `prefixLength`),
else they are derived from the structure (unique by construction). The frames the simulator
captures carry the same addresses, and the data VLAN tag is the talker port's first VLAN.
VLAN membership is `EthPort.vlans`, else the port's `nativeVlan` (default 1). The same address
in two broadcast domains is not flagged. Forwarding is static (from the model's routes): MAC learning and ARP are in the backlog, so a clash is reported but its effect is not simulated yet. The simulator does not run spanning tree:
`loopProtection` only satisfies the check, and flooding still circulates in a simulated loop.

A finding is an error unless an element it names allows it, with a reason:
`attribute :>> allow = ("mac_clash: duplicate-MAC fault test");` on a port, or `l2_loop` on a
link or bridge of the loop, or `--set trunk2.allow='("l2_loop: storm study")'`. An allowed
finding stays in every report, with the reason. An allow without a reason, or naming an unknown
check, is ignored with a warning.

- `rsysdsl net-check FILES` prints the findings and exits 1 on an error.
- `rsysdsl net-import FILES [-o OUT.rs]` writes the imported network as Rust model code
  (`net::codegen::rust_source`): a function that builds the same `Network`, lowering to the same
  spec. The checked-in Baseline8 output is `tests/generated/baseline8_import.rs`.
- `rsysdsl net-export FILES [--set PATH=VALUE] [-o OUT.sysml]` writes the network as SysML, with the
  values as they are now; see "One network, in Rust or SysML".
- `net-sim` prints them too and runs anyway, so a mixup can be simulated with a one-off
  `--set`; the run header lists the findings, allowed ones as the run's intentional faults.
- `sysml_net_check::check_network!(files = ["model.sysml"], root = "…")` runs the checks while
  a crate compiles: every error is a `compile_error!` (`crates/sysml-net-check`).

**Fault variants.** A system part that subsets another (`part storm :> baseline8 { … }`) is the
base system plus its own members. `part :>> c2 { port :>> eth { … } }` changes one element, so
the production configuration stays clean and each fault scenario is a small part next to it
(`tests/config_check.rs`).

## Burst-alignment bounds

`sysml_net::sim::burst_bounds` (PLAN P2) bounds every egress queue without running the
simulator. It uses the simulator's own setup: routes (shortest or allocated), multicast trees
and broadcast flooding, frame sizes after IP fragmentation, PCP-to-queue maps, link speeds,
PHY, cable and fabric latencies, host transmit processing and NIC shapers.

Each queue gets two bounds, in frame bytes (what the simulator's `occupancy` counts):

- **modelled phases** (`backlog_b`): gPTP talkers release on their modelled `phase`, each
  within the `SyncAccuracy` budget (`maxOffset`); one talker's streams stay locked to each
  other. Exact over one hyperperiod.
- **worst alignment** (`worst_backlog_b`): every talker's clock free, so different talkers'
  bursts line up the worst way (start-up before the clocks settle, lost sync, no gPTP).

The method is network calculus on the exact release pattern: each stream's earliest and latest
arrival at a queue (its delay range, solved hop by hop with the upstream queues' delay bounds),
each input link's rate and shaper as an arrival limit, one lower-priority frame of blocking and
a gPTP allowance. `queue q` is bounded by all queues `>= q` together (strict priority). Periods
that are almost but not exactly commensurate (`0.033333 [s]` against 100 ms) slide against each
other; the modelled-phase bound holds for `sim.duration`, and a note says how fast they slide.

| Check | Finding |
|---|---|
| `link_overload` | error: the streams' average rate on a port, gPTP included, reaches the link (or the NIC shaper's rate) |
| `coherent_burst_backlog` | info: where streams from two or more inputs or talkers converge, the backlog and delay bounds |
| `buffer_overflow_risk` | a queue `capacity` below its bound: error with modelled phases, warning when only the worst alignment overflows; a bridge's `sharedBuffer` below one port's bound: error, below the ports' bounds added up: warning |

On Baseline8 with every sensor sending `singleBurst` at phase 0, the bound at sw1 → ecu1 is
629.6 kB (the simulator reaches 627 kB; PLAN §1 gives about 608 kB) and sd1's delay bound is
9.6 ms (§1: about 9.7 ms). `perLineBurst` gives 10 kB there and `paced` 78 kB. Staggering the
phases (`tests/shaping.rs`) brings it to 64 kB, against 630 kB if the talkers lose sync.

The simulator is the oracle: in every scenario of `tests/burst_bounds.rs` (the three patterns,
staggered phases, shaped NICs, transparent bridges, a multicast group, a broadcast, several
seeds) no queue ever holds more than its bound. Allows work as for the configuration checks
(`allow = ("buffer_overflow_risk: drop study")` on the port, its link or its bridge).
`net-check` prints all three (infos included) with the per-queue bounds in its JSON, `net-sim`
prints errors and warnings and puts the bounds in the run header next to the run's queue peaks,
and `check_network!` fails on the errors.

Not covered: credit-based and time-aware shapers in bridges (the simulator runs strict
priority), and multicast groups that overflow a bridge's `multicastEntries` (flooded there by
the simulator, counted here only on the group's tree). Distributions without a `bound` (normal,
exponential) are taken at their mean, with a note.

## Rust model and live runs

`sysml_net::net` is the SysmlStdNet vocabulary as Rust types: `Bridge`, `Sensor`, `Ecu`,
`Actuator`, `EndStation`, `EthPort`, `PtpClock`, `Nic`, `Link`, `Stream`, `GptpDomain`,
`SimulationConfig`. Each type's `Default` is the library default. A model's own part
definitions wrap one of them and add fields of their own (a price, a thermal model);
`net_node!(MyType, field: Kind)` makes them network nodes. `Network::to_spec()` lowers the model
to the same `NetSpec` the SysML path builds: `net::reference::baseline8()` equals the
elaborated `NetSensorsRef.sysml` field by field and simulates identically
(`tests/rust_model.rs`).

### One network, in Rust or SysML

A network can be written in Rust or in SysML and changed from one to the other without loss:

| From | To | With |
|---|---|---|
| SysML | simulator | `net-sim`, `Network::from_sysml` |
| Rust | SysML | `Network::to_sysml` |
| SysML + `--set`, or a saved `NetSpec` (`.json`) | SysML | `rsysdsl net-export` |
| SysML | Rust | `rsysdsl net-import` |
| a live run with its edits | SysML or Rust | the page's Export buttons; control commands `export_sysml`, `export_rust` |

`tests/sysml_roundtrip.rs` sets every value of the vocabulary and gets the same network and the same
`NetSpec` back; every model of `examples/network_live` is checked too. A value without a SysML form is
an error that names it, never left out. SysML carries what a model *is*: a part whose behaviour is a
Rust law (`Dynamics`) is written with its type name and a note, and only Rust can run the law. A
value that a SysML model sets and the simulator does not read is a warning that names it.

**To add a setting**, add the field to its type in `src/net/vocabulary.rs` with its unit, default and
doc, then `REGENERATE=1 cargo test -p sysml-net --test library`. A field without a SysML form does
not compile, unless it says why (`skip = "…"`). Then use it in the simulator.

### Let rustc check the units

A time, data rate, size or frequency of the model is a `Seconds`, `BitsPerSecond`, `Bytes` or `Hertz`,
never a plain number. Write `ms(5.0)`, `us(1.0)`, `ns(25.0)`, `gbps(1.0)`, `mbps(100.0)`, `kib(4.0)`,
`mib(4.0)`, or the type itself: `Seconds(2.0)`, `Bytes(64_000.0)`, `Hertz(30.0)`. `Hertz(30.0).period()`
is a time, `size / rate` as well, and `.0` is the plain number.

```text
error[E0308]: mismatched types
21 |         deadline_s = Some(5.0);
   |                           ^^^ expected `Seconds`, found floating-point number
```

A field gets its SysML unit from its type (`sysml_core::measures`), so the two cannot differ. JSON, the
command line and the control protocol keep plain numbers in the unit that the name says (`deadline_s`).
What a run measures (`PortLive`, `Facts`, the summary) is plain numbers too.

### Let rustc check the structure: `network!`

`sysml_net::network! { … }` writes a network as nodes, links, streams and requirements. Each port,
TCAM rule and stream becomes a Rust type, so these are compile errors, at the name:

- a cable, stream, rule or controller event that names a port, rule or node that does not exist;
- two cables in one port, or a stream at a port without a cable;
- a VLAN ID outside 1..=4094 or a priority outside 0..=7 (in `port … vlans [..]` and `vlan .. pcp ..`);
- a setting that does not exist or has the wrong type or unit.

```text
error[E0425]: cannot find type `closd` in module `sw::rules`
9 |             event close enables [closd] disables [] { at_s = Seconds(2.0); }
  |                                  ^^^^^ help: a struct with a similar name exists: `closed`
```

Example: `examples/network_live/models/managed_switch.rs`; each error: `tests/ui/network_*.stderr`.
What is assigned inside `{ .. }` and `with |net| { .. }` is checked as any Rust value, and by the
configuration checks when the network is lowered. The macro is optional: the plain builder
(`Network::new`, `connect`, `stream`) makes the same `Network`.

**`NetSpec` is the resolved network.** It holds the model's own `EthPort`, `PtpClock`,
`HostStack`, `Bridge`, `Nic` and `GptpDomain`: defaults filled in, bad VLAN IDs and TCAM rules
dropped, the queue map given.

In a resolved network a bridge's ports, queues, clock and grandmaster ability and a NIC's shaper
are at the node (`NodeSpec`); read them there, not in `NodeSpec.bridge` or `NodeSpec.nic`.

A resolved domain is `GptpSpec`: the profile is at `spec.gptp.profile`, and `grandmaster` is the
node's index.

Links, streams and simulation settings still have their own `*Spec` types, copied field by
field in `lower.rs` and `import.rs`.

`LiveSim` keeps the model during the run:

- `run_until(t)` runs in pieces. Pieces give the same run as one call (`tests/live_sim.rs`).
- The result does not depend on the computer: not on its speed or load, how fast a feed is read, the
  processor, or native against WebAssembly. Time is in whole nanoseconds, events at the same time have
  a fixed order (packets of a feed first), and the maths functions are `sysml_sim::math`, not those of
  the operating system. How long a task takes is part of the model (`proc`, `management`), never how
  long this computer took. Tests: `feed_and_control.rs`, `net_feed_control_cli.rs`, `net_wasm_pipe.rs`.
- `edit(|net| { ... })` changes the model between pieces. The change applies at once, at the
  time the run has reached, and the call returns what changed. This covers link delay,
  asymmetry, bit error rate and speed; queue maps and capacities; NIC shapers; bridge buffers
  and fabric latency; exact clock drift; and the duration. Structural changes are refused.
  If the closure fails or the change is refused, the model is left as it was and the run is
  not touched (`tests/live_edit.rs`). `Network::link_mut`, `stream_mut`, `port_mut` and
  `clock_mut` find what to change, and name what is missing.
- **Laws.** A part that implements `Dynamics` and is declared with
  `net_node!(T, field: Kind, dynamics)` gets its law called every law step (default 10 ms).
  The law receives the bandwidth each of its ports served and the ambient temperature. Its
  dynamic values are recorded under `<system>.<node>.<name>`, and the parameters it changes
  go into the run. A node written by hand may override `NetNode::has_laws` to return `false`
  when it has no law; the run then skips it at law steps. The default is `true`.
- **Library laws.** `ThermalMass` (`C dT/dt = P - (T - Ta)/R`, stepped exactly) and `Tempco`
  (crystal drift against temperature). `tests/live_laws.rs` runs a camera whose NIC heats with
  its traffic and whose clock drift follows that temperature, under gPTP.

**Run state in the instances.** The run writes what it has done into the model while it goes:
`EthPort.live` (queued bytes per queue, frames sent, drops, busy time, bandwidth served),
`PtpClock.live` (true offset from the grandmaster, frequency correction, servo state, Syncs) and
`Stream.live` (frames released, delivered and lost, worst latency).

- A node with a law has its values written at every law step, before the law runs. So a law
  reads its own part's state.
- All nodes and streams have their values written at the end of each `run_until`, at each
  `run_until_sampled` sample, after `edit` and when the run is created.
- The values are read-only. Writing a value in them does not compile.
- When the run ends, each requirement's `evidence` holds its verdict.

**Drafts.** A value not decided yet is a draft. The simulation uses it and reports it as a
warning, never an error: `draft: <path> = <value> assumed (<note>); fill in`.

- `draft!(net, "path", value, "note")` records one and makes the compiler warn at that line.
- Two gaps become drafts on their own:
  - a missing grandmaster: the first capable node is used;
  - a sensor stream without a period: one frame per period at its frame rate.
- `to_spec_denying_drafts()` is the release gate (`tests/net_drafts.rs`).

### Live in the browser

`scripts/build-network-live.py model.rs -o live.html` (or `.sysml` files, imported first)
compiles the model and the simulator into one WebAssembly module and writes one offline page.
A worker runs the model in a `LiveSim`, `view::LiveView` reads each time bucket from the model's
live instances, and the `net-view` page draws it while the run goes on. The scrubber follows
the newest bucket, and the verdicts come at the end. The run can be paused and paced: as fast as
possible, real time, or slower. The 16-sensor ring (1.9 M events, 3 s simulated) runs in about
1 s in headless Chromium. The live buckets agree with the recorded viewer
(`tests/live_view.rs`). See `examples/network_live/README.md`.

### net-watch

`rsysdsl net-watch` runs on every save of a Rust model crate. It runs `cargo check`, then the
model's report binary, and prints the report and what changed since the last save. The model
crate provides that binary:

```rust
// src/bin/net-watch-report.rs
fn main() {
    sysml_net::watch::emit(&checked_network()); // written by `sysml_checks!(my_network)`
}
```

Declare it in the crate's `Cargo.toml` as `[[bin]] name = "net-watch-report"`. Then run the
loop from the crate's parent directory:

```sh
rsysdsl net-watch --dir my-model --short 0.5
```

Add `--once` to run one round and exit. The last report is kept in `target/net-watch/last.json`,
so the next run shows the diff against it.

**Packets in flight.** Every data frame carries its packet (`net::packet::Packet`). The packet
holds an eager header window as deep as the deepest bridge `parserDepth` (default 128 B), and
its payload is built only when read. Captures write these bytes.

Bridge TCAM rules (`Bridge.tcam`: offset, value, mask, action) match them. A rule has a `stage`:

- `Ingress` (if nothing is said): the frame as it came in, before the VLAN and address tables;
- `Egress`: the frame as it is about to leave, once for each port it leaves by, before that port's
  queue. These rules also see the messages that the switch sends itself, gPTP among them.

Of each stage the first matching rule acts:

- `Drop` loses the frame, logged as `tcam deny`;
- `SetPcp` rewrites the VLAN tag and the egress queue;
- `SetQueue` picks the egress queue and leaves the packet as it is;
- `Forward` picks one egress port, and optionally the queue and a new VLAN ID;
- `ForwardVector` picks several ports, each with its queue and VLAN tag edit, alone or combined
  with the L2 tables' choice, and can add a mirror copy (needs `Bridge.l2`);
- `Count` only counts.

An egress rule cannot choose ports (`Forward`, `ForwardVector`): its frame has one.

A rule can also change the frame before its action (`TcamRule.edits`, in order): VLAN ID, priority,
no tag, MAC and IP addresses, DSCP, UDP or TCP ports, or any bits by their place. The IPv4, UDP and
TCP checksums are corrected. A VLAN or address that an ingress rule sets decides about admission and
the way through the L2 tables; without `Bridge.l2` a frame keeps the way of its stream. What an
egress rule sets is what the next device sees. A frame without the field stays as it is.

```msysml
switch sw [a b c: 1 Gbps vlan 100 vlan 200] {
  rule remark [a] vlan 100 -> set vlan 200 set dscp 46       // comes in by a
  rule clock egress [b] gptp -> requeue 7                    // leaves by b, before all data
  rule plain [a] egress [c] vlan 200 -> set untagged         // came in by a, leaves by c
}
```

A rule can be limited to some ingress ports and, at egress, to some egress ports
(`tests/tcam_egress.rs`). `Bridge.tcam_only` drops every frame no ingress rule forwards.

**L2 tables.** With `Bridge.l2` (`L2Forwarding`), the bridge forwards by VLAN membership and MAC
tables instead of the stream's route: untagged frames enter through a port's PVID, unicast goes to
the static or learned port, and flooding goes only to the ports listed for it. Ingress meters,
priority maps and per-port tagging are also there (`tests/l2_forwarding.rs`). For such a bridge the
loop and address checks read these tables, not the ports' `vlans`.

**Static gPTP tree.** `GptpDomain.sync_links` names the links that carry synchronization and their
master ends. Empty: the tree is found from the topology (`tests/ptp_tree.rs`).

The queue bounds follow each stream's route and PCP, so they are withheld, with a note, when a
bridge has `l2` or a rule that changes the port, the queue or the tag. Use the simulated queue peaks
there.

A stream's `dscp` is written into the IPv4 TOS and IPv6 traffic class byte, so a rule can
match it (offset 19 in a tagged IPv4 frame, mask `0xfc`). Hits are recorded under
`<bridge>.tcam[<rule>].hits`. A rule that reaches past `parserDepth`
gets a warning and never matches (`tests/tcam.rs`). Rules see gPTP frames too (EtherType `0x88f7`).
At ingress they can count and drop them. The clocks go by the message that was sent, not by bytes
that a rule changed in it. Untagged gPTP has no priority to rewrite: give it another queue.

## Several clocks

A vehicle often has two time bases: one on UTC from a GPS receiver, which may jump, and a
monotonic one for sensors, ECUs and logs. Each is a gPTP domain with its own grandmaster, tree and
profile (`domainNumber`, Sync interval, timeouts, asCapable rule):

```sysml
part utc : GptpDomain {
    ref :>> grandmaster = gps.clock;
    :>> timeSource = TimeSource::external;                       // true time, not the crystal
    :>> timeStep = -0.004 [s]; :>> timeStepAt = 20.0 [s];        // a GPS correction
}
part mono : GptpDomain {
    ref :>> grandmaster = safety.clock;
    attribute :>> profile : AutomotiveGptpProfile { :>> domainNumber = 1; :>> logSyncInterval = -5; }
}
part logger : EndStation {
    port eth1 : EthPort;                                         // next to the inherited `eth`
    part clock1 : PtpClock { :>> ethPort = "eth1"; }             // the clock of that port
    attribute :>> timeDomain = "mono";                           // what its applications use
}
```

In Rust: `Network::gptp` and `Network::other_domains`, `EndStation::other_ports`, `other_clocks`
and `time_domain`. The domain with the lowest number is the main one.

- **A clock is a part of its node, tied to a port.** It has its own oscillator and servo, stamps
  that port's gPTP messages and is synchronized through it. Ports without one use the node's
  `clock`. A station does not forward between its ports.
- **A node is in the domains that reach it:** one, several or none. A clock's `domains` limits it
  to the named ones. One port can also carry several domains; its clock then keeps a time for
  each, on one oscillator.
- **Applications** release and stamp on `timeDomain`; without it, on the first domain that
  reaches the node.
- **Nothing couples the domains.** A node in two records the difference between its clocks
  (`<node>.crossOffset[<domain>]`), as a logger would for converting offline, and the summary's
  `cross_domain` says how far that record is from the true difference.
- **Pdelay** is measured once per link and serves all its domains, with `domainNumber` 0 on the
  wire when there are several. The settings of the first domain on the link apply; each domain
  judges asCapable by its own profile.
- **A time step** sets the Follow_Up's gmTimeBaseIndicator and lastGmPhaseChange.
- **Streams** on a node with several ports use the port the flow names (`to logger.eth1`).
- **States:** the main domain under `<node>.<clock>`, another under
  `<node>.<clock>.domains[<name>]`. The summary's `clocks` has a row per node and domain, and a
  `SyncAccuracy` requirement is checked in the domain that satisfies it.

A clock is synchronized through one port per domain: the same domain on two ports of a node, as
for redundancy, is not simulated. (`tests/gptp_domains.rs`)

## A switch's management controller

Many switches have an internal port, often port 0, to a small CPU that manages them. It runs
gPTP for **every** port and time domain, writes the table rules, and keeps settings and firmware
in flash. It is one CPU, so ports and clocks that share nothing else can still hold each other up.

It is optional. A bridge without one answers gPTP at once, as before, and its runs are unchanged.

```sysml
part def ZoneSwitch :> Bridge {
    port p1 : EthPort; port p2 : EthPort;
    part management : SwitchManagement {
        :>> internalPort = "port0"; :>> linkSpeed = 100.0E6 [bit/s];
        attribute :>> ptpReceive { :>> mean = 20.0E-6 [s]; }          // CPU time per message
        part upgrade : ManagementEvent {
            :>> kind = ManagementEventKind::firmwareUpdate;
            :>> atTime = 4.0 [s]; :>> imageSize = 65536.0 [B];
        }
    }
}
```

In Rust: `Bridge { management: Some(SwitchManagement { .. }), .. }`.

**What a gPTP message goes through.** The front port takes its timestamp, in hardware. The
message crosses the internal port (`linkSpeed`, `linkLatency`, one at a time) and waits for the CPU.
Going out, the CPU builds the message, it crosses back, and once it has left, the CPU reads the
egress timestamp for the Follow_Up. A Sync is passed on once its Follow_Up is there.

| Task | CPU time |
|---|---|
| message in | `ptpReceive`, + `timestampRead` for Sync, Pdelay_Req and Pdelay_Resp, + `servoUpdate` for the Follow_Up from the grandmaster's side |
| message out | `ptpTransmit` |
| egress timestamp | `timestampRead` |
| other work every `backgroundPeriod` | `backgroundWork` |
| table entry | `tableWrite` |
| flash sector | `flashSectorWrite`; with `flashBlocksCpu = false` the CPU is free meanwhile |

A task that has started runs to its end. The others wait in the order they came, or gPTP first with
`ptpFirst`. Beyond `queueLimit` waiting tasks, messages are lost.

**Events** (`ManagementEvent`), one after the other:

- `settingsUpdate`: switches TCAM rules off and on, each when its entry is written; writes
  `tableWrites` further entries; saves the settings to flash unless `save = false`.
- `firmwareUpdate`: writes the image sector by sector, then reboots.
- `reboot`: for `bootTime` the CPU does nothing. It forgets its link delays and grandmaster; the
  neighbours lose asCapable or go to holdover, by their profile. Forwarding goes on, unless
  `bootResetsSwitch`. Then the saved rules, and after a reset the multicast entries, are written
  again, one `tableWrite` each. `coldStart` begins the run this way.

**Results.** The summary's `management` has the load and the load expected from the model, the
longest queue, lost messages, waits per kind of task, and the longest Sync residence time and
Pdelay turnaround, with a warning above the 10 ms of 802.1AS Annex B. `net-view` and the live page
show the CPU's load and state. In a live run, everything but the port, `cold_start`,
`inactive_rules` and whether there is a controller or multicast control can be changed, also with a control `patch` on
`nodes.<switch>.bridge.management`.

**What to expect.** A wait alone costs little accuracy, because timestamps are the ports' own. The
clocks suffer when the CPU is held longer than a Sync interval, or loses messages: every clock of
every domain through that switch, together.

- The default times are assumptions, not from a data sheet. Measure yours.
- The CPU takes the messages in the order they came: a queue that an ingress rule gives to gPTP does
  not change that.
- Not simulated: data or broadcast frames sent to the CPU (but see the next section), the traffic that brings the firmware, and
  a packet capture of the internal port.

`examples/network_live/models/managed_switch.rs` is a model of all this.
(`tests/switch_management.rs`)

### Multicast directed by the CPU

Without more, a bridge's multicast table is right from the start. In a real switch the CPU writes
it: listeners tell the switch which groups they want (IGMP, or MLD for IPv6), the CPU keeps that
list in its RAM and enters the ports in the table, and the hardware copies the frames by it.
`MulticastControl` in the management controller models this. It is off unless it is there.

```sysml
part management : SwitchManagement {
    part multicast : MulticastControl {
        :>> memory = 65536.0 [B]; :>> queryInterval = 125.0 [s]; :>> softwareForwarding = false;
    }
}
```

- **Joining.** A listener sends a join when it is up, or at the stream's `joinAt`, and once more
  within a second; at `leaveAt` it leaves. The message crosses the internal port, waits for the CPU
  (`messageWork`), and the table entry is one `tableWrite`. Until then the group is unknown:
  `unknownMulticast` floods or drops its frames, and what a listener misses counts as lost.
- **Several switches.** A switch joins towards the talkers for the listeners behind it, after its
  own CPU has handled their messages. A bridge without control passes the messages on in hardware.
- **Limits.** Each listener takes `membershipSize` of `memory`; one that finds no room is refused.
  A group that finds no room in `multicastEntries` has no entry until another one goes.
- **Silence.** The switch asks every `queryInterval`, and at once at a port that comes up; listeners
  answer at a random time within `maxResponseTime`. Who misses two rounds is taken off the list.
- **Reboot.** The CPU forgets the list and asks again. The table goes on meanwhile, unless
  `bootResetsSwitch`: then multicast is unknown until the listeners have answered.
- **`softwareForwarding`** (off by default). Frames of a group without an entry go to the CPU,
  which sends them to the listeners on its list. They cross the internal port twice, take RAM while
  they wait and `forwardWork` each, and hold up gPTP, unless `ptpFirst`.

The summary's `management[].multicast` has joins, leaves, refusals, the highest use of RAM and the
longest time from a wish to the entry; `<bridge>.management.multicast.*` and
`<bridge>.multicastTable.entries` have them over time. A capture shows the real IGMPv3 or MLDv2
packets.

Simplified: the messages are untagged, in the queue of priority 6, and need no VLAN admission; every
switch asks on its own (no election of one querier); no source filters. Not together with `l2` or
`tcamOnly`, which forward by other tables. Multicast that is fed from outside does not use the
table. (`tests/multicast_control.rs`)

## The CPU and RAM of an ECU

An ECU receives streams, works on them in pipelines (`PipelineSpec`) and sends the results.
Without more, a pipeline takes its `processingDelay`, however many run at once, and receiving and
sending take the times of `stack`. A `Processor` in any station (ECU, MCU, sensor, actuator) makes
them share `cores` and RAM. It is off unless it is there.

```sysml
part brain : Ecu {
    :>> cores = 2;
    part processor : Processor {
        :>> memory = 67108864.0 [B]; :>> copyRate = 8.0E9 [bit/s];
        attribute :>> receiveWork { :>> mean = 5.0E-6 [s]; }          // CPU time per Ethernet frame
        attribute :>> sendWork { :>> mean = 5.0E-6 [s]; }
        part detect : Workload { :>> memory = 2.0E6 [B]; :>> priority = 1; } // of pipeline `detect`
    }
}
```

In `.msysml`: `processor cores 2 memory 67108864 receive 5 us send 5 us copy 8 Gbps` in the `ecu`,
and `memory 2000000 priority 1 rate 4 Gbps` in the `pipeline`. In Rust: `EndStation { processor:
Some(Processor { .. }), .. }`.

**The CPU.** Each of these waits until a core is free:

| Work | CPU time |
|---|---|
| take in an Ethernet frame | `receiveWork`, + its bytes at `copyRate` |
| a run of a pipeline | the pipeline's `processingDelay`, + the bytes of its input at the workload's `inputRate` |
| build an Ethernet frame | `sendWork`, + its bytes at `copyRate` |

Receiving and sending go before the pipelines and interrupt them, as interrupts do. A pipeline of
higher `priority` interrupts one of lower. An interrupted run goes on later where it stopped. The
times of `stack` come on top, and cost no CPU.

**The RAM.** What finds no room in `memory` is lost:

| What | From | Until |
|---|---|---|
| a received Ethernet frame | its arrival | the frame it is part of is complete and used, or lost |
| the input of a pipeline that works at its own rate | the input is complete | a newer one replaces it |
| a run of a pipeline: the workload's `memory`, and the input that started it | the start, also if it waits for a core | its result is ready |
| a frame to send | its release | its last Ethernet frame has left the NIC, or was dropped there |

**When frames are sent.** A stream that a pipeline emits goes when a run is ready. The pipeline
works on each frame of its input, or at its own `fps`: free-running, or on a clock of the ECU. An
ECU with two Ethernet ports can follow a gPTP clock on each (`otherClocks`), and each pipeline
names the domain it goes by (`FrameSync::DomainClock`).

**How large they are.** `bytesPerFrame`, or `minBytesPerFrame` and `maxBytesPerFrame` (`bytes 2000
to 9000`): then each frame's size is drawn anew, every size as likely as another. Frame *k* of a
stream has the same size in every run with the same `seed`, whatever else the network does; all
listeners of a group get the same frame. `<stream>.frameSize` has the sizes over time. The buffer
bounds of `net-check` take the largest. This needs no `Processor`.

**Results.** The summary's `processors` has the load and the load expected from the model, the
longest queue, interruptions, the highest use of RAM, what was lost for lack of it, and CPU time and
waits per kind of work; a pipeline has its longest time as well. `<node>.processor.busyCores`,
`.queue`, `.memoryUsed` and `.lost` have them over time. `net-check` warns when the streams and
pipelines ask for 70 % of the CPU (`processor_overload`). The buffer bounds do not know the CPU:
runs that waited can end close together, and their frames then meet at a port. In a live run everything but `cores` and whether there is a `processor` can be changed, also with a control
`patch` on `nodes.<node>.processor`.

- The default times are assumptions, not from a data sheet. Measure yours.
- CPU cost is a time, not a number of clock cycles: another CPU needs other times.
- gPTP takes no CPU here, and its timestamps are the port's own. Multicast that nobody on the
  station wants is refused by the NIC.
- Other software is a pipeline with `fps`, no input and no output.
- Not simulated: caches and the memory bus, an interrupt for several frames at once,
  priorities among received frames, a time limit after which a run is given up.

(`tests/processor.rs`)

## Late power-up, power failure and cables

By default everything is on and connected before the run starts. A node's `power` and a link's
cable times change that:

```sysml
part brake : Ecu {
    port :>> eth : EthPort;
    part :>> power { :>> onAt = 0.5 [s]; :>> bootTime = 0.3 [s]; }   // also offAt, onAgainAt
}
interface l : Link connect brake.eth to sw.p1 { :>> linkUpTime = 0.05 [s]; }
// also connectedAt, disconnectedAt, reconnectedAt
```

In Rust: `*net.power_mut("brake")? = PowerSupply::late(ms(500.0), ms(300.0))` and
`net.link_mut("l")?.link_up_time_s = ms(50.0)`. The times are simulation times.

What a node and a link do is in the library, as the state machines `PowerState` and `LinkState`; the
simulator runs those.

- **A node that is off or starting** releases no frames and takes none in. When it runs, its gPTP
  starts from nothing and its clock has to lock. A power failure loses the received parts of
  datagrams. A switch's management controller boots (its own `bootTime`) once the switch runs.
- **A link is up** when its cable is in, both ends have power and `linkUpTime` has passed. When it
  goes down, what waits in the queues of its two ports and what is on the wire is lost, and a switch
  forgets the addresses it learned there. Such a frame is dropped as `link down`, one that reaches a
  node that is still starting as `node not running`; both count as lost.

**Results.** The summary's `startup` has for every node: power on, running, clock first locked, and
the first frame of every stream it listens to. A run that starts to count before a stream's first
frame says so in a warning. What to read there: how long a late ECU is without its
data, and whether it is its boot, its link or its clock that takes the time.

- The `settleTime` of a `SyncAccuracy` requirement counts from when the node runs.
- The times are part of the model's plan: a live run cannot change them while it runs.
- Not simulated: a supply voltage that sags, wake-up by a network message, sleep.

(`tests/startup.rs`)

## SOME/IP service discovery

A service whose events are ordinary streams. Every listener of one of its events is a client: it has
to find the service and subscribe before the server sends it anything.

```sysml
part objects : SomeIpService {
    ref :>> server = radar;
    attribute :>> events = ("toEcu", "toLog");          // streams that leave the server
    part :>> timing { :>> cyclicOfferDelay = 1.0 [s]; :>> timeToLive = 3.0 [s]; }
}
#stream flow toEcu of UdpDatagram from radar.eth to ecu.eth { ... }
```

In Rust: `net.service("objects", "radar", &["toEcu", "toLog"])`, which returns the part to change.

What each side does is in the library, as the state machines `OfferState` (the server),
`SearchState` (a client) and `SubscriptionState` (what the server knows of a client); the simulator
runs those. They follow AUTOSAR's
[SOME/IP Service Discovery Protocol Specification](https://www.autosar.org/fileadmin/standards/R22-11/FO/AUTOSAR_PRS_SOMEIPServiceDiscoveryProtocol.pdf)
(R22-11, 5.1.4):

- **Server:** when its node runs, its link is up and `readyTime` has passed, it waits for a random
  initial delay, sends its first offer, repeats it with a wait that doubles, and then offers every
  `cyclicOfferDelay`.
- **Client:** it waits for its own random delay and sends a find, repeated in the same way, until an
  offer comes. After the repetitions it only listens. It subscribes at every offer, which renews the
  subscription.
- **Time to live:** an offer or a subscription that is not renewed for `timeToLive` ends. So a server
  that loses power is given up only then; one that withdraws its service (`withdrawnAt`) says so,
  and its events stop at once.
- A find is answered to that client alone, after a random `requestResponseDelay`. A
  client also waits for one before it answers an offer to everybody; an offer to it alone it answers
  at once.

The messages travel through the ports, queues and switches like all other frames, and can be lost
there. They appear as streams named `objects.offer[ecu]`, `objects.find[ecu]`,
`objects.subscribe[ecu]`, ... (`"streams"` of the summary), and a capture holds their real SOME/IP
bytes, which Wireshark decodes (UDP port 30490).

**Results.** The summary's `services` has for every client: since when it looks, how many finds it
sent, and when it found the service, was subscribed and got its first event. With the times of
[late power-up](#late-power-up-power-failure-and-cables) this answers how long a late ECU takes to
get its data: `first_event_s` minus `power_on_s`. States to record: `<sys>.<service>.offerState`,
`<sys>.<service>.clients[<node>].searchState` and `.subscriptionState`.

- The timing values are the project's to choose: AUTOSAR gives none. The defaults here are
  assumptions.
- An event that is sent to a multicast group goes out while anybody is subscribed, and reaches every
  listener of the group.
- Not simulated: methods and fields (so no initial event at a subscription), events over TCP,
  refused subscriptions, several entries in one message, multicast options in a confirmation, the
  detection of a reboot from the session number.

(`tests/service_discovery.rs`)

## Model values only

Every value the simulator uses comes from the model or the SysmlStdNet library's defaults.
When neither gives one, the reader still supplies a value but lists it in
`NetSpec.code_defaults`, and `net-sim` prints the list as a warning. That list is empty for the
reference model and for every network the builder generates (`tests/model_params.rs`,
`tests/builder_matrix.rs`). Physical constants of Ethernet, IP and UDP (preamble, inter-frame
gap, header sizes, the minimum frame) are fixed by the standards, not modelled. Packet
addresses are derived from the model's structure (see Packet capture).

## Not simulated yet

The simulator reports each of these as a warning; none is ignored silently.

| Feature | Plan phase |
|---|---|
| CBS / TAS shapers | P3 |
| 802.3br preemption | P3 |
| Announce and BMCA (`bmcaEnabled`) | P3 |
| Closed control loops | P4 |
| Prefixed units (G8) | — |

gPTP crossing a transparent bridge is sent once per downstream gPTP node; it does not use the
multicast tables.
