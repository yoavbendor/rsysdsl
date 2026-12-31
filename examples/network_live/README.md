# Live network simulation in the browser

One offline HTML page that runs a network model and the simulator in the browser and draws
the `net-view` viewer while the run goes on.

```sh
rustup target add wasm32-unknown-unknown
# From SysML: the files are imported to a Rust model first (rsysdsl net-import).
python3 scripts/build-network-live.py crates/sysml-net/sysml/NetSensorsRef.sysml -o /tmp/live.html
# From a Rust model: one file with one `pub fn <name>() -> Network`.
python3 scripts/build-network-live.py my_model.rs -o /tmp/live.html
```

Open the page directly; it needs no server.

- **The model is compiled in.** `build.rs` includes the file named by `RSYSDSL_LIVE_MODEL`
  (default: the checked-in Baseline8 import), and the model and the simulator become one
  WebAssembly module.
- **The page reads the model.** A worker runs the model in `sysml_net::sim::LiveSim`. Each time
  bucket is read from the model's live instances (port queues, busy time and drops, clock
  offsets and servo states) by `sysml_net::view::LiveView`, and sent to the page.
- **What you see.** The topology, the clock chart and the tables fill in while the run goes on,
  and the scrubber follows the newest bucket unless you move it back. The verdicts appear when
  the run ends. You can pause the simulation and choose its speed: as fast as possible, real
  time, 0.1× or 0.01×.
- **Same results.** The live buckets agree with the viewer built afterwards from the recorded
  run (`crates/sysml-net/tests/live_view.rs`), and the verdicts equal a plain run's
  (`tests/live.rs`). `scripts/check-network-live.py` checks a built page in headless Chromium.
- **Limits.** Within a bucket, clock offset extremes come from five samples. Queue peaks, busy
  time and drops are exact.

## Change the network in the page

Every live page has a **Port** panel. Pick a port in its list or in the port table to see its
settings and queues, and to:

- **Edit the cable.** Change the link speed (both ends) and the delay, or connect a free port to a
  free port of another node. The run restarts with the edit. The edits are kept in the page's
  address, so a link to the page carries them.
- **Capture.** Saves the 20 ms before the shown time as pcapng, both ends of the cable. The page
  replays the run from 0 with the same edits and loads, so a late capture takes longer.
- **Export the model.** Saves the edited network as Rust, ready for `build-network-live.py`. Load
  changes are not part of the model.

`--rolling` makes a page that runs on in real time until you stop it, and keeps the last
`--buckets` buckets of 50 ms. If the model has multicast streams, you can raise their load (up to
32×) while it runs. Several `.rs` files make one page with a model selector:

```sh
python3 scripts/build-network-live.py --rolling examples/network_live/models/*.rs -o /tmp/live.html
```

The controls are in `controls.js` and reach the simulation (`live.js`) through the window events
listed at its top. A page with controls of its own can replace that file.

## Feed real packets and control the run

A run can take packets from outside (a sensor, a capture, another program) in place of a modeled
port's own traffic, and scripts or AI agents can inspect and change it while it goes on. Both work
the same way in a native run (`net-sim`) and in the page (through `net-serve`).

### Native: `rsysdsl net-sim`

```sh
rsysdsl net-sim crates/sysml-net/sysml/NetSensorsRef.sysml \
  --feed drive.pcapng --feed-map cam0=a1.eth --speed 1 \
  --control unix:/tmp/sim.sock --start-paused
```

`--feed` takes a pcapng file, a named pipe or `-` (stdin). `--feed-map` says which modeled port
sends an interface's packets. A run that is paused or slower than its producer stops reading, and
the pipe holds the producer; no packet is dropped.

**The same feed gives the same run**, from a fast file or through a slow pipe, at any `--speed`. A
capture can have its packets slightly out of order, so the run stays 1 ms of capture time behind the
newest packet (`--feed-reorder-ms`). A packet that is later than that is moved to the first time
that is still open, which depends on the capture alone; the end of the run says how many there were.

**Do a session again.** Commands take effect whenever they arrive, so `--control-log FILE` writes
each one that changes the run with its simulation time. `--replay FILE`, with the same model, options
and feed, gives the same run without anybody at the controls. `{"op": "get_log"}` returns the same
list, in the page too. One thing cannot be replayed: a `feed.configure` sent while a feed runs, since
it drops the packets that were already read.

### In the page: `rsysdsl net-serve`

```sh
python3 scripts/build-network-live.py --rolling examples/network_live/models/*.rs -o site/live.html
rsysdsl net-serve --dir site
# Each sensor posts its own pcapng stream, as long as it likes.
sensor-program | curl -T - -X POST http://127.0.0.1:8765/ingest/cam0
```

Then open the page with the addresses of the server's two WebSockets:

