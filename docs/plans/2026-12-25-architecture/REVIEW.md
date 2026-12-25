# Architecture review, 2026-12-25

Question: is the project divided well, does each part have one responsibility, and are there other deep
problems? Reviewed: `main` at `c0fc705`. The findings describe that commit; the table at the end says what is
done since.

## Short answer

The **main line is sound**: Rust or SysML text goes into one model form (the IR), and everything reads that.
Crates depend on each other in one direction only. Model crates never depend on simulation.

**Inside** the crates, single responsibility is not followed in four places. One of them causes wrong results:
no part owns the question "which element does this name mean?". Each analysis answers it alone, most of
them wrongly when two packages use the same name.

## A1. Wrong results when two packages use the same name (critical, fixed for SysML files)

SysML allows a `Motor` in package `Left` and another in `Right`. Most of our code drops the package and looks
up `Motor`. The files in `probes/` are valid by the independent validator, and no command warns.

| Model | Command | Says | Correct |
| --- | --- | --- | --- |
| `two_formulas.sysml`: two formulas `Scale`, x2 and x1000 | `audit` | requirement **pass** | fail: 1000 is over the limit of 10. Also wrong with `Right::Scale` written out |
| `two_motors.sysml`: a motor of 1 kg and one of 100 kg | `budget` | **2 kg, pass** (200 kg when the packages swap places) | 101 kg |
| the same file | `trace-matrix` | R-1 satisfied by `Motor` | nothing satisfies R-1; `audit` says so |
| `unused_sensor.sysml`: a second, unused `SensorA2M10` | `net-sim` | 46,590 events | 10,090, as without it |
| `named_like_library.sysml`: `PhysicalComponent` extends the library's `PhysicalComponent` | `budget` | mass 0 kg, not applicable; both masses listed as untracked | 12 kg |

Cause: 26 files cut a name to its last part, with 15 private copies of the function that does it. The two
shared indexes disagree on a clash: `RoleIndex` keeps the first definition, `ir::Index` the last. `audit` was
once fixed for requirements, but only there.

Why no test noticed: no example in the golden record has such a clash, and the test that compares Rust with
SysML puts each model in a single package. The first review missed it for the same reason.

## A2. `sysml-emit` does six jobs

28,500 lines, the largest crate. Its name says "write SysML"; that is about a tenth of it.

| Job | Lines, with their tests |
| --- | --- |
| Checks: audit, lint, trace, safety, software rules, open points | 9,800 |
| Analyses: budget, trade study, refute, blast radius | 7,900 |
| Writing SysML | 3,300 |
| Evaluating expressions, values of attributes | 2,600 |
| Drawing pages | 2,600 |
| Changing models: slice, elevate, product lines | 2,200 |

Nine of its 28 modules depend on each other in a circle, so none can be read alone. The network simulator
uses only `emit_model`, but compiles the whole crate, also for the browser.

## A3. Formulas are stored as text

The IR keeps values, guards, constraints and formulas as strings (about 15 fields). The macros and the lifter
both have the parsed expression and throw it away; each reader parses the text again. Names inside it have lost
their meaning, which is why A1 also hits formulas. A typing error in one is found late, or by one command only.

## A4. The network simulator is one object

- `NetSim` has 41 fields. Splitting `sim.rs` by subject moved the functions, not the data: 16 files still
  read and write the same object, so a change to gPTP can break queues and the compiler cannot say so.
- 12 of the 18 modules of `sysml-net` depend on each other in a circle: model, checks, simulator, recording
  and page.
- The network vocabulary has 65 plain numbers with the unit in the name (`duration_s`) and not one `Quantity`.
  Models of systems get their units checked by rustc; networks do not. That is against the core idea.

## A5. The `rsysdsl` tool contains the examples

- The installed tool compiles Apollo, the dishwasher, the microwave and their relatives, 14 crates, into itself.
- A command without a file reports on a built-in example. `rsysdsl budget` in your own project prints
  `"ok": true`, about our dishwasher. The default differs: three commands use the dishwasher, eight Apollo,
  five the power tools. An agent can take that for its own result.

