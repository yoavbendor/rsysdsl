# How rsysdsl works

```text
Rust model  --macros-->  IR  --emit-->  SysML v2 text  --> any SysML v2 tool
    ^                    |  \
    |                    |   \--> checks, budgets, traceability, pages, simulation
    +---- Rust source <--+<-------- lift <-- SysML v2 text
```

The IR (`sysml-ir`) is the one form that every command reads. A model gets there from Rust, through the
macros, or from SysML text, through the lifter. From there it goes back to either.

## Why a compiler

A model is only useful when it is right, and people and AI agents both make mistakes that look right.
`rustc` finds a whole class of them in seconds, always, with the place and often the fix: a connection
to a port that does not exist, two ports that do not fit, a value in watts where seconds are expected, a
requirement ID that nobody defined, a state that no transition leads to. Hardware design
([RHDL](https://github.com/samitbasu/rhdl)), communication protocols
([Rumpsteak](https://github.com/zakcutner/rumpsteak)) and embedded pins (`embedded-hal`) use the same
idea.

## Three kinds of code

Behavior that is hidden in ordinary code does not appear in the SysML or in the traceability matrix, so
nobody reviews it. rsysdsl separates:

1. **Structure** (`#[sysml::package]`). Only `#[sysml::...]` items are allowed. A plain function, `impl` or
   unannotated struct in a package is a compile error.
2. **Modeled behavior.** `#[sysml::calc]` (formulas), `#[sysml::action]` (steps), `#[sysml::state]` (modes
   with guards, timers and actions) and `#[sysml::require_constraint]`. Each is at once the SysML text and
   the code that runs; what has no SysML form does not compile.
3. **Everything else** (physics, fault injection, test benches) lives in a separate crate, for example
   `apollo11-sim` for `apollo11-model`. Cargo lets it depend on the model and never the other way.

## The crates

| Crate | What it holds |
| --- | --- |
| [`sysml-core`](../crates/sysml-core) | The contracts that rustc checks: ports, units, requirements, ISO 26262 levels. `no_std`, no dependencies. |
| [`sysml-ir`](../crates/sysml-ir) | The model as data, and the simple questions about it: expressions, names, products, open points. |
| [`sysml-macros`](../crates/sysml-macros) | The `#[sysml::...]` macros and the translation of Rust expressions to SysML. |
| [`sysml-dsl`](../crates/sysml-dsl) | What a model crate uses: `use sysml_dsl::prelude::*`. |
| [`sysml-std`](../crates/sysml-std) | Ready-made bases: power, motion, electronics, software, thermal, timing. |
| [`sysml-emit`](../crates/sysml-emit) | Writes the model as SysML text. |
| [`sysml-analyze`](../crates/sysml-analyze) | Checks and analyzes the model: values, validity, audit, lint, traceability, budgets, design spaces. |
| [`sysml-view`](../crates/sysml-view) | Draws the model as a page. |
| [`sysml-lift`](../crates/sysml-lift) | SysML text to IR, IR to Rust source, and the round-trip comparison. |
| [`sysml-sim`](../crates/sysml-sim) | Scenario runner, discrete events and exhaustive state search. |
| [`sysml-net`](../crates/sysml-net) | Networks: vocabulary, checks, simulator, browser page. |
| [`sysml-net-check`](../crates/sysml-net-check) | The network checks at compile time. |
| [`sysml-cli`](../crates/sysml-cli) | The `rsysdsl` command, and `run` for a program with models of its own. |

## The command, and models built into it

`rsysdsl` reads files and builds model crates; it has no model of its own. Simulations are Rust code, so
`verify`, `sim-view` and `model-check` need a program that contains them. Such a program is a few lines:

```rust
fn main() -> std::process::ExitCode {
    let pump = sysml_cli::BuiltInModel::new("pump", "Water pump", pump_model::build_model)
        .scenarios(pump_sim::scenarios());
    sysml_cli::run("pump-tool", vec![pump])
}
```

It has every command of `rsysdsl`, and `--model pump` where `rsysdsl` takes files. The examples are built
into one like it, `rsysdsl-examples` ([`examples/showcase`](../examples/showcase)).

## What the tests prove

`cargo test --workspace` runs everything; `scripts/test-side-by-side.py` runs the same in about two thirds of the time. The parts to know when you judge the library:

- **Wrong models do not compile:** `crates/sysml-dsl/tests/ui/` and `crates/sysml-net/tests/ui/` hold one
  file per mistake, with the exact message.
- **The SysML is valid.** An independent parser, [Open-MBEE/sysml-toolkit](https://github.com/Open-MBEE/sysml-toolkit),
  reads what rsysdsl writes, together with the official OMG library, without an error or a warning.
- **Every model is checked by one line:** `sysml_checks!(build_model);` adds the strict audit, lint, the gaps
  and every product of a product line to the model's tests (`crates/sysml-emit/src/checks.rs`). CI refuses
  an example without it (`scripts/model-checks-line.py`). A model without the line still runs, but says so: runs
  print `UNCHECKED MODEL` and pages carry it as a watermark. The line writes `checked_model()` and marks the
  SysML text; the mark says that the checks exist, not that they pass (`crates/sysml-ir/src/checked.rs`).
- **SysML survives the round trip.** The 28 files of Airbus' Apollo 11 model go to the IR and back; part of it goes on to
  Rust, is compiled, and gives the same SysML again. Details: [`COVERAGE.md`](../COVERAGE.md).
- **Rust and SysML mean the same:** generated models with random numbers are computed on both sides and
  compared (`crates/sysml-lift/tests/agreement.rs`).
- **The checks find mistakes:** planted bugs must be caught (`.github/workflows/planted-bugs.yml`).
- **Nothing changes by accident:** `golden/` records every output of the example models (`scripts/golden.py`).
- **The simulator is fast enough:** its instructions per run are recorded in `golden/instructions.json`.

No check replaces a review of a model by a person who knows the system.
