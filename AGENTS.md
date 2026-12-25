# `rsysdsl` Agent Authoring Guide (`AGENTS.md`)

You are authoring a **System as Code** model in **`rsysdsl`** — a strongly typed Rust DSL that compiles into **OMG-valid SysML v2 (`.sysml`)** and validates against the official OMG Standard Library (`sysml.library`).

> **Core idea:** You write **idiomatic Rust** (`struct`, `enum`, `#[sysml::*]`). The `rustc` compiler enforces ports, connections, specializations, requirement IDs, state targets, and ISO 26262 safety rules at compile time. `sysml-emit` deterministically generates valid `.sysml` for VS Code viewers (`JamieD.sysml-v2-support` / `sysml-reactflow`).

---

## 1. Golden Rules (Non-Negotiable)

0. **User Models Live Out-of-Source — NEVER put user models in `rsysdsl/examples/`.** `examples/` holds official repository showcases only. `rsysdsl new <name>` now defaults to an out-of-source standalone crate at `~/my_sys/<snake_name>` (or pass `--dir <path-outside-rsysdsl>`) and refuses to write inside the `rsysdsl` repo unless a maintainer explicitly passes `--in-repo-example`.
1. **Author ONLY Rust in `src/` — NEVER hand-edit `.sysml`.** `.sysml` is a compiled build artifact.
2. **No semantic leakage inside `#[sysml::package]`:** Raw `fn`, `impl`, `static`, `trait`, or unannotated `struct`/`enum` inside a `#[sysml::package]` module are **compile errors**.
   - Use `#[sysml::attr(default = ..., unit = "...")]` for parameter values (`impl Default` is auto-generated).
   - Use `#[sysml::require_constraint(expr)]` for requirement predicates.
   - Use `#[sysml::require_logic("...")]` for requirements that state relations, named values or concepts (no numbers); the package checks them for contradiction at compile time (`docs/LOGIC_REQUIREMENTS.md`).
   - Use `#[sysml::transition(on = Event, guard = expr, to = State)]` for guarded transitions.
   - Use `#[sysml::action] pub fn ...` for steps, `entry` / `during` / `exit` / `effect` to run them in a state machine, `after =` / `when =` for time and conditions, and `#[sysml::calc(rate_of = Part::field)]` for a law of physics (PATTERNS Pattern 12).
   - Use `#[sysml::calc] pub fn ...` for pure calculations.
   - Put physics loops, test harnesses, or fault injectors in a separate `<system>_sim` crate (or `#[cfg(test)]`).
3. **Never invent requirements, thresholds, limits or units** that are not in the user's diagram or documents. A gap is a **TBD with a written reason**, not a comment or a guess: `tbd_value = "reason"` (value not given, no `default`), `tbd_unit = "reason"` (unit not given), `#[sysml::tbd(reason = "...")]` (element open), `#[sysml::connect(tbd = "reason", ...)]` (link whose protocol is open). This includes numbers inherited from concrete `sysml-std` parents (such as 50 Hz / 230 V on `AcMainsSupply`; abstract `sysml-std` bases and flow items carry units only, with no numeric defaults): redefine those your source specifies, blank the ones it leaves open with `redefines = "...", tbd_value = "reason"`; `rsysdsl lint` lists the rest as `inherited_std_default`. Every TBD is emitted as `@TBD`, listed by `rsysdsl tbd`, and must be resolved by its `resolve_by` phase (`concept < preliminary < detailed < release`, default `detailed`): `rsysdsl audit --strict --maturity <phase>` fails on any TBD due at or before that phase (`release` = zero TBDs). Never add a TBD where the source gives the value, and never raise a `tbd-baseline.json` except deliberately, in the same commit as the new TBD.
4. **A product line is modules -> product core + product features -> products, in layer packages — never one package with every product mixed in.** Use `#[sysml::module]`, `#[sysml::product_core]`, `#[sysml::feature]` and `#[sysml::product]` (PATTERNS Pattern 11, `examples/power_tools_line/`; scaffold with `rsysdsl new <name> --product-line`); `rsysdsl product-matrix` shows who has what, `--product <P>` slices one product.
5. **Never finish without running the verification loop** (`cargo test` -> emit `.sysml` -> `rsysdsl audit --files ... --stdlib --strict`) and reading the `readiness:` line.
6. **A requirement without an implementation link means the implementation model is NOT ready.** Model **all** requirements from the source — never leave prose-only leaf requirements (use `#[sysml::require_constraint]`, `#[sysml::require_logic]`, refine with children, or mark `#[sysml::tbd]`). Bare `#[sysml::satisfy(req = R)]` with zero `bind(...)` design bindings and zero `#[sysml::verify]` cases is a **paper satisfy** (blast radius = 0): it only clears `concept`. `rsysdsl audit --strict --maturity <phase>` enforces the full readiness ladder:
   - **`preliminary`:** every non-TBD requirement must be coupled via `bind(...)` or `#[sysml::verify]` (directly or via downstream refinement), zero prose-only leaf requirements, and at least one requirement when parts exist.
   - **`detailed`:** zero tautological or hollow requirements, and every `#[sysml::safety_goal(safe_state = "...")]` must match a modeled state in the satisfying part/assembly's `#[sysml::state]`.
   - **`release`:** zero open TBDs and 100% of constrained requirements backed by a passing verification verdict.
   Use `rsysdsl blast-radius --files ... --req <ID> --strict` to confirm every requirement has real design/test coupling, and `rsysdsl-examples verify --req <ID>` (with `Monitor::verified_by::<V, R>`) to run its tests.

