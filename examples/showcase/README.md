# Showcase: the examples in one program

`rsysdsl-examples` has every command of `rsysdsl`, and knows the examples by name. The plain
`rsysdsl` has no model built in and works on files.

```bash
# One model's live page (opens target/sim-live/dishwasher.html in a browser, offline):
cargo run -q -p showcase -- sim-view --model dishwasher

# Every simulation, plus target/sim-live/index.html that links them:
cargo run -q -p showcase -- sim-view --all

# Any other command on an example:
cargo run -q -p showcase -- budget --model dishwasher --format markdown
```

Offline (gated network), with a built binary: `scripts/build-sim-pages.sh OUT_DIR`.

## Adding a model

A new example needs one entry in `models()` in `src/lib.rs`, plus a dependency on its model and
simulation crates. Everything else comes from those crates: the scenarios, the trace, and the block
diagram (derived from the model's connections).

Signal names must be `<instance>.<attribute>` (for example `washTub.water_temp_k`). The diagram
uses that prefix to connect signals to blocks.

## Your own models

A model outside this workspace gets the same commands the same way: a program whose `main` calls
`sysml_cli::run` with its models. `src/main.rs` here is all of it.
