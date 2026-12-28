---
name: rsysdsl-network
description: Model, run and debug an in-vehicle Ethernet network with rsysdsl (cameras, switches, ECUs, gPTP clocks, VLANs, priorities, TCAM rules, buffers, deadlines). Use for a new network, a failed network requirement, lost or late frames, or clock offsets.
---

# Networks: model, run, debug

A network is a Rust function written with `sysml_net::network!`. The compiler checks its structure, the
simulator checks its behavior, and both can be written as SysML v2. The whole loop on one page, with
real output: [`docs/WORKED_EXAMPLE.md`](../../../docs/WORKED_EXAMPLE.md).

## Start

```sh
rsysdsl new my_net --network --dir /path/outside/rsysdsl/my_net   # a camera, a switch and an ECU
cd /path/outside/rsysdsl/my_net
rsysdsl net-watch --once                                          # compile, check, run 1 s, report
```

The first build takes a few minutes. Edit `src/lib.rs`, then run `rsysdsl net-watch --once` after
every change; it also prints what changed since the last run. Work in small steps. It simulates 1 s; for
more, add `--short 3`. If a build is killed for lack of memory, set `CARGO_BUILD_JOBS=1`.

## Rules

1. Never change a requirement, a deadline or a limit to make a run pass. Report the failure instead.
2. A value that the user or the source did not give is a draft. In the `with` block:
   `let speed = sysml_net::draft!(net, "cam.eth.linkSpeed", mbps(100.0), "no datasheet yet");`, then use `speed`.
   Do not present a guess as a fact.
3. Read every finding, also when the run passes: a finding says what can go wrong in other conditions.
4. Done means: `all requirements pass`, no `error` finding, every remaining warning explained to the user.
5. Keep the line `sysml_net::sysml_checks!(network);`. Without it every run warns `UNCHECKED MODEL`, and pages carry it
   as a watermark.

## Write

| You want | Write |
| --- | --- |
| a camera, ECU, microcontroller, actuator, other station | `cam: Sensor [eth] {}`, `Ecu`, `Mcu`, `Actuator`, `EndStation` in `nodes` |
| a switch with its ports | `sw: Bridge [p1, p2, p3] {}` |
| a cable | `cam_cable: cam.eth <-> sw.p1 {}` in `links`; one cable per port |
| a port's speed | in the `with` block: `net.port_mut("cam", "eth").unwrap().link_speed_bps = mbps(100.0);`; a cable runs at its slower end |
| VLANs of a port | switch: `port p1 vlans [10, 20];` inside the switch; other nodes, in the `with` block: `net.port_mut("ecu", "eth").unwrap().vlans = vec![20];`. Without it a port is in VLAN 1 |
| traffic | `video: cam.eth -> ecu.eth vlan 10 pcp 5 { bytes_per_frame = Some(Bytes(9_000.0)); release = ..; deadline_s = Some(ms(5.0)); }` |
| one stream to several receivers | one stream per receiver, all with `group = Some("front".into());` |
| when frames are sent | `Release { period_s, phase_s, pattern, active_fraction, .. }`; `pattern`: `Paced`, `PerLineBurst`, `SingleBurst` |
| a queue or buffer limit | `set { shared_buffer_b = Some(Bytes(64_000.0)); egress.queue_capacity_b = Some(Bytes(32_000.0)); }` in the switch |
| a rule that drops or redirects frames | `rule name on [p1] { offset = ..; value = ..; mask = ..; action = TcamAction::Drop; }` |
| "arrives in time, nothing lost" | `ok: video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };` in `satisfy`; the limit is the stream's `deadline_s` |
| "clocks agree within 1 µs" | `sync: gptp = RequirementKind::SyncAccuracy { max_offset_s: us(1.0), settle_time_s: ms(500.0) };` |
| the clock that the others follow | in the `with` block: `net.gptp.grandmaster = Some("ecu".into());` |

A time, rate, size or frequency is never a bare number; the compiler refuses one. Times: `ms(5.0)`,
`us(1.0)`, `ns(25.0)`, `Seconds(2.0)`. Rates: `gbps(1.0)`, `mbps(100.0)`. Sizes: `Bytes(1500.0)`, `kib(4.0)`.
Frequencies: `Hertz(30.0)`; `Hertz(30.0).period()` is a time. Import them from `sysml_net::net`. Other names
say their unit: `_ppm`, `_c`. Inside `{ .. }` you
assign fields of the Rust type. All types with every field, default and explanation are in
`crates/sysml-net/src/net/vocabulary.rs` (search `pub struct Bridge`). Larger examples:
`examples/network_live/models/*.rs` (VLANs, multicast, TCAM, two clock domains, several ECUs, MIPI).

## Debug

```sh
cargo run -q --bin emit > my_net.sysml
rsysdsl net-sim my_net.sysml --out run          # each failed requirement prints `more: rsysdsl net-query ..`
rsysdsl net-query run '*.sw.*' --at 0.2         # any state at any time; `*` matches
rsysdsl net-view run -o run.html                # the run as a page
```

| Report | Meaning, and where to look |
| --- | --- |
| rustc: `cannot find type p4 in module sw` | the name is wrong; ports, rules and streams are types |
| rustc: `no cable is connected to port` | a stream starts or ends at a port that `links` does not have |
| rustc: `expected Seconds, found floating-point number` | a bare number: write `ms(5.0)` (or `us`, `ns`, `Seconds`) |
| `buffer_overflow_risk` | bursts meet in a switch. Change `phase_s`, use `Paced`, shape the sender (`station.nic.shaping_rate_bps`: it sends slower than its cable allows), or a larger buffer. A warning that stays after you moved the phases means: before the clocks are locked, the bursts can still meet. Tell the user |
| `vlan_mismatch` | the receiver's port is not in the stream's VLAN and discards everything: set its `vlans` |
| `coherent_burst_backlog` (info) | where streams meet, with the largest backlog and delay |
| `link_overload` | more traffic than the cable can carry, on average: lower it or raise the speed |
| frames late | `<system>.<stream>.lastLatency`, then `<system>.<node>.egress[<port>].queues[<n>].occupancy` on the way |
| frames lost | `<system>.<node>.egress[<port>].queues[<n>].drops`, `<system>.<switch>.sharedBufferUsed`, `<system>.<stream>.framesLost` |
| clock offset too large | `<system>.<node>.clock.trueOffsetFromGm`, `.clock.servo.servoState`; is there a path of cables to the grandmaster, and is `settle_time_s` long enough? |
| `mac_clash`, `ip_clash`, `l2_loop` | the message names the ports; `allow` is only for a fault that is meant |

What the simulator covers and leaves out: `crates/sysml-net/README.md`, "What is modelled" and "Not simulated yet".
