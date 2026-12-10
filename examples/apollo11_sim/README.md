# Apollo 11 powered descent simulation

Builds the simulation, runs every scenario, and writes one live HTML page with the data flow, events and requirement results.

```bash
cargo run -p apollo11-sim --example live
```

Then open `target/sim-live/apollo11.html` in a browser. It works offline. Use **Play** or the scrubber to move through the recorded run, pick a scenario tab at the top, and click an event to jump to it.

Scenarios: nominal landing and the stuck DPS throttle fault (the requirements are expected to fail).