```text
http://127.0.0.1:8765/live.html?board=0&ws=ws://127.0.0.1:8765/ws/sim&control=ws://127.0.0.1:8765/ws/control&feed_map=cam0=<node>.<port>
```

| Parameter | Meaning |
|---|---|
| `ws` | Where packets come from (`/ws/sim`). |
| `control` | Where agents' commands come from (`/ws/control`). |
| `feed_map` | `IF=NODE.PORT[:MODE[:PTP]]`, several with commas or repeated. `IF` is the name after `/ingest/`, or `*`. `MODE`: `replace` (default) silences the port's modeled traffic, `overlay` adds to it. `PTP`: `channel` (default), `passthrough` or `drop`, for the gPTP frames below. |
| `feed_scale` | Divides the time between packets: 2 replays a capture twice as fast. |
| `token` | The server's `--token`. Escape it as in any URL (`+` is `%2B`). |
| `board` | Which model of a page with several. |

The **Feed .pcapng** button feeds a file without a server, through the same `feed_map`, or out of
the network's first port if there is none.

What to expect:

- **Time.** The first mapped packet is due at simulation time 0, or now for a loaded file. The run
  never passes the time up to which all packets have arrived.
- **Several sensors** are merged by timestamp, so their clocks must agree. One that is connected
  and sends nothing holds the others back for `--merge-hold-ms` (200 ms). A packet that is later
  than that is moved to the time already sent, and counted in `/health` as `late_frames`.
- **A slow or paused page** holds the sensors (their `POST` blocks). `--drop-on-backpressure` drops
  instead.
- **Reload** the page when you like: the new page gets the interface headers and the packets from
  there on, and agents reach the new page. With two pages open, the newest has the feed and control.
- **gPTP.** With `channel`, the device's gPTP frames take part in the model's time sync, and the
  model's answers go back: `--feed-out FILE` on either command. `passthrough` forwards them as
  data, `drop` ignores them.

### Agents

`agent_control_example.py` is a client for all three transports in plain Python. It reads the
schema, tries a patch, applies it, steps, sets the speed and resumes:

```sh
python3 examples/network_live/agent_control_example.py unix:/tmp/sim.sock --link trunk
python3 examples/network_live/agent_control_example.py ws://127.0.0.1:8765/ws/control
```

Use its `Control` class for more, e.g. `sim.set("links.trunk.bit_error_rate", 1e-6)` or
`sim("step", dt_s=0.01)`; `sim("get_schema")` lists what can change while the run goes on, and
`sim("hello")` all commands. In the page itself, `networkLiveControl({v: 1, op: "get_state"})` does
the same. The page shows what agents do: steps, pauses, speed, restarts and the end.

### Limits

- **A patch pauses the run** while the network checks run again: 0.01 s for Baseline8 in a release
  build.
- **The end of the feed does not end the page's run**, since more sensors can connect. Use Stop.
- **Another network.** If an agent loads one with other nodes or ports, the page keeps drawing the
  one before it and says so.
- **Security.** A page of another site is refused; `--allow-origin https://...` lets one in. Any
  program on the machine can still reach the server. Set a `--token` when that matters, and before
  binding to anything but `127.0.0.1`.
- `net-serve` ignores pcapng's Simple Packet Blocks, which have no timestamp.

`scripts/check-network-live.py PAGE.html --serve target/release/rsysdsl` checks all of this in
headless Chromium.

## Save the edited network

**Export model (Rust)** and **Export model (SysML)** save the network with your edits. Both build the
same network again: put the Rust file back into this page, or give the SysML file to `net-sim`.

## Synthetic TCAM example

Two switches classify a tagged IPv4 UDP stream and rewrite its VLAN from
101 to 202 on the trunk, then to 303 toward the listener. The second switch
requires VLAN 202 at ingress. The example checks timed delivery against
a 1 ms deadline.

```sh
cargo run -p sysml-net --example tcam_two_switch -- /tmp/tcam-two-switch.pcapng
tshark -r /tmp/tcam-two-switch.pcapng -T fields -e frame.interface_name -e vlan.id
python3 scripts/build-network-live.py examples/network_live/models/tcam_two_switch.rs -o /tmp/tcam-two-switch.html
```

Open the HTML in a browser to see the same Rust model run in WebAssembly.

## Switch with a management controller (`managed_switch.rs`)

`models/managed_switch.rs`: one CPU behind the switch's `port0` runs gPTP for six ports and two
time domains. It saves a new setting at 2 s, and writes firmware and reboots from 4 s on. The page shows
the CPU's load and state next to the clocks: all of them go to holdover together, while the
cameras' frames keep flowing.

```bash
python3 scripts/build-network-live.py examples/network_live/models/managed_switch.rs -o /tmp/managed-switch.html
```

## ECU + Logger PC + MIPI CSI-2 reference model (`ecu_logger_mipi.rs`)