---

## 2. Quickstart: Creating & Verifying a New System Model

Scaffold every new user model with `rsysdsl new <name>`. It generates a compiling, **out-of-source standalone crate** at `~/my_sys/<snake_name>` (or `--dir <path-outside-rsysdsl>`) with the guided 4-step layered structure (`<Name>Types` -> `<Name>Requirements` -> `<Name>Subsystems` -> `<Name>Context`), a unique `emit-<kebab>` binary, and audit/lint tests — keeping user models completely separate from `rsysdsl/examples/`:

```bash
# 0. Install the CLI once as `rsysdsl` (from the repo root; re-run after pulling changes).
#    Without installing, `cargo run -q -p sysml-cli -- <cmd>` from the repo root is equivalent.
cargo install --path crates/sysml-cli

# 1. Scaffold an out-of-source standalone crate at ~/my_sys/my_system (package `my-system`).
#    Refuses to overwrite an existing directory, and refuses paths inside the rsysdsl repo
#    unless a maintainer explicitly passes `--in-repo-example`.
rsysdsl new my_system
# Custom out-of-source location: `rsysdsl new my_system --dir /path/to/my_system`.
#   Its Cargo.toml has its own [workspace] and ABSOLUTE path deps (sysml-dsl, sysml-std, sysml-emit, sysml-analyze)
#   on this checkout. Run steps 2-3 inside the crate (`cd ~/my_sys/my_system && cargo test`) or with
#   `--manifest-path ~/my_sys/my_system/Cargo.toml`; the JSON printed by `rsysdsl new` lists exact commands.
# One file per package (types.rs, requirements.rs, subsystems.rs, context.rs) with source-required
#   values and a TBD-reason test: `rsysdsl new my_system --split`.

# 2. Fast compile + unit tests (run inside ~/my_sys/my_system)
cargo test

# 3. Emit OMG-valid .sysml for VS Code SysML v2 / sysml-reactflow
#    (--omit-std keeps the sysml-std library packages out of the file; audit/lint/view load them)
cargo run -q --bin emit-my-system -- -o target/my_system.sysml --omit-std

# 4. Strict 0-error / 0-warning OMG Standard Library audit + orphan requirement check. A pass does not mean
#    verified: read the `audit:` summary line (open TBDs; requirements pass / fail / unknown). Add
#    `--maturity <phase>` only when the project has reached that phase (it fails on TBDs due by then).
rsysdsl audit --files target/my_system.sysml --stdlib --strict --pretty

# 5. Export ASPICE bidirectional traceability matrix (Markdown or CSV)
rsysdsl trace-matrix --files target/my_system.sysml --format markdown

# 6. Check architecture & hierarchy smells (duplicate parts, unclassified interfaces, flat assemblies)
rsysdsl lint --files target/my_system.sysml --strict --format markdown

# 6b. List open TBDs (gaps in the source); gate them by phase with `audit --maturity <phase>`
rsysdsl tbd --files target/my_system.sysml --format markdown

# 7. Generate a standalone interactive offline HTML viewer (opens directly in Chrome/Edge; 0 VS Code extensions or internet)
rsysdsl view target/my_system.sysml --view interconnection -o target/my_system.html
```

### A network instead of a system

For cameras, switches and ECUs on Ethernet, the vocabulary, the checks and the simulator already exist:
do not model packets or queues yourself.

```bash
rsysdsl new my_net --network && cd ~/my_sys/my_net   # a camera, a switch and an ECU in src/lib.rs
rsysdsl net-watch --once                             # after every edit: compile, check, run, what changed
cargo run -q --bin emit > my_net.sysml && rsysdsl net-sim my_net.sysml --out run
rsysdsl net-query run '*.sw.*' --at 0.2              # a failed requirement prints the query to use
```

