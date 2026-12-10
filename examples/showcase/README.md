# Showcase: every example model with a live simulation

This crate lists the example models that have a simulation and a live page. `rsysdsl verify`
and `rsysdsl sim-view` read it.

```bash
# One model's live page (opens target/sim-live/dishwasher.html in a browser, offline):
cargo run -q -p sysml-cli -- sim-view --model dishwasher

# Every model, plus target/sim-live/index.html that links them:
cargo run -q -p sysml-cli -- sim-view --all
```

Offline (gated network), with a built binary: `scripts/build-sim-pages.sh OUT_DIR`.

## Adding a model

Rust has no runtime discovery, so a new showcase model needs one entry in `models()` in
`src/lib.rs`, plus a dependency on its model and sim crates. Everything else comes from those
crates: the scenarios, the trace, and the block diagram (derived from the model's connections).

Signal names must be `<instance>.<attribute>` (for example `washTub.water_temp_k`). The diagram
uses that prefix to connect signals to blocks.

Models in `~/my_sys` (from `rsysdsl new`) are not in this workspace, so `sim-view` cannot see
them yet.