## A6. Many words for one verdict

Eight types say pass, fail or unknown, and five say error, warning or info, each a bit different. In `budget`, a
total without any limit is a "pass". "Nothing to check" must never look like "checked and good".

## Not problems

- `sysml-core`, `sysml-std`, `sysml-lift` and `sysml-macros` each have one job. Cycles inside the macros are
  a matter of file layout.
- `sysml-sim` holds a scenario runner, an event queue, a state search and a page. They are small and independent.
- `examples/` as separate model and simulation crates is right.

## The rule for names

A thing is its full path. `project1::sub2::Motor` and `project2::sub1::Motor` are two things, and no table or
comparison may treat them as one. Equal last names are normal and are never refused.

- **A short name is allowed** where SysML allows it. It means the definition of the own package, else of the
  packages around it, else of their imports.
- **Never a guess.** If a package imports two packages with a `Motor` and writes only `Motor`, that is an error
  with both paths. So is a `Motor` that the package cannot see, when there are several.
- **Reports** say `Motor` when there is one, the full path when there are several.

How: `sysml_ir::scope` finds what each name in a model means and gives definitions that share a name their path
as name, before any analysis looks at the model. An analysis can therefore keep looking up by name. The library
of the tool keeps its names, because the analyses know `PhysicalComponent` by that.

## What to do, in this order

| Step | Done when | State |
| --- | --- | --- |
| 1. **The full path is the identity** of a definition in a SysML file, in every analysis and the network reader | the table in A1 shows the correct column; a CI check refuses new private name cutters | **done**, see below |
| 2. **The full path in Rust too:** the macros record which module a type is in, and the lifter writes the path everywhere | a model with two definitions of every kind means the same in Rust and in SysML, both ways | **done**, see below |
| 3. **Verdicts:** one type; "no limit" and "nothing to check" are not a pass. Commands need a file or an explicit `--model` | golden record shows only these changes | done |
| 4. **Formulas as data** in the IR: a type of their own, with the tree of what they say | one parser for the formulas of a model, one scanner for the names in them | **done**, see below |
| 5. **Split `sysml-emit`** in three: `sysml-emit` (write), `sysml-analyze` (evaluate, check, analyze), `sysml-view` (draw) | pure moves; no circles; golden record unchanged | done |
| 6. **Networks:** units checked by rustc; `NetSim` split into parts that own their data (queues, clocks, multicast, capture, pipelines) | results byte for byte equal; at most 3% more instructions | **done**, see below |
| 7. **Examples out of the tool,** into their own program | `rsysdsl` depends on no example | done |

Steps 5 to 7 change no result. The guide for the human review comes after step 1 at the earliest, better after 5:
the trusted core gets a clear border there. Done: [HUMAN_REVIEW.md](../../HUMAN_REVIEW.md).

### Step 1, as done

- The files in `probes/` are tests (`sysml-lift/tests/same_names.rs`, `sysml-net/tests/same_names.rs`), with the
  packages in both orders.
- `sysml-lift/tests/decoys.rs` adds to nine example models a package with an empty definition of every name in
  them. Budget, trace matrix and requirement results must stay as they are. With the resolver switched off,
  all three test files fail.
- `scripts/one-name-rule.py` runs in CI and refuses code that cuts a qualified name by itself.
- Rust that the lifter writes has the right type for each part (`crate::right::Motor`); a test compiles it. An
  action had the steps of another package's action of the same name; now each has its own.
- The comparison of a model with its lifted copy goes by what names mean, not by their text.
- The golden record did not change.

### Step 2, as done

- **A model written in Rust** means what the Rust code means. `pub m: crate::right::Motor` is `Right::Motor`, also
  in a package that has its own `Motor`. Before, it was 1 kg instead of 100 kg, without a word. A macro sees only
  the text of a type, so each definition now carries its full path, and the model asks the type for it
  (`sysml_ir::rust_names`). This holds for every reference: types, bases, steps, calls, events, values of enums,
  `satisfy`, `verify`, interfaces, flows.
