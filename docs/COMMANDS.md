# The commands by job

Generated from the program; `UPDATE_DOCS=1 cargo test -p sysml-cli commands` writes it again.
`rsysdsl <command> --help` lists the options.

## Author: write a model

| Command | What it does |
| --- | --- |
| `new` | Create a new model crate that compiles |
| `check` | Build, emit, audit and lint a model crate, with a fix per problem |
| `explain` | Say what a code of a finding means and how to repair it |
| `tbd` | List what is still open, with reason, owner and due phase |
| `emit` | Write a Rust model as SysML v2 |
| `lift` | Turn SysML files into Rust source |
| `view` | Draw the model as an interactive web page |
| `paint` | Draw a live self-painting WebAssembly page for a model |
| `elevate` | Find parts that share structure and propose a common base |
| `layer` | Propose core, variants and features for products mixed in one place |
| `product-matrix` | Table of what each product of a product line is made of |
| `note` | Write a line into the shared session log |

## Check: is it valid, complete and traced

| Command | What it does |
| --- | --- |
| `review` | Audit, lint, cross-checks and a map of the model in one report |
| `audit` | Find wrong references, orphan requirements and missing verification |
| `lint` | Find weak structure: missing hierarchy, reuse and physics |
| `validate` | Check SysML files against the standard, with an independent parser |
| `trace-matrix` | Table from each requirement to what satisfies and verifies it |
| `safety-report` | Safety goals, failure ranking and smallest fault combinations |
| `roundtrip-check` | Check that SysML -> model -> SysML loses nothing |
| `reconcile` | Compare a model with a knowledge graph of its documents |

## Analyze: numbers and consequences

| Command | What it does |
| --- | --- |
| `budget` | Add up mass, power, heat, cost and latency against their limits |
| `trade-study` | Evaluate every design variant and keep the best trade-offs |
| `what-if` | Change each parameter a little and rank what matters most |
| `refute` | Prove that some design meets the requirements, or show which clash |
| `slice` | Cut out one aspect of a model, such as power or safety |
| `blast-radius` | Show everything that a change of a requirement touches |
| `codependence` | Show how two or more requirements depend on each other |

## Simulate: run it

| Command | What it does |
| --- | --- |
| `verify` | Run the closed-loop scenarios and report which requirements hold |
| `run` | Compile a model to WebAssembly and run it locally |
| `sim-view` | Run a model's simulation and write it as a web page |
| `model-check` | Try every reachable state of a small state model |

## Network: model, run and debug an in-vehicle network

| Command | What it does |
| --- | --- |
| `net-watch` | On every save: check the network, run it and show what changed |
| `net-check` | Find address clashes and loops in a network |
| `net-sim` | Simulate a network and report which requirements hold |
| `net-query` | Read any state of a recorded run at a given time |
| `net-view` | Draw a recorded run as a web page |
| `net-serve` | Connect live network pages to captures, control and other programs |
| `net-import` | Turn a SysML network into Rust source |
| `net-export` | Write a network as SysML |
| `net-config` | Generate an example network of a chosen size |
| `net-wasm` | Run a `.msysml` network simulation in WebAssembly with streaming PCAPNG I/O |