Read [`.agents/skills/rsysdsl-network/SKILL.md`](.agents/skills/rsysdsl-network/SKILL.md) first (one page).

---

## 3. MBSE & Visio -> `rsysdsl` Concept Map

You do **NOT** need to write raw SysML v2 textual syntax. Prefer specializing from **`sysml-std`** (`use sysml_std::prelude::*;` + prepend `sysml_std::std_packages()` in `Model::new(...)`) instead of reinventing common flows, comms, power, mechanics, electronics, HMI, or natural bodies!

| System / Visio Concept | `rsysdsl` Rust Construct | Key Rule |
| --- | --- | --- |
| **Diagram / Layer** | `#[sysml::package(name = "MyPkg")] pub mod my_pkg { ... }` | Put `#[sysml::import("ScalarValues::*")]`, `#[sysml::import("SI::*")]`, `#[sysml::import("SysmlStdFlows::*")]`, etc. ONLY when used in that package. |
| **Abstract Base Type** | `#[sysml::part(abstract)]`, `#[sysml::port(abstract)]`, `#[sysml::interface(abstract)]` | Extract shared ports/attributes into an abstract base (`abstract part def`). |
| **Subsystem Blueprint** *(Definition)* | `#[sysml::part] pub struct Controller { ... }` | Reusable type (`part def`). |
| **Subsystem Instance** *(Usage — box inside box)* | `#[sysml::part] pub ctrl: Controller` *(field inside assembly struct)* | Owned child instance (`part`). |
| **Inheritance & Redefinition** (`is-a` / `:>>`) | `#[sysml::specializes(BasePart)]` + `#[sysml::attr(redefines = "field", default = ...)]` + `#[sysml::port(redefines)]` | `rustc` checks ancestor chains at compile time! Use `#[sysml::port(redefines)]` to reuse inherited parent ports with 0 Open-MBEE warnings. |
| **Product Line in Layers** (modules, base/optional, per-product) | `#[sysml::module]` / `#[sysml::module(variant_of = M)]`, `#[sysml::product_core]`, `#[sysml::feature(core = C, requires(..), excludes(..))]` / `#[sysml::feature(variant_of = F, adapt(x = V))]`, `#[sysml::product(core = C, features(..), adapt(x = V))]`, `#[sysml::package(layer = "modules"\|"core"\|"features"\|"products")]` | `rustc` checks core/feature parts are modules, `adapt` picks a variant of that usage's module, features share the product's core, `requires`/`excludes`, layer discipline and `core.x.y` connect paths. `rsysdsl lint` adds PL001-PL008; `rsysdsl product-matrix`; `emit --product P` / `--split DIR` / `--as-variation`; `view --product-line [--product P]` (the layers as a page); `layer --files old.sysml` (proposes the layers for a mixed model). PATTERNS Pattern 11. |
| **Product-Line Variants** (`variation`/`variant`) | `#[sysml::variation(of = BasePart)] pub enum MyOpt { A(SubA), B(SubB) }` | `rustc` verifies every variant payload specializes `BasePart`. |
| **Logical -> Physical Allocation** | `#[sysml::allocate(name = "fnToHw", from = logical, to = hw)]` | Placed on parent assembly; `rustc` checks both dotted paths. |
| **Arrow Payload** (signal/fluid/power) | `#[sysml::item] pub struct TempReading { ... }` | Derive `Debug, Clone, Copy, Default`. Prefer `SysmlStdFlows::*`. |
| **Arrow Endpoint** (Port) | `#[sysml::port]` with `#[sysml::out_item]` / `#[sysml::in_item]` / `#[sysml::inout_item]` | Directed ports MUST connect `Port` <-> `Conjugated<Port>`. Use `#[sysml::port(symmetric)]` for bidirectional buses (CAN/I2C/Ethernet). |
| **Arrow Between Boxes** | `#[sysml::interface]` + `#[sysml::connect(interface = Bus, name = "...", from = a.p_out, to = b.p_in)]` | Placed on the parent assembly struct; `rustc` checks field names and port compatibility! Protocol not in the source: `#[sysml::connect(tbd = "reason", name = "...", from = ..., to = ...)]` (TBD channel, ports unchecked). |
| **Parameter / Property** | `#[sysml::attr(default = 50.0, unit = "W")] pub power: Quantity<f64>` | Every numeric attribute declares exactly one of `unit = "..."`, `dimensionless` (counts, ratios, flags), `tbd_unit = "reason"`, `custom_unit = "reason"` (with `unit`). Use base SI units (`s`, `m`, `kg`, `N`, `W`, `V`, `A`, `K`, `Hz`, `Pa`, `J`); composites in ASCII (`m/s`, `m^3/s`, `N*m`, `J/(kg*K)`). Unknown / non-OMG units (`kN`, `ms`, `%`) and dimension-mismatched constraints/guards are compile errors. |
| **Gap in the source (TBD)** | `#[sysml::attr(unit = "W", tbd_value = "reason")]`, `#[sysml::tbd(reason = "...", owner = "...", resolve_by = "preliminary")]` | Counted debt, never a hidden guess: `rsysdsl tbd --files ...` lists it, `audit --maturity` gates it, `tbd --baseline ... --check` ratchets it. See PATTERNS Pattern 8. |
| **Requirement + Provenance** | `#[sysml::requirement(id = "REQ-001")]` + `#[sysml::rationale("Source: Doc §3.2")]` + `#[sysml::require_constraint(...)]` | Link every requirement via `#[sysml::satisfy(req = MyReq, id = "REQ-001")]` on a part (0 orphans!), also across packages. Limits get `default = <spec value>`; measured values get `#[sysml::attr(unit = "...", evidence)]` with **no default** (never copy the limit). |
| **Function / Behavior** | `#[sysml::action]` + `#[sysml::perform(name: ActionTy)]` on a part | Allocates functions to logical/physical parts. |
| **Operating Modes / Faults** | `#[sysml::state(subject = Assembly)] pub enum Mode { ... }` | Variants = states; `#[sysml::initial]` marks start; `#[sysml::transition(on = Evt, guard = ..., to = Target)]`, or `after =` / `when =` instead of `on =`. |
| **What It Does / Steps** | `#[sysml::action] pub fn stop(pump: &mut Pump) { pump.on = false; }`, run by `#[sysml::entry(stop(subject))]`, `during`, `exit` or `effect = ...` | One definition is the SysML `action def` and the code that `Machine` runs. A wait is a state. PATTERNS Pattern 12. |
| **Rate of Change** (physics) | `#[sysml::calc(rate_of = Kettle::temperature)] pub fn warming(kettle: &Kettle, ...) -> f64` | Also makes `warming_step(&mut kettle, ..., dt_s)`, which integrates it. |
| **Flow With Contents** / **Bound Values** | `#[sysml::flows(name = "frames", flow = Stream, of = Image, from = a.x, to = b.x)]`, `#[sysml::bind(a.v = b.v)]` | On the owning part; `rustc` checks paths and types. PATTERNS Pattern 13. |
| **Formula / Budget** | `#[sysml::calc] pub fn margin(limit: f64, actual: f64) -> f64 { limit - actual }` | Only pure arithmetic/comparisons & calls to other `#[sysml::calc]` fns. Reuse `SysmlStdFlows` physics calcs! |
| **Same name in two packages** | `#[sysml::part] pub m: crate::left::Motor` | Allowed: the full path is the identity, and the Rust type says which one. In text (`ty = "..."`, `expr = "..."`) write the path: `Left::Motor`. `ambiguous_name` (lint) and `ambiguous-name` (audit) list names that fit several. |
| **ISO 26262 Safety** | `#[sysml::safety_goal(...)]`, `#[sysml::fmea(...)]`, `#[sysml::independent(...)]`, `#[sysml::asil_decompose(...)]` | Include `iso26262_metadata_package()` in `Model::new(...)` and `#[sysml::import("ISO26262Metadata::*")]`. |
| **SW Partition / Task** *(SW/HW execution)* | `#[sysml::specializes(SwPartition)]` (markers `AiComponent`, `SafetyGuardrail`) owning `#[sysml::part]` tasks `#[sysml::specializes(SwTask)]` with `period` / `deadline` / `wcet` redefined in `s` | `sysml-std` `SysmlStdSoftware` (PATTERNS Pattern 10). ASIL = the `#[sysml::safety_goal]` the partition satisfies (no ASIL attribute). |
| **ECU / Bus / SW->HW Mapping** | `#[sysml::specializes(ComputeNode)]` (`cores`, `maxUtilization`), `#[sysml::specializes(BusChannel)]` (`latency` in `s`), `#[sysml::allocate(from = partition_or_task, to = node)]`; data via `SwData` / `SwDataPort` / `SwDataLink` specializations | `rsysdsl lint` rules: `E003` timing & node utilization, `E004` AI/QM data into ASIL C/D without a guardrail partition or fallback state, `W001` unallocated ASIL partition (errors fail lint). See `examples/automotive_aeb/`. |