- The SysML has the full path only where the short name could mean something else. The golden record did not change.
- **The lifter** has one table (`sysml-lift/src/types.rs`) from a SysML name to its Rust path, and every
  reference goes through it. Steps of actions that use a shared name are converted too.
- `requires` and `excludes` of a product line compare the types, not their names.
- Tests: `sysml-dsl/tests/same_names.rs` and `same_names_everywhere.rs` (Rust to SysML), and
  `sysml-lift/tests/same_names.rs` (SysML to Rust, compiled, and back; also with nested packages).

### Step 4, as done

- Every value, guard, constraint and step in the IR is a `sysml_ir::Formula`: the text as its author wrote it, and
  the tree of what it says. The tree is made once, when something first asks for it.
- **The text stays the original, not the tree.** The plan was the other way round. But SysML has more than our tree
  can hold, and a formula that we cannot evaluate must still come out of a round trip as it went in.
  A formula in a JSON file is its text, as before, so no file format changed.
- **One parser.** The analyses and the Rust generator of the lifter use the same tree. The generator had its own
  walk over the syntax tree of the SysML parser.
- **One scanner for names** in place of six. They disagreed about texts in quotes, qualified names and letters
  outside ASCII.
- `Package::formulas()` gives every formula of a package. `unused_calc` had its own list of places, without the
  bodies of actions, and called a calculation unused that only an action uses.
- The golden record changed in the text of the `unused_calc` message only.

### Step 6, as done

- **`NetSim` is split.** It had all the state of a run side by side. Now each part has its data and its methods in
  one file: the event queue and time (`Timeline`), the clock domains (`Gptp`), `Multicast`, `Pipelines`, the
  outside world (`External`), the capture and the `Traffic` counters.
- **rustc checks the units of a network.** A time, data rate, size or frequency is a `Seconds`, `BitsPerSecond`,
  `Bytes` or `Hertz` (`sysml_core::measures`). `deadline_s = Some(ms(5.0))` compiles; a bare `5.0` or a data rate
  does not (`tests/ui/network_wrong_unit.rs`). The SysML unit comes from the type, so it is written once.
- Integers (counts, headers) and the unusual units (ppm, °C) stay plain numbers. So does what a run measures, JSON,
  the command line and the control protocol; the name says the unit there.
- Parts written without `values` still declare `unit = "s"` on an `f64` and are checked by our macros, as before.
- The golden record had only two networks run. First it got six more, from the old code. No run changed. The Rust
  that `net-import` writes did, on purpose: `mbps(100.0)` in place of `100000000.0`.

### The open points, as done

- **Safe states by machine.** `model-check` took the safe states of all goals together, so a brake could stay in
  `Off` because a goal about a lamp calls `Off` safe. `lint` already knew which machines a goal is about. That rule
  is now `sysml_ir::safety_goals`, used by both.
- **Definitions inside a part** become Rust: `part def Lamp { part def Bulb; }` gives `LampBulb` beside `Lamp`, and
  the references follow. Before, they were reported, and a field could get the type of another `Bulb`.
- **A package that does not import another** names its definitions with the path, also when no other definition has
  the name. The SysML named something that SysML could not find.
- **Types in quotes.** rustc refuses `ty = "Lamp"` on a field of the type `Motor`. A reference
  (`Vec<String>` of names) says `ty = TcamRule`, a Rust type.

### Found while trying the steps of the human review

- **A requirement that the design breaks** was in the JSON of `audit` and nowhere else: `check` printed `ok` for a
  9000 W oven on a 2300 W socket, and only where the part and the requirement used different names. Now it is
  `requirement-fails`, with the size of the miss, and fails a strict audit (owner decision of
  2026-12-25). The values of the part count, over all variants. A value that cannot be evaluated is
  `requirement-not-judged`.
- **`attribute :>> power = power`** in the SysML we wrote means the requirement's own `power`. Now it says `Oven::power`.

### Settled: formulas in quotes

- In a part with values (`#[sysml::part(values)]`) a formula is Rust: rustc checks its names and units.
- In a part without values, `expr = "a + b"` stays text for rustc, which has nothing there to compare it with.
  `rsysdsl check` refuses unknown names and mixed units in it.