`models/ecu_logger_mipi.rs` (`pub fn model() -> Network`) combines Phases 1–3 in one
automotive architecture:

- `logger_pc`: 2 Ethernet ports (`eth0` VLANs `[100, 300]`, `eth1` VLANs `[100, 200]`),
  2 port-bound gPTP client clocks (`clock` in `veh_domain`, `clock_b` in `aux_domain`), and a
  `HostStack` RX/storage sink budget.
- `ecu_perception`: 4 staggered MIPI CSI-2 cameras (`csi0..csi3`), reactive pipelines emitting
  VLAN 100 multicast camera logging (`cam_log` to `logger_pc.eth0` and `logger_pc.eth1`), VLAN 200
  unicast perception objects to `ecu_fusion`, VLAN 300 health, and `gptp_relay` to `mcu_actuator`.
- `ecu_fusion`: Domain A (`veh_domain`) Grandmaster with an `EthStream`-triggered pipeline
  emitting VLAN 200 control commands to `mcu_actuator` and VLAN 100 `fusion_log` multicast.
- `mcu_aux_gm`: Domain B (`aux_domain`) Grandmaster sending VLAN 200 status to `logger_pc.eth1`.

```sh
python3 scripts/build-network-live.py examples/network_live/models/ecu_logger_mipi.rs -o /tmp/ecu-logger-mipi.html
```

## 6-FPS Harmonic System Burst Lab (`harmonic_burst_lab.rs`)

`models/harmonic_burst_lab.rs` (`pub fn model() -> Network` and
`pub fn model_with_sync(synced: bool, staggered: bool) -> Network`) models 6 harmonic frame rates
(`9, 10, 18, 20, 30, 36 fps`) across 4 MIPI CSI-2 cameras (`cam_30`, `cam_36`, `cam_18`, `cam_20`)
and 3 ECUs (`ecu_vision`, `ecu_fusion`, `ecu_planner`) connected through a core `TimeAware` L2
switch (`sw_core`) to `logger_pc` and `mcu_ctrl`:

- VLAN 100: multicast logging streams from all 6 periodic pipelines to `logger_pc.eth`
  (with `HostStack` RX sink budget).
- VLAN 200: unicast inter-ECU perception (`ecu_vision`/`ecu_fusion` -> `ecu_planner`) and
  control (`ecu_planner` -> `mcu_ctrl`).
- VLAN 300: unicast health telemetry to `logger_pc.eth`.
- `model_with_sync(synced, staggered)` lets you compare clock-synced aligned (`t = 1.0 s` /
  `2.0 s` correlated harmonic burst), clock-synced staggered, and free-running drifting schedules.

```sh
python3 scripts/build-network-live.py examples/network_live/models/harmonic_burst_lab.rs -o /tmp/harmonic-burst-lab.html
```

## 2-Switch, 3-ECU, 2-MCU, 3-Port Dual-Clock ADAS Logger (`multi_ecu_adas_logger.rs`)

`models/multi_ecu_adas_logger.rs` (`pub fn model() -> Network`) models a multi-zone ADAS
logging architecture:

- `sw_front` & `sw_rear`: `TimeAware` L2 bridges linked by a 2.5 Gbps trunk carrying VLANs 100,
  200, 300, and 400.
- `ecu_front`: 2 `DomainClock`-synced MIPI cameras @ 30 fps + 30 fps ISP pipeline emitting VLAN
  100 multicast logging and VLAN 200 perception to `ecu_central`.
- `ecu_rear`: 2 `DomainClock`-synced MIPI cameras @ 20 fps + 20 fps ISP pipeline emitting VLAN
  100 multicast logging and VLAN 200 perception to `ecu_central`.
- `ecu_central`: `veh_domain` Grandmaster + 18 fps fusion pipeline collecting `perc_front` &
  `perc_rear` -> VLAN 200 control (`ctrl_chassis` to `mcu_chassis`), VLAN 100 multicast
  `fusion_log`, and VLAN 300 periodic health.
- `mcu_chassis`: gPTP slave in `veh_domain`, receives VLAN 200 control and emits 10 fps VLAN 300
  health to `logger_pc.eth0`.
- `mcu_time_aux`: `aux_domain` Grandmaster (`TimeSource::External`), emits 9 fps VLAN 400
  diagnostics to `logger_pc.eth2`.
- `logger_pc`: 3 Ethernet ports (`eth0` VLANs `[100, 300]` locked to `veh_domain`, `eth1` VLAN
  `[100]` redundant multicast port, `eth2` VLAN `[400]` with `PortClock` `clock_aux` locked to
  `aux_domain`) and an NVMe `HostStack` RX sink budget.

```sh
python3 scripts/build-network-live.py examples/network_live/models/multi_ecu_adas_logger.rs -o /tmp/multi-ecu-adas-logger.html
```

