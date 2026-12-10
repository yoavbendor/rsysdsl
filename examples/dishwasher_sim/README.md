# Dishwasher simulation

Builds the simulation, runs every scenario, and writes one live HTML page with the data flow, events and requirement results.

```bash
cargo run -p dishwasher-sim --example live
```

Then open `target/sim-live/dishwasher.html` in a browser. It works offline. Use **Play** or the scrubber to move through the recorded run, pick a scenario tab at the top, and click an event to jump to it.

Scenarios: nominal wash, door opened mid-wash, flood fault.