---

## 4. Reading Visio Inputs

- **PNG / SVG image:** List every box (subsystem), nested container (parent assembly), and directed/bidirectional arrow (payload + source -> target) before writing Rust.
- **`.vsdx` file:** A `.vsdx` is a ZIP archive of XML pages. Extract shape labels and connectors quickly with:
  ```bash
  python3 -c "import zipfile, xml.etree.ElementTree as ET, sys
  with zipfile.ZipFile(sys.argv[1]) as z:
    for n in sorted(z.namelist()):
      if n.startswith('visio/pages/page') and n.endswith('.xml'):
        root = ET.fromstring(z.read(n))
        texts = [' '.join(t.itertext()).strip() for t in root.iter() if t.tag.endswith('}Text')]
        print(n, [t for t in texts if t])" diagram.vsdx
  ```
- **Text / Mermaid / Spec docs:** Map each entity/arrow/requirement directly using Section 3.

---

## 5. Incremental Crystallization Protocol (5 Phases)

Always build the system in **compiling, auditable increments** — never try to model an entire corpus in one giant pass:

1. **Phase 1 — High-Level Skeleton (Visio -> IBD):**
   - Create 1–2 packages (`Architecture` or `TypesAndPorts` + `Architecture`) importing `sysml-std` packages (`SysmlStdFlows`, `SysmlStdComms`, `SysmlStdPower`, `SysmlStdMechanics`, `SysmlStdElectronics`, `SysmlStdHmi`, `SysmlStdNatural`, `SysmlStdSoftware`, `SysmlStdTiming`).
   - Specialize `sysml-std` bases (`PowerSource`, `ElectricMotor`, `Microcontroller`, `SensorBase`, `HmiPanel`, `ThermalEnclosure`, `AmbientEnvironment`, etc.) and wire arrows via `#[sysml::connect]`.
   - Always include **one top-level context `#[sysml::part]`** composing all top-level boxes so `rsysdsl view` renders a clean connected Internal Block Diagram (IBD).
   - **Gate:** `cargo test` + `emit` + `rsysdsl audit --files ... --stdlib --strict` -> **0 errors, 0 warnings** (open TBDs are expected in the skeleton).
