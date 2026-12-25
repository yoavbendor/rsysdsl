# Documents and tools that were taken out

`docs/` holds what is true today. Finished plans, trial reports, hand-offs and tools no longer used are in the history of
`main`, all of them in commit `85905eb`. To read one:

```sh
git show 85905eb:docs/HANDOFF.md
```

To see them all at once: `git worktree add ../rsysdsl-archive 85905eb`.

| Path in that commit | What it is |
| --- | --- |
| `docs/DEVELOPMENT_PLAN.md`, `docs/SPRINT_CONSOLIDATE_PLAN.md` | The first two work plans, November 2026 |
| `docs/HANDOFF.md` | State after them, with open questions to the owner in its section 5 |
| `docs/HANDOFF_ANTIGRAVITY.md` | Hand-off of the logic checks ([LOGIC_REQUIREMENTS.md](LOGIC_REQUIREMENTS.md)) |
| `crates/sysml-net/HANDOFF_FEED_CONTROL.md` | Hand-off of the live traffic feed |
| `docs/HAIKU_TRIAL.md`, `docs/trials/` | Trials of small models that write models, with the rules, keys and grades |
| `docs/BROWNFIELD_AB_RESULTS.md` | The PX4 documents turned into a model, with and without a knowledge base |
| `docs/FAILURE_SPEED_AND_ERRORS.md` | How fast errors are found, measured on the old builder |
| `docs/eval/small-model-review/`, `docs/reviews/` | Two reviews of the evaluation work |
| `docs/plans/2026-12-07-networked-sensors/` | The network simulator: plan, and gaps G1 to G12 of the lifter then |
| `docs/plans/2026-12-18-rust-model-live-sim/` | Why the simulator runs on the Rust model (design) |
| `docs/plans/DES_PTP_SIM_PLAN.md` | The first clock synchronization simulation |
| `docs/plans/2026-12-09-product-line-layers/` | The product line layers |
| `docs/plans/2026-12-08-awesome-sysml-triage/`, `docs/AWESOME_SYSML_BACKLOG.md` | Ideas from other SysML tools; parked |
| `tools/small_model_eval/` | A small model fills in JSON templates, a compiler writes the Rust. `tools/modeling_loop` took its place |
| `docs/RUST_TRICKS_BACKLOG.md`, `docs/SIMULATION_VISION.md` | Ideas, not planned |
