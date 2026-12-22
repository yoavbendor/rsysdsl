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
- **Limits.** Within a bucket, queue peaks and clock offset extremes come from five samples, so
  a peak shorter than a fifth of a bucket can be missed; busy time and drops are exact.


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
