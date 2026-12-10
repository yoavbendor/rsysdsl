# power_tools_family_sim — live simulation page

Runs this model's simulations and writes one live HTML page: a block diagram derived from the model, the data flow, events and requirement results.

```bash
cargo run -q -p sysml-cli -- sim-view --model power-tools-family
```

Open `target/sim-live/power-tools-family.html` in a browser; it works offline. Use **Play** or the scrubber to move through the recorded run. The connectors move only while the sim is playing. Choose a scenario tab at the top, and use the zoom menu to scale the diagram (it opens fitted to the area, and scrolls when zoomed in).