2. **Phase 1.5 — Refactor & Generalize (`rsysdsl lint`):**
   - Run `rsysdsl lint --files target/my_system.sysml --strict --format markdown`.
   - Refactor copy-paste parts into `#[sysml::part(abstract)]` parents + `#[sysml::specializes]` + `#[sysml::variation]`, classify custom interfaces under an end-less abstract base (`#[sysml::interface(abstract)] pub struct EnergyChannel {}` + `#[sysml::specializes(EnergyChannel)]`; never strip interfaces from connects), and break flat >10-part God-assemblies into domain subsystems (`Power`, `Electronics`, `Mechanics`, `HMI`).
   - **Gate:** `rsysdsl lint --strict` -> **CLEAN (0 warnings)**.
3. **Phase 2 — Requirements & Document Provenance:**
   - Add a `Requirements` package with `#[sysml::requirement(id = "...")]`.
   - Record source traceability on every requirement using `#[sysml::rationale("Source: <doc>, <section/page>")]` and `///` doc comments.
   - Add `#[sysml::require_constraint(...)]` for quantitative limits and `#[sysml::satisfy(req = ..., id = "...")]` on realizing parts.
   - **Gate:** `audit --stdlib --strict` -> **0 orphan requirements** + `trace-matrix --format markdown` shows 100% linkage. Its `audit:` summary line lists the open TBDs: each must be a gap in the source with a reason, never a value the source gives (Rule 3).
4. **Phase 3 — Functions, Modes & Calculations:**
   - Add `#[sysml::action]` + `#[sysml::perform(...)]`, executable guarded `#[sysml::state]` enums, and `#[sysml::calc]` formulas (reusing `SysmlStdFlows` physical laws).
   - **Gate:** Unit tests exercise `evaluate()`, `dispatch_with()` (returns `StepOutcome::Ignored` for an event no transition takes; `step_with()` returns `Err` for it), and `#[sysml::calc]` functions; `audit --stdlib --strict` stays at 0 errors / 0 warnings.
5. **Phase 4 — ISO 26262 Safety & Closed-Loop Simulation (Optional):**
   - Add `#[sysml::safety_goal]`, `#[sysml::fmea]`, `#[sysml::independent]`, `#[sysml::asil_decompose]`, and (if needed) a separate `<system>_sim` crate (`sysml_sim::Scenario` for RK4 ODEs, `sysml_sim::des` for nanosecond packet/PTP DES, `sysml_sim::bfs` for exhaustive state-space checking).

---

## 6. On-Demand Reference Skill & Examples (Load Only When Needed)

Keep your context small — only read these files when you need copy-pasteable templates or hit a compiler/validator error:

