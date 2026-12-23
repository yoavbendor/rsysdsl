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

