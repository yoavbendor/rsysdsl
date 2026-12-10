# Microwave simulation

Builds the simulation, runs every scenario, and writes one live HTML page with the data flow, events and requirement results.

```bash
cargo run -p microwave-sim --example live
```

Then open `target/sim-live/microwave.html` in a browser. It works offline. Use **Play** or the scrubber to move through the recorded run, pick a scenario tab at the top, and click an event to jump to it.

Scenarios: nominal reheat, door opened at 45 s, and the FMEA interlock failure cases.
