---
name: rsysdsl-simulation
description: Use when writing or changing a simulation crate (`*_sim`) for an rsysdsl model, or when making its live sim-view page. Not for authoring the model itself.
---

# rsysdsl simulation and live view

A simulation runs against a model that already exists. It does not change the model. Use this guide only
when building a `*_sim` crate. Model authoring is in `.agents/skills/rsysdsl-modeling/`.

## Rules

1. **Never change a model to make a sim pass.** If the sim disagrees with the model, that is a finding. Report
   the mismatch with the numbers and the requirement, and fix the sim or raise the question. The model is the
   source of truth.
2. **Never weaken a check to make a sim pass.** Scenarios declare `expect_pass`. An unexpected result is reported,
   not hidden by changing the expectation.
3. Keep physics constants and fault injectors in the `*_sim` crate, never in the `#[sysml::package]` model.

## Build the simulation

- Implement `sysml_sim::Scenario` (fixed step RK4), or use `sysml_sim::des` for packet or PTP timing, or
  `sysml_sim::bfs` for state-space checks.
- Return a `RunResult` with a `Trace`. Its `signals` and `events` are what the page shows.

## Signal names (these drive the block diagram)

- Name every trace signal `<instance>.<attribute>`, using the Rust field names of the model:
  the part usage name, a dot, then the attribute name. Example: `washTub.water_temp_k`, `mainsSupply.mains_power_w`.
- The diagram connects each signal to its block by that prefix. A signal with another prefix draws no block.
- A unit comes from the last `_` token of the attribute: `ns`, `us`, `ms`, `s`, `k` (K), `w` (W), `kw` (kW),
  `db` (dB), `kg`, `j` (J), `bytes` (B), `a` (A), `v` (V), `m`, `hz` (Hz). Any other suffix shows no unit.
  Use the suffix that matches the value's real unit, for example `offset_from_gm_ns` or `battery_energy_j`.
- Give faults and mode changes as `TraceEvent`s (`EventKind::Fault` or `EventKind::Mode`). They appear in the events list.

## Register it (the only per-model step)

1. Add the sim crate and the model crate to `examples/showcase/Cargo.toml`, and to the workspace dependencies
   in the root `Cargo.toml` if they are not there yet.
2. Add one `BuiltInModel::new(name, title, model).scenarios(..)` entry to `models()` in `examples/showcase/src/lib.rs`.
   Rust has no runtime discovery, so this line is required.
3. In the sim crate's README, add one line: `cargo run -q -p showcase -- sim-view --model <name>`, and say it
   writes `target/sim-live/<name>.html`.

## Check it

```bash
cargo test -p showcase                                   # every scenario runs, diagrams come from the model
cargo run -q -p showcase -- verify --scenario all       # pass/fail matches each scenario's expect_pass
cargo run -q -p showcase -- sim-view --model <name>     # one page
cargo run -q -p showcase -- sim-view --all              # every page plus target/sim-live/index.html
python3 scripts/check-sim-pages.py target/sim-live       # headless: blocks, signal rows, verdicts, no errors
```

CI runs `check-sim-pages.py` on the published `_site/sims` after the Pages build, so a page that does not render
fails the build. Pages are self-contained HTML and need no network. For a gated network, use
`scripts/build-sim-pages.sh OUT_DIR`.

## A model outside this workspace

`rsysdsl` itself has no simulation built in. A project's simulation crate gets the same commands with a
`src/main.rs` of its own, and `sysml-cli` as a dependency:

```rust
fn main() -> std::process::ExitCode {
    let pump = sysml_cli::BuiltInModel::new("pump", "Water pump", pump_model::build_model)
        .scenarios(pump_sim::scenarios());
    sysml_cli::run("pump-tool", vec![pump]) // cargo run -- verify --scenario all
}
```