- **Compact small-model guide (< 1,500 tokens) + 1-command check (`rsysdsl check <dir> --format markdown`):** [`.agents/skills/rsysdsl-modeling/MINI_SKILL.md`](.agents/skills/rsysdsl-modeling/MINI_SKILL.md)
- **Skill overview & phase checklists:** [`.agents/skills/rsysdsl-modeling/SKILL.md`](.agents/skills/rsysdsl-modeling/SKILL.md)
- **Copy-pasteable Rust DSL patterns (IBD, Provenance, States, Calcs, ISO 26262, `no_std`):** [`.agents/skills/rsysdsl-modeling/references/PATTERNS.md`](.agents/skills/rsysdsl-modeling/references/PATTERNS.md)
- **Compiler & Open-MBEE error -> 1-line fix + SI unit table:** [`.agents/skills/rsysdsl-modeling/references/ERRORS.md`](.agents/skills/rsysdsl-modeling/references/ERRORS.md)
- **Universal Standard Library:** [`crates/sysml-std/`](crates/sysml-std/)
- **Networks (cameras, switches, ECUs, gPTP, VLANs, deadlines): model, run, debug:** [`.agents/skills/rsysdsl-network/SKILL.md`](.agents/skills/rsysdsl-network/SKILL.md)
- **One example from a requirement to a failure and its fix:** [`docs/WORKED_EXAMPLE.md`](docs/WORKED_EXAMPLE.md); **all commands by job:** [`docs/COMMANDS.md`](docs/COMMANDS.md)
- **Simulation & live sim-view pages (only when building a `*_sim` crate; never change a model to make a sim pass):** [`.agents/skills/rsysdsl-simulation/SKILL.md`](.agents/skills/rsysdsl-simulation/SKILL.md)
- **Working reference examples:** [`examples/starter_model/`](examples/starter_model/), [`examples/solar_system/`](examples/solar_system/), [`examples/earth_water_cycle/`](examples/earth_water_cycle/), [`examples/bicycle/`](examples/bicycle/), [`examples/power_tools_family/`](examples/power_tools_family/), [`examples/dishwasher/`](examples/dishwasher/), [`examples/microwave/`](examples/microwave/), [`examples/apollo11_model/`](examples/apollo11_model/), [`examples/embedded_flight_controller/`](examples/embedded_flight_controller/), [`examples/automotive_aeb/`](examples/automotive_aeb/), [`examples/px4_fmuv6x/`](examples/px4_fmuv6x/) (trial reference: do not copy values from it), [`examples/ptp_switch/`](examples/ptp_switch/) (+ [`examples/ptp_switch_sim/`](examples/ptp_switch_sim/) for dual BFS + DES verification)

---

## 7. Brainstorming Compiler, SW/HW & Brownfield Operators (Newest -> Oldest)

Use these IR operators (they run on emitted/lifted `.sysml` in milliseconds — about 10 ms per command on the example models; changing the model itself still means a `cargo test` compile, which takes seconds) during concept exploration, brownfield ingestion, and design reviews (all support `--format json|markdown` and `--files <sysml>` or `--model <builtin>`):

`rsysdsl` takes files. `rsysdsl-examples` (`cargo run -q -p showcase --`) has the same commands and knows the examples by name: `--model dishwasher`. A project gets `verify`, `sim-view` and `model-check` for its own simulations with a program that calls `sysml_cli::run` (`examples/showcase/src/main.rs` is one).

1. **Refactor & Viewpoint Projection (`elevate`, `slice`, `view --aspect`) — Phase C1:**
   - `rsysdsl-examples elevate --model dishwasher --format markdown`: finds sibling parts sharing ≥ 2 attributes/ports, matches `sysml-std` abstract bases, and prints ready-to-paste `#[sysml::part(abstract)]` + `#[sysml::specializes(...)]` Rust skeletons.
   - `rsysdsl-examples slice --model dishwasher --aspect thermal -o target/dw_thermal.sysml`: projects a multi-domain model onto one aspect (`thermal`, `power`, `comms`, `safety`, `latency`, `mechanics`, `hmi`). Classification is structural, never by name: `sysml-std` flow items on the model's ports (`ThermalEnergy`, `ElectricalEnergy`, ...), `sysml-std` base types, attribute dimensions (`K`/`W/K` thermal, `V`/`A` power, `s` latency) and safety metadata; unclassifiable elements are listed on stderr.
   - `rsysdsl-examples view --model dishwasher --aspect safety -o target/dw_safety.html`: renders a focused offline HTML diagram for just that domain.
