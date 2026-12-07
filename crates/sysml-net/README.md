# sysml-net

The networked-sensor domain of rsysdsl. It covers time-synchronized sensors (gPTP, IEEE
802.1AS, P2P delay mechanism) on switched Ethernet with TSN queues, UDP over IPv4/IPv6 with
fragmentation, and the ECUs and actuators that consume their data. The plan is in
`docs/plans/2026-12-07-networked-sensors/`.

The SysML v2 text is the source of truth. The simulator reads the IR lifted from it, so every
parameter is a model value you can edit. Nothing is a hidden constant.

```
SysML (SysmlStdNet + your config) --lift--> IR --elaborate--> NetSpec --sim--> RunSummary
                                                                      \-> Observer (every state, by SysML path)
```

## Files

| | |
|---|---|
| `sysml/SysmlStdNet.sysml` | The library. Every simulator knob is an attribute with a visible `default`. |
| `sysml/NetSensorsRef.sysml` | Baseline8: 8 sensors (2 per class), 2 time-aware bridges, 2 ECUs, 1 actuator. |
| `src/elaborate.rs` | IR → `NetSpec`: specialization chains, redefinitions, `:> ports` subsetting, `--set` overrides. |
| `src/builder.rs` | `net-config`: SysML for any target-space point. |
| `src/sim.rs` | The discrete-event network simulator (integer ns, deterministic). |
| `src/observe.rs` | The state registry, change log, JSONL run file and queries. |

## Commands

```sh
# 1. A configuration: 32 sensors, 6 switches in a tree, 4 ECUs, coherent single bursts
rsysdsl net-config --sensors 32 --switches 6 --topology tree --ecus 4 \
    --pattern singleBurst --phases coherent -o net32.sysml
rsysdsl validate --stdlib net32.sysml            # SysmlStdNet is added automatically

# 2. Simulate it; verdicts and KPIs go to stdout as JSON, every state to the run file
rsysdsl net-sim net32.sysml --out run.jsonl
rsysdsl net-sim net32.sysml --set 'sw*.kind=transparent' --set sim.duration=4 --strict
rsysdsl net-sim net32.sysml --spec               # the elaborated network, without simulating

# 3. Any internal state at any time
rsysdsl net-query run.jsonl '*.clock.servo.servoState' --at 0.2
rsysdsl net-query run.jsonl 'net.sw1.egress[p1].queues[*].occupancy' --at '2000.5 [ms]'
```

The `--set` path is relative to the system part. Its first segment may be a glob
(`*.release.pattern=paced`, `sw*.kind=transparent`). A value may carry a unit
(`d1.release.phase="4 [ms]"`). A path that matches nothing is an error.

## What is modelled

- **Clocks.** Each node has a free-running oscillator and a disciplined clock.
  - The oscillator's drift is drawn in ±`nominalDriftPpm`, and its initial offset in ±`initialOffset`, from (seed, SysML path). Random-walk wander is optional.
  - Every gPTP timestamp is taken on the oscillator (802.1AS LocalClock), quantized to `timestampResolution`, with jitter added.
  - Talkers release their frames on the disciplined clock, so sync error moves the bursts.
- **gPTP.**
  - Pdelay (`meanLinkDelay`, `neighborRateRatio`).
  - Two-step Sync/Follow_Up from the static grandmaster.
  - Time-aware bridges correct for residence time and rate ratio. Transparent bridges forward gPTP like data, so their queueing becomes time error.
  - A PI servo with the `unlocked → locking → locked → holdover` state machine and the sync receipt timeout.
- **Traffic.**
  - Release patterns: `paced`, `perLineBurst`, `singleBurst`, over `activeFraction` of each period.
  - UDP datagrams of `udpPayloadPerDatagram`. IPv4 fragments at 1480 B; IPv6 uses a fragment header, at 1448 B.
  - VLAN PCP → queue mapping.
- **Bridges.**
  - Store-and-forward, with fabric latency.
  - 8 queues per egress port, served in strict priority.
  - Per-queue capacity and a shared buffer, with tail drop.
  - Links: per-direction propagation delay with asymmetry, and bit errors.
- **Listeners.**
  - Reassembly, with its buffer and timeout.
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
| `<sys>.<node>.clock.servo.servoState`, `.integralPpm` | enum, ppm |
| `<sys>.<node>.<port>.meanLinkDelay`, `.neighborRateRatio`, `.pdelayLost` | |
| `<sys>.<node>.egress[<port>].queues[q].occupancy`, `.frames`, `.drops` | B, count |
| `<sys>.<node>.egress[<port>].txBusy`, `.linkErrors` | |
| `<sys>.<bridge>.sharedBufferUsed` | B |
| `<sys>.<node>.stack.reassemblyBytes`, `.reassemblyDrops` | |
| `<sys>.<stream>.framesReleased`, `.framesDelivered`, `.framesLost`, `.deadlineMisses`, `.lastLatency` | |
| `<sys>.<gm>.clock.syncSequence` | |

Trace levels (`sim.traceLevel`):

| Level | What is recorded |
|---|---|
| `summary` | Current value and extremes of each state. |
| `events` | Adds the **exact change log** of every state, so `net-query` can answer for any time. |
| `full` | Adds one record per enqueue, transmit, drop and delivery, and per gPTP message, with its hardware timestamp. |

The same (model, seed) always gives a byte-identical run file.

## Not simulated yet

The simulator reports each of these as a warning; none is ignored silently.

| Feature | Plan phase |
|---|---|
| CBS / TAS shapers | P3 |
| 802.3br preemption | P3 |
| Cut-through forwarding | P3 |
| BMCA | P3 |
| Closed control loops | P4 |
| pcapng and columnar sinks | P5 |
| Prefixed units (G8) | — |

gPTP crossing a transparent bridge is sent once per downstream gPTP node; there is no
multicast replication inside the bridge.
