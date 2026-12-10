# PTP switch (gPTP and QoS) simulation

Builds the simulation, runs every scenario, and writes one live HTML page with the data flow, events and requirement results.

```bash
cargo run -p ptp-switch-sim --example live
```

Then open `target/sim-live/ptp.html` in a browser. It works offline. Use **Play** or the scrubber to move through the recorded run, pick a scenario tab at the top, and click an event to jump to it.

Scenarios: gPTP convergence, QoS protected and unprotected. Note: the unprotected case is expected to fail.