2. **Requirement Refutation (`refute`) — Phase B3 / C3:**
   - `rsysdsl-examples refute --model power-tools-family --max-mass-kg 2.20 --format markdown --strict`: decides whether *any* point of the design space satisfies the model's **own bound** `require_constraint`s (evaluated by the IR evaluator) plus CLI limits; if **refuted**, outputs a **minimal unsatisfiable core** over the real constraint atoms and the **minimum relaxation** of each core member on its limit attribute.
   - **Design space:** every `#[sysml::variation]` that types a usage (`#[sysml::part(variation = PackOption)] pub pack: Pack`; one choice per variation, applied at all its usages) times continuous ranges `--range <Def.attr>=<lo>..<hi>` (repeatable, bounds in the attribute's unit; another `[unit]` of that dimension is converted), sampled on `--grid` points (default 9) with each feasibility boundary bisected to 1e-6 of the range width (`boundaries`).
   - **Binding (D6):** a requirement takes part only through `#[sysml::satisfy(req = R, bind(actual_x = self.part.attr, total_mass_kg = budget(mass)))]` (`rustc` checks existence and dimension; `g` is converted to `kg`). Unbound evidence operands are `unknown` and listed as `unbound`; satisfied requirements without bindings are listed, not evaluated.
   - `status` is `pass` (some point keeps every constraint), `fail` (refuted: no point does), `unknown` (no point keeps all, but some point breaks none; that never counts as satisfied) or `not_applicable` (no variation usage / range, or nothing bound). `--max-mass-kg/--max-power-w/--max-cost-usd` constrain the budget totals of the context roots (roots holding a variation usage; `--context` overrides). `--strict` exits 1 only on `fail`. See PATTERNS Pattern 9.
3. **Variant Trade Studies & Sensitivity (`trade-study`, `what-if`) — Phase B2 / C3:**
   - `rsysdsl-examples trade-study --model power-tools-family --format markdown`: evaluates every point of the same space (variations x `--range` grid): context budget totals (`mass_kg`, `rated_power_w`, `waste_heat_w`, `unit_cost_usd`) and the margin of every bound constraint, then marks the **Pareto frontier** (minimise totals, maximise margins; only non-constant objectives every feasible point has, listed in `objectives`). `status` is `pass` (some point is feasible), `fail`, `unknown` or `not_applicable`, with `unbound`, `unevaluated` and `untracked` lists.
   - `rsysdsl-examples what-if --model power-tools-family --delta-pct 10 --format markdown`: Tornado ranking at the base point (first variant of each variation) of which parameters swing the context totals or a bound constraint's margin: ±delta on every literal attribute, or each `--range` between its bounds.
   - **Aggregate roles (D7):** a role value that is the whole subtree's total (`#[sysml::attr(budget = "mass", budget_aggregate, ...)]`) replaces its parts' values; a part and a descendant carrying the same role without it is an `overlapping aggregate` (`budget` domain `unknown`).
4. **Cross-Domain Budgets & Critical Path (`budget`) — Phase B1:**
   - `rsysdsl-examples budget --model dishwasher --max-power-w 2200 --format markdown --strict`: rolls up mass, power, waste heat (explicit, else `P*(1-eta)`), BOM cost, DAG critical-path latency (sum of each stage's latency-role attributes, e.g. LLM `ttft` + decode time), pipeline FPS bottleneck, and top-3 hot spots.
   - **Budget roles, never names:** a value counts only through its role: `#[sysml::attr(budget = "mass"|"power"|"waste_heat"|"cost"|"latency"|"efficiency"|"none", ...)]` (unit dimension checked by `rustc`: kg / W / W / dimensionless currency amount / s / dimensionless), or inherited by redefining a `sysml-std` role attribute (`PowerElement::ratedPower`, `PhysicalComponent::mass`, `wasteHeat`, `powerDraw`, `cutoffLatency`, ...). Each domain reports `status` (`pass | fail | unknown | not_applicable`; `not_applicable` means no limit), `untracked` (attributes whose dimension matches but that have no role, e.g. an untagged `ratedPowerW [W]`) and `unresolved` (role-tagged `tbd_value` / expression values); a limited domain with anything untracked or no contributors is `unknown`. The top-level `status` is the worst of the domains, and `not_applicable` without any limit; `ok` is true only for `pass`; `--strict` exits 1 on `fail` and `unknown`. Tag the attribute or opt it out with `budget = "none"`.
   - **Requirement evaluation in `audit`:** every `require constraint` is also evaluated on the requirement's own values (`requirement_evaluations`: `pass | fail | unknown | error`). `audit --strict` fails (exit 1, `requirement-evaluation-error`) only on `error` (unresolved name, dimension or unit-scale mismatch, bad calc call); On the requirement's own values a `fail` is a `requirement-fails` warning, because defaults are a self-consistency check, not verification evidence. Where a part supplies the values (`bind(...)`), those are judged instead, over all variants: a design that does not meet its requirement fails `--strict`, and so does one whose values cannot be evaluated (`requirement-not-judged`). The JSON `verification` field and the stderr line `audit: N open TBDs; requirements: P pass, F fail, U unknown, E error` say what a clean exit has not verified.
5. **Brownfield KG Reconciliation (`reconcile` + `cppognee/apps/docmem`) — PRs #10–#11:**
   - Fetch/index a multi-doc corpus with `tools/corpus_kg/px4_docmem_kg.py` (no-AI, 0.55 s, byte-offset + SHA-256 provenance), then run `rsysdsl reconcile --kg kg_export.json --files model.sysml --corpus-dir corpus/ --format markdown` to check entity coverage (`R001`), alias drift (`R002`), provenance % (`R003`), unresolved conflicts → `@TBD` (`R004`), and stale docs (`R005`). Its `status` is `pass`, `unknown` (KG entity coverage below `--min-entity-coverage`, default 80%) or `fail` (errors); `ok` and the exit code follow `status == pass`.
6. **SW/HW Execution Rules (`E003` / `E004` / `W001` in `rsysdsl lint`):**
   - Author SW/HW/AI execution architecture with macros on `SysmlStdSoftware` (§3 rows, PATTERNS Pattern 10, `examples/automotive_aeb/`); `rsysdsl lint --files` applies `E003` (task `wcet > deadline > period`, compute-node utilization), `E004` (ISO 26262 / ISO/PAS 8800: AI or QM partition feeding an ASIL C/D partition without a guardrail partition in between or a fallback state) and `W001` (unallocated ASIL partition) to any model that specializes those types, macro-authored or lifted. `E001` / `E002` (broken connections, dangling `satisfy`) are `rustc` errors on the macro path and strict-audit `model_ref` findings on lifted files.
7. **Deterministic Simulation & Live Trace Playback (`verify --trace` + `view --trace`) — PR #8:**
   - `rsysdsl-examples verify --list` / `rsysdsl-examples verify --scenario dw-nominal --trace target/dw_trace.json` → `rsysdsl-examples view --model dishwasher --trace target/dw_trace.json -o target/dw_sim.html` embeds an interactive Play/Pause timeline scrubber, mode pill, verdict badges, and SVG sparklines.
8. **Unified Session Trace (`RSYSDSL_TRACE` + `DOCMEM_TRACE` + `tools/trace_watch.py` + `rsysdsl note`):**
   - Point `DOCMEM_TRACE_LOG`, `RSYSDSL_TRACE_LOG`, and the zero-dependency folder watcher (`tools/trace_watch.py`) at **one shared JSONL file** to capture every `docmem` search/read-back, every real-time `.rs`/`.sysml`/`Cargo.toml` edit across both the model crate and common-parts directories, and every `rsysdsl` command/diagnostic (`RSYSDSL_TRACE=0..3`, zero overhead when off):
     ```bash
     export SESSION_TRACE=/tmp/session_trace.jsonl
     export DOCMEM_TRACE=3  DOCMEM_TRACE_LOG="$SESSION_TRACE"
     export RSYSDSL_TRACE=3 RSYSDSL_TRACE_LOG="$SESSION_TRACE"
     python3 tools/trace_watch.py --level 3 --log "$SESSION_TRACE" ~/my_sys/my_model crates/sysml-std &
     ```
   - **Agent intent notes:** Before starting a crystallization phase or tricky refactor, agents may record a 1-line intent entry into the same trace log (writes even when `RSYSDSL_TRACE=0` as long as `RSYSDSL_TRACE_LOG` or `--trace-log` is set):
     ```bash
     rsysdsl note "Wiring CAN bus ports between PDU and ECU" --phase phase-2 --model my_model
     ```
- **Wiki / documents -> model, start to finish (the default):** [`.agents/skills/rsysdsl-modeling/LIFECYCLE.md`](.agents/skills/rsysdsl-modeling/LIFECYCLE.md) (start, first model, improvement rounds with ratchet / judge / reviewer, stop rule); `python3 tools/modeling_loop/next.py <PROJ> --wiki <WIKI>` says the stage and the next command.
- **Documents -> model agent loop (an alternative way to a first model):** [`tools/modeling_loop/`](tools/modeling_loop/) drives a model (Haiku, any OpenAI-compatible model) over a docmem knowledge base to write and check an rsysdsl model; the pipeline is in [`docs/PIPELINE.md`](docs/PIPELINE.md). For Claude Haiku pass `--provider anthropic`. Before you change the loop or merge a harness of your own into it, read [`tools/modeling_loop/HARNESS.md`](tools/modeling_loop/HARNESS.md).
- **Earlier plans, trials and hand-offs:** [`docs/ARCHIVE.md`](docs/ARCHIVE.md) says where to read them.

