# rsysdsl: system models as code

Write a system as Rust, and get a checked model: valid SysML v2, requirements traced to what fulfills
them, and a simulation of the same model. Models in SysML v2 can be read in and turned into Rust.

```rust
use sysml_dsl::prelude::*;

#[sysml::package(name = "Kitchen")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kitchen {
    use super::*;

    /// The oven draws no more than the socket gives.
    #[sysml::requirement(id = "OV-1")]
    #[sysml::require_constraint(power <= limit)]
    pub struct PowerLimit {
        #[sysml::attr(default = 2000.0, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::attr(default = 2300.0, unit = "W")]
        pub limit: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = PowerLimit, id = "OV-1", bind(power = self.power))]
    pub struct Oven {
        #[sysml::attr(default = 2000.0, unit = "W")]
        pub power: Quantity<f64>,
    }

    /// Runs in the simulation, and is an `action def` in the SysML.
    #[sysml::action]
    pub fn switch_off(oven: &mut Oven) {
        oven.power = Quantity::new(0.0, "W");
    }
}
```

A wrong unit, a requirement that does not exist or a cable to a missing port does not compile. That
gives people and AI agents the same quick and strict feedback.

Or write it as text, in one `.msysml` file, and need no Rust: `rsysdsl` checks and runs it in a fraction of
a second. See [`docs/MSYSML.md`](docs/MSYSML.md).

## Start

```sh
cargo install --path crates/sysml-cli        # the `rsysdsl` command; again after pulling
rsysdsl new my_system                        # a model crate in ~/my_sys/my_system
rsysdsl new my_net --network                 # or a network
rsysdsl new my_system.msysml                 # or a model as text, in one file
cargo install --path examples/showcase       # `rsysdsl-examples`: the same commands, with the examples built in
```

All commands, by job: [`docs/COMMANDS.md`](docs/COMMANDS.md) (<!-- count commands -->40<!-- end --> commands).
AI agents start with [`AGENTS.md`](AGENTS.md).

## What you can do with it

### 1. Design

Go from a diagram or documents to a model whose gaps are visible. What the source does not say is a TBD
with a reason, an owner and a phase, never a silent guess.

```sh
rsysdsl check ~/my_sys/my_system --format markdown     # build, audit and lint, with a fix per problem
rsysdsl tbd --files model.sysml --format markdown      # what is still open
rsysdsl-examples trade-study --model power-tools-family --format markdown
rsysdsl-examples refute --model power-tools-family --max-mass-kg 2.2 --format markdown
```

`refute` says whether any variant meets all requirements, and if none does, which of them clash.
From a knowledge base of documents: [`docs/PIPELINE.md`](docs/PIPELINE.md).

### 2. Develop

The model is the code: formulas, steps, state machines with timers and requirement checks run as Rust and
are written as SysML from one definition. `no_std` models run on a microcontroller
([`embedded_flight_controller`](examples/embedded_flight_controller)). Requirements can carry ISO 26262
levels, and a decomposition that the standard does not allow does not compile.

```sh
rsysdsl-examples trace-matrix --model apollo11-model --verify --format markdown
rsysdsl-examples safety-report --model embedded-flight-controller --format markdown
```

### 3. Integrate

Every SysML v2 tool can read the result, and existing SysML can be taken over. What has no Rust form yet is
reported.

```sh
rsysdsl-examples emit --model apollo11-model --raw -o apollo11.sysml
rsysdsl validate --stdlib --strict apollo11.sysml      # an independent parser and the OMG library
rsysdsl lift model.sysml -o model.rs                   # SysML to Rust
rsysdsl roundtrip-check model.sysml                    # is anything lost?
```

A simulated network takes packets from a capture or from other programs, and gives its own back
([`examples/network_live`](examples/network_live/README.md#feed-real-packets-and-control-the-run)).

### 4. Debug

A failed requirement names the element and the moment, and gives the command that shows it.

```sh
rsysdsl-examples verify --scenario all --pretty        # closed-loop runs of the example systems
rsysdsl blast-radius --files model.sysml --req OV-1    # what a change touches
```

### 5. Teach

[**The worked example**](docs/WORKED_EXAMPLE.md) goes from a sentence to a model, a run, a failure, its
cause and the repair, on one page. The live pages show a model at work, offline in a browser:

```sh
rsysdsl-examples sim-view --all                        # target/sim-live/index.html
rsysdsl-examples view --model dishwasher -o dishwasher.html
```

Small models to read first: [`starter_model`](examples/starter_model),
[`bicycle`](examples/bicycle), [`microwave`](examples/microwave).

## Networks

In-vehicle Ethernet has its own vocabulary: cameras, switches, ECUs, gPTP clocks and domains, VLANs,
priorities, buffers and TCAM rules. The compiler checks the structure, `net-check` the configuration, and
the simulator every deadline and clock.

```sh
rsysdsl new my_net --network && cd ~/my_sys/my_net
rsysdsl net-watch                                      # on every save: check, run, show what changed
cargo run -q --bin emit > my_net.sysml
rsysdsl net-sim my_net.sysml --out run                 # record a run
rsysdsl net-query run '*.sw.*' --at 0.2                # any state at any time
rsysdsl net-view run -o run.html                       # the run as a page
```

How to: [`.agents/skills/rsysdsl-network`](.agents/skills/rsysdsl-network/SKILL.md). What is modeled, and
what is not: [`crates/sysml-net/README.md`](crates/sysml-net/README.md).

## How far you can trust it

<!-- count tests -->1,384<!-- end --> tests run on every change (`cargo test --workspace`). Among them:
<!-- count refusals -->94<!-- end --> wrong models that the compiler must refuse with the right message,
an independent SysML parser over everything that is written, a round trip of the 28 files of Airbus'
Apollo 11 model, and <!-- count golden -->135<!-- end --> recorded outputs that may not change unnoticed.
The numbers on this page are counted by `scripts/readme-counts.py`, and CI fails when one is stale.

How it is built and what the tests prove: [`docs/HOW_IT_WORKS.md`](docs/HOW_IT_WORKS.md).
SysML coverage: [`COVERAGE.md`](COVERAGE.md). Known gaps and the plan:
[`docs/plans/2026-12-24-review-and-hardening`](docs/plans/2026-12-24-review-and-hardening/PLAN.md).
The code was written by AI agents. Tests and tools check it; they do not replace a human review.
Where to start one, and who has reviewed what: [`docs/HUMAN_REVIEW.md`](docs/HUMAN_REVIEW.md).

## More

- Without internet access, and in VS Code: [`docs/CORPORATE_OFFLINE_SETUP.md`](docs/CORPORATE_OFFLINE_SETUP.md)
- Requirements that contradict each other: [`docs/LOGIC_REQUIREMENTS.md`](docs/LOGIC_REQUIREMENTS.md)
- Earlier plans and trials: [`docs/ARCHIVE.md`](docs/ARCHIVE.md)

Built on the [OMG SysML v2 specification](https://github.com/systems-modeling/sysml-v2-release) and
[Open-MBEE/sysml-toolkit](https://github.com/Open-MBEE/sysml-toolkit) (parser and validator). The command
line follows ideas of [nomograph-ai/sysml](https://github.com/nomograph-ai/sysml). Round-trip model:
[airbus/apollo-11-sysml-v2](https://github.com/airbus/apollo-11-sysml-v2)
([provenance](tests/fixtures/apollo-11-sysml-v2/PROVENANCE.md)).

License: MIT or Apache-2.0. The Apollo 11 files under `tests/fixtures/` keep their MPL-2.0 license.
