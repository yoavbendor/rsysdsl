# Review of rsysdsl and plan to harden it

Status: **phases 0 to 5 done, 2026-12-25**; each phase in section 4 says what is still open. Sections 1 and 2
describe the state before the work.
Reviewed: `main` at `85905eb`, about 90,000 lines of library code (without tests). Written to be read without knowing Rust or SysML.

## 1. The short version

The core idea works and most of the machinery is sound. The review also found real defects that the
tests, the CI and the earlier AI reviews all missed. Three matter most:

1. **The same model can mean one thing in Rust and another in the SysML it writes.** A state machine
   guard "500 g > 1 kg" is **true** in the running Rust, and the strict audit reports no problem.
2. **`main` has been failing its own CI for most of the last 20 runs** and nothing drew attention to it.
3. **The largest part, the network simulator, is invisible to agents.** README, AGENTS.md and the skills
   never mention it.

The plan fixes meaning first, then the safety net, then removes dead weight, then simplifies. Every
step has a proof that behavior was kept.

## 2. What was checked, and what was not

| Checked | How | Result |
| --- | --- | --- |
| Rust meaning against SysML meaning | small models, run and compared | 3 disagreements (F1, F2, F3) |
| Damaged SysML input to the lifter | 70,383 randomly damaged files, 50 s | **no crash**; about 0.25% (175) not stable on a second pass |
| Do the tests notice planted bugs? | 38 planted bugs, each crate's own tests | 27 noticed (F6) |
| CI history of `main` | last 20 runs and the logs of the failures | 13 failed (F4) |
| Linter on all crates | clippy | 44 remarks by default, plus 3 that stop the build in `sysml-std` |
| Unused public code | text search over the repository | 102 candidates, 34 never used at all |
| Function length | text search | 3,295 functions; 279 over 60 lines, 115 over 100, 36 over 200 |

Not checked: every line by eye, the physics of the example models, IEEE 802.1 conformance against the
standard's text, Windows and macOS, and performance on other machines. The unused-code list is a text
search, so each entry needs a check before removal. **The repository is also used downstream, and code
unused here may be used there.**

## 3. Findings

### Wrong results (fix first)

**F1. Values in different units are compared as bare numbers.**
Probe: `probes/mixed_unit_guard.rs`.

| Model says | SysML meaning | Rust does | Strict audit |
| --- | --- | --- | --- |
| guard `load > limit`, 500 g and 1 kg | false | **true: the transition fires** | **passes** |
| requirement `massA <= massB`, 500 g and 1 kg | satisfied | **not satisfied** | reports an error |

The compiler checks that both sides are masses, not that they use the same scale. The same check for
bindings already refuses different units; guards and constraints were left out. At run time,
`Quantity` also says 2 N is more than 1 kN, and adding different units is only caught in debug builds.
A search for the usual scaled units (g, km, kW, min, ms and similar) found none in the shipped example or
library sources, so they are probably unaffected. User models can be.

**F2. Whole-number division differs.** `n / 2` with `n = 3` gives 1 in Rust. The SysML library defines
integer division as returning a fraction, so the emitted text means 1.5. The audit passes.
Probe: `probes/division_and_casts.rs`.

**F3. Number conversions vanish.** In an action, `tank.level as u32` turns 7.9 into 7. The emitted
SysML says `assign tank.n := tank.level`, which is 7.9 into an integer. The audit passes.

F1 to F3 break the project's central promise: what runs is what the model says.

### The safety net has holes

**F4. CI on `main` is red and was mostly red before.** 13 of the last 20 runs failed.
- The latest: two compile-error snapshots differ on Rust 1.99.1. Pull requests only check 1.96.1, so
  this appears only after a merge.
- Before that: repeated browser-page timeouts, and in several runs also failures in the Rust tests.
- Nothing alerts anyone, and a merge does not wait for the full set.

**F5. Strict rules cover 2 of the 11 crates.** Formatting and lint gates apply to the network crates and one example.
Coverage is measured for `sysml-net` only. There are 54 "ignore this warning" marks in the source.

**F6. Some tests would not notice a bug.** Planted bugs, sampled:

| Crate | Planted bugs that could be judged | Noticed | Not noticed |
| --- | --- | --- | --- |
| `sysml-emit` (writer, audit) | 13 | 9 | 4 |
| `sysml-lift` (reader) | 11 | 9 | 2 |
| `sysml-sim` (simulation, model checker) | 14 | 9 | 5 |
| **Total** | **38** | **27 (71%)** | **11** |

All four in `sysml-emit` are in the **audit**, the part that decides pass or fail. For example, its code
that collects which requirements a part's usages satisfy can be emptied and none of that crate's tests
fails. This is a small sample using each crate's own tests. Tests elsewhere may
catch some, so it points to weak spots and is not a score.

**F7. The local control server trusts any web page.** `net-serve` listens only on this computer by
default, but it does not check which site a browser connection comes from. A hostile page open in the same
browser could try to send it commands. Found by reading the code, not by an attack. Low likelihood, easy
to close.

### Dead ends and leftovers

**F8. An abandoned second way to write models.** *(Removed on 2026-12-24.)* `SwHwSystem` (`sysml-ir/src/swhw.rs`, 772 lines, plus
about half of `ir_validate.rs`) is the old string-based builder. The docs say never to use it. Only its own
tests still do; the examples moved to the macros.

**F9. Things replaced but not removed.** *(Done on 2026-12-24; the public functions are 1,920 now, each used or listed with a reason.)*

| Leftover | Replaced by |
| --- | --- |
| `examples/network_browser`, `network_wasm.rs`, its build script; no CI job builds them | `examples/network_live` |
| `sysml-net/src/model.rs` and `apply_queue_policy` ("legacy simulator fields"); only tests and one example use them | the Rust network model in `sysml-net/src/net` |
| `sysml-net/src/builder.rs`: 691 lines that write SysML by pasting text | build the Rust model, then use the normal emitter |
| CLI options that do nothing or are deprecated: `--no-workspace`, `--min-runtime-s`, `--max-noise-db` | nothing needed |
| 34 public functions and types never used, e.g. `UartChannel`, `SwitchedEthernetLink`, `domain_mut` | nothing, or tests if they are meant for users |

**F10. The same thing written several times.** *(Merged on 2026-12-24.)* Three unit tables (`sysml-core/units.rs`,
`sysml-ir/values.rs`, `sysml-macros/util.rs`), which is part of why F1 exists. Two readers for the
capture format (`feed.rs`, `net_serve.rs`). Three copies of HTML escaping. Two copies of the
name-conversion function.

**F11. A modeled option that is not simulated.** *(Simulated since 2026-12-24.)* `forwarding = cutThrough` is accepted, then simulated as
store-and-forward with a warning. Implement it or make it an error.

**F12. Known gaps in the Rust form.** *(Closed on 2026-12-25; see phase 4.)* Units defined inside a model, connections with their own ends,
views, custom metadata and flows on abstract parts have no Rust form. Actions cannot assign a value with a
unit. The page receives traffic counts it does not draw yet, and its clock timeline shows only the main
time domain.

### Hard to read, for people and agents

**F13. Very long functions.** `expand_part_with` is 1,052 lines, `compute_blast_radius` 687,
`lift_definition` 641, `expand_state_enum` 596. `sim.rs` is 4,695 lines in one file. Nobody can review
these properly, human or AI.

**F14. The documentation describes the past.** `docs/` holds finished plans, trial results and four
handoffs. README sends readers "start there" to a handoff from November. README calls the project an MVP,
says 14 compile-fail tests (there are 69), and leaves four crates out of its table.

**F15. The simulator is undiscoverable.** 37 commands in one flat list; none of the 9 `net-*` commands
appears in README, AGENTS.md or a skill. They are documented only inside `crates/sysml-net/README.md`.

## 4. The plan

Rules for every step:

- **One purpose per pull request**, small enough to read (target: under 400 changed lines, apart from pure
  deletions and pure moves).
- **A bug fix starts with a test that fails**, and the pull request shows it failing before and passing after.
- **A cleanup changes no output.** It is checked against the golden record from phase 0, byte for byte.
- Anything removed is first listed for the owner and checked against the downstream copy.

### Phase 0: make "nothing broke" provable

| Step | Done when |
| --- | --- |
| 0.1 Fix `main`: match error snapshots on one pinned compiler, and check on the others that bad models are still refused with our message | `main` green on 1.96.1, 1.97.0 and 1.99.1 |
| 0.2 Find the cause of the page timeouts instead of raising the limit | 20 page runs in a row pass |
| 0.3 Pull requests run what `main` runs, or a merge waits for it; a red `main` opens an issue | a deliberate failure is seen before the merge |
| 0.4 **Golden record:** one script saves the emitted SysML of every example, all 16 scenario results, network run outputs, command outputs, instruction counts and WASM size | running it twice gives no difference; CI compares |

### Phase 1: one meaning in Rust and SysML

| Step | Done when |
| --- | --- |
| 1.1 Refuse mixed units in guards, constraints, calcs and actions, with a message that gives the fix | the F1 probes do not compile |
| 1.2 One unit table with conversion factors, replacing three. Then convert instead of refusing, where a factor exists | "500 g ≤ 1 kg" is satisfied in Rust, in the audit and in SysML; each old table's values are compared before it goes |
| 1.3 `Quantity` never compares or adds different units silently, in release builds too | tests in both build modes |
| 1.4 Refuse whole-number division and lossy conversions, with a message that gives the explicit form | the F2 and F3 probes do not compile |
| 1.5 **Agreement test:** generate thousands of random expressions, run each as Rust and through the separate SysML evaluator, compare | runs in CI; undoing 1.1 or 1.4 makes it fail |
| 1.6 Close the test gaps F6 found, starting with the audit; then run planted bugs on the trusted core every night | all 11 survivors are noticed or explained; the score may only rise |
| 1.7 Fix the 0.25% of damaged inputs that change on a second pass, and keep the damage test | runs in CI for one minute |

Decided while doing 1.2: Rust code **refuses** mixed units, and only the audit of SysML text and the
type `Quantity` **convert** them. A conversion that the macros insert would be hidden from the reader of
the code, and a field that is a plain `f64` has nothing at run time that tells its unit. In SysML
`500 [g] <= 1 [kg]` is true by itself, so there the evaluator converts too. Not seen: the unit of a field
two levels down (`rover.battery.charge`), because a macro cannot look up the type of `battery`.

**Changed since, by the owner's decision (section 6):** Rust code converts too. The compiler finds the factor and
refuses only what has none (`°C` with `K`, whole numbers); the SysML text keeps the formula as written. The
agreement test now mixes `kg` with `g` and `s` with `min`. It found that the evaluator took an attribute without a
unit for one with an unknown unit, so that `mass * share + 300 [g]` was added without a factor. The library's
`ThermalMass` had its temperature as a plain number; it is in `°C` now. A parameter that is a plain `f64`
followed: each call checks the formulas inside with the units of its arguments. Nothing is converted there
(the function does not know from what), so another unit than the formula needs does not compile, and the
result has its unit where it is used.

**What 1.5 and 1.7 found**, all fixed, each with a test:

- `if c { a } else { b } + 1` was written as `if c ? a else b + 1`, where `else` takes the `+ 1`.
- `--a` and `!!on` were written as such; SysML needs `-(-a)`. The vendored printer had the same fault when
  it read the right text and wrote it again, which then lost the value.
- The audit did not know `min`, `max`, `abs`, `floor`, `round`, `sqrt`: a calc that uses one had no value.
- A line that starts with `defined` without `by` made the reader run until the memory was full. An agent
  that forgets a `;` can write that line.
- Text with a `"` in an ASIL or a law was written without escaping it; quoted unit names grew a backslash with
  each reading; an element about which nothing is known was written as a lone `;`.

Undoing 1.1 or 1.4 is caught by the tests of refused models (`mixed_units_*`, `whole_number_division`,
`lossy_cast`), not by the agreement test: a mix does not compile, so there is nothing to run.

**What 1.6 found:**

- The state checker called a requirement proved ("holds across all reachable states") after a search that
  had stopped early: at a depth limit, or at the first violation of another requirement. It is now
  `Skipped`, reports say `exhaustive`, and `all_passed` is false when something was skipped.
- `perform action a { ... }` in a part lost its arguments and steps on reading, without a word.
- `satisfy requirement r1 : MaxMass;` with a name counted as a satisfy of `r1`, so the audit called `MaxMass`
  an orphan. The name is now kept beside the requirement.
- Most gates of the audit (what blocks `preliminary`, `detailed`, `release`; what a strict audit refuses) had
  no test. All were right. `audit_gates.rs` now adds one fault at a time to a model that clears them all.
- Comparisons in the state search that could never matter, and one formula written three times: removed.
- A plain list of steps could be stored in two ways in the model (`steps` or `body`) with the same text.
  **Fixed on 2026-12-25**: there is only `body`. Old JSON files are still read.

Of 825 bugs planted in the five files, 31 go unnoticed, because they change only speed or nothing at all. The
reason stands beside each. One more needed a test; writing it showed a real loss:
`do action stop ::> halt { in x = 1; }` in a transition came back as `do halt`. Fixed on 2026-12-25.
Of 158 in the software rules, 40 went unnoticed at first. The rules were right, but one test for them showed
that `-1 [ms]` was read as -1 s, and `1 [kg] + 2 [kg]` as 1. Fixed on 2026-12-25.
Of 212 in the reader of formulas, 41 went unnoticed. The test for it showed a crash on a letter such as `é`
right after an operator (`a +é`). Fixed on 2026-12-26; now none of 113 goes unnoticed.

The reader and the writer of SysML, names, and what a change reaches came last, on 2026-12-26. Every bug that
went unnoticed has a test now, or the code it was in was not needed and is gone. The tests showed these mistakes,
all fixed:

- A name with a `.` in it was two names in a path: a connection to `'3.3 V'` came back as `'3'.'3 V'`.
- `occurrence = 3` in an `@FMEA` was read as 1, because the word means something in SysML. A rating that is
  missing or not from 1 to 10 also became 1. Now it is reported.
- `attribute :>> t = (a + b) [s]` in a `satisfy` lost its parentheses.
- Some units with a path, and a `bind(..)` through a field with a name of two words, came back wrong.

`scripts/planted-bugs.py` holds the list of files. CI runs an eighth of it every
week, in two halves at the same time, not every night as planned: a night would cost more minutes than the rest of the CI together.
`tests/planted-bugs.txt` lists the bugs that no test notices and may only get shorter. Since
2026-12-26 the list has all of the trusted core (`docs/HUMAN_REVIEW.md`) but the macros other than formulas: a bug there needs a build of every
model to show.

Risk: 1.1 and 1.4 make some models that compile today stop compiling. That is intended, because those models
give wrong answers. The error must say exactly what to write.

### Phase 2: remove dead weight

| Step | Done when |
| --- | --- |
| 2.1 Remove the old builder (F8); its rule tests move to macro models first | the rules E003, E004 and W001 keep their tests |
| 2.2 Remove or merge the leftovers in F9, one pull request each | golden record unchanged, except removed commands and options |
| 2.3 `net-config` builds the Rust model and uses the emitter | the simulator gets an identical network for every point in the builder test matrix |
| 2.4 One capture reader, one HTML escape, one name conversion (F10) | golden record unchanged; both readers' tests run on the one that stays |
| 2.5 Go through the 102 unused candidates: delete, make private, or test and document | an automatic check fails on new unused public code |
| 2.6 Move finished plans, trials and handoffs out of `docs/` to a tagged archive | `docs/` holds only what is true today |

Status on 2026-12-24: all six steps are done.

- 2.2 also removed a bug: a network that maps a priority to a queue above 7 stopped the simulator with a crash.
  It is an error with the port's name now.
- 2.3 was compared over 360 configurations before the old code went. The generated text no longer repeats
  values that are defaults of the library.
- 2.4: `net-serve` checks captures as strictly as the simulator does; a damaged packet was passed over before.
- 2.5: 13 functions deleted, 3 tested, 50 made private, so that the compiler watches them.
  `scripts/unused-public.py` runs in CI; `tests/unused-public.txt` has the 6 exceptions.
- 2.6: no tag. The documents are in a commit of `main`, and [ARCHIVE.md](../../ARCHIVE.md) says what is where.
  `docs/eval/` stays: evaluation sets and scripts that can be run again.
- The two ways to store a plain list of steps are one since 2026-12-25 (see phase 1). The viewer gained from
  it: it draws the steps of every action, also assignments, `if`, loops, `send` and `accept`.

### Phase 3: make it readable

| Step | Done when |
| --- | --- |
| 3.1 Format all crates in one commit that changes nothing else | compiled tests and golden record unchanged |
| 3.2 Clear the lint remarks; turn the gates on for every crate | the CI gate covers the workspace |
| 3.3 Length limit: no new function over 60 lines. The 279 existing ones are listed, and the list may only shrink | CI fails on a new long function |
| 3.4 Split the longest functions, starting with those that decide meaning: macros, lifter, simulator setup | golden record unchanged; no more than 1% more instructions |
| 3.5 Split `sim.rs` by subject | pure moves |

**Done on 2026-12-24**, except for what the length list still holds:

- 3.3 and 3.4: from 279 functions over 60 lines to 214 (23,700 lines). The macros, the lifter, the Rust writer
  and the simulator's setup and reception are split. Still long: reports in `sysml-emit` (blast radius, safe
  states, audit, lint) and the CLI. The list may only shrink.
- On 2026-12-25 the eleven longest followed: change impact, audit, lint, budgets, comparison with the documents,
  coupled requirements, review and software rules in `sysml-analyze`; `check` and `net-sim` in the CLI. 156
  functions over 60 lines (14,700 lines) remain, none over 200. The recorded outputs did not change.
- Splitting showed five silent losses, each now fixed with a test: nested members the lifter passed over, a
  second definition with the same Rust name, what a typed parameter subsets, a calc without a result (its text
  could not be read back), and `end`, the base and attributes of a connection definition.
- The round-trip check compared about 30 kinds of fact. It now compares every field of the model.

### Phase 4: the best tool for agents and learners

| Step | Done when |
| --- | --- |
| 4.1 Group the 37 commands by job: author, check, analyze, simulate, network. Old names keep working | every command has a test and a line in the docs |
| 4.2 A network skill, plus one page each in README and AGENTS.md | a fresh Haiku agent builds, runs and debugs a small network from the docs alone |
| 4.3 README rewritten around five uses: design, develop, integrate, debug, teach. Counts are generated | a CI check fails when a number is stale |
| 4.4 One worked example from requirement to model, run, failure and fix | runs in CI |
| 4.5 Observability: every failed verdict says which element, when, and which command shows more | checked on all scenario failures |
| 4.6 Draw the traffic counts and every clock domain on the page | page check covers both |
| 4.7 Close the gaps in F11 and F12, by what users need first | round trip through Rust and back for each |
| 4.8 Check the origin of browser connections (F7) | a foreign page is refused in a test |

**Done on 2026-12-25**:

- 4.2: a Haiku agent modeled three cameras, two switches and an ECU from the docs alone, found why frames were
  lost, repaired it without touching a requirement, and wrote the SysML, a recorded run and the page. It met one
  real defect: a receiver that is not in a stream's VLAN lost every frame without a word. That is now the error
  `vlan_mismatch`. The other things it stumbled on are fixed in the skill and the messages.
- 4.3: the example on the front page is compiled and run by a test; `scripts/readme-counts.py` checks the numbers.
- 4.4: `docs/WORKED_EXAMPLE.md`. A test makes its output again and fails when the page shows something else.
- 4.7: cut-through forwarding is simulated, and an action can set a value with a unit. Every construct that our
  SysML files use now has a Rust form (`references/PATTERNS.md`, Pattern 13): `rsysdsl lift` drops nothing in any
  of them. Writing a model with one of everything found losses that no list had shown, on the way into the model or
  out of it: what the ends of a connection are connected to when they stand in its `{ .. }`, the third end, the direction,
  number and documentation of items, requirements inside parts, the values in a package-level `satisfy`. They are
  closed as well. Words that the model has no place for, such as `derived`, are now reported.
  Since then two tests try every kind of element with every detail and every word that can stand on it (some
  thousand short texts): each comes back, or is reported.

### Phase 5: performance, once meaning is settled

Measure first: compile time of a model, `rsysdsl check` time, simulator instructions per event, WASM size.
Then work on the largest cost. A control change takes 2.8 s in a debug build, so start by measuring it in a
release build. Each result is recorded, and CI fails if it gets worse.

**Done on 2026-12-25.** Release build, 4 cores:

| What a user waits for | Before | Now | Why |
| --- | --- | --- | --- |
| `net-check`, 32 cameras and 6 switches | 5.3 s | 0.10 s | the buffer bounds skip what cannot be the maximum, and look nothing up twice |
| `net-check`, 16 cameras in a ring of 4 | 2.5 s | 0.22 s | the same |
| a live change of a running network | 0.16 s | 0.01 s | the same |
| strict check of the dishwasher | 0.5 s | 0.25 s | the parser's cache dropped the prepared OMG library without a message |
| a system model after an edit, `rsysdsl check` | 1.3 s, on a busy machine | 0.7 s | the parser's cache, as above |
| a network after an edit, `net-watch --once` | not measured | 1 s | compile, check and a run of 1 s |
| `audit`, 4,000 requirements | 82 s | 0.9 s | what a reference means is in one table, not searched again for each requirement |
| `lint`, 4,000 parts one in another | 24 s | 0.8 s | the depth of a part is found once |
| `lift`, 4,000 connections in one part | 11.5 s | 0.03 s | the part is not copied for each end |

The last three are made-up models, 4,000 of one thing. No example was large enough to show it.

The simulator needs about 2,600 instructions per event. The browser module is 5,809 KiB; CI allows 5,900.
CI also fails when one of the recorded runs in `golden/instructions.json` changes by more than 3%, up or
down; two of them read a model with 500 of everything. Compile time is not guarded: it varies too much between CI machines. The first build of a new model
crate takes one to two minutes.

## 5. "We do not trust code no human reviewed"

They have a point, and this review supports it: F1 to F3 passed the tests and AI review. The honest
answer is not "the AI is good enough". It is evidence that does not rely on trusting the author:

| Doubt | Evidence to offer |
| --- | --- |
| "It says it works" | anyone can rerun every claim with one command |
| "The tests were written by the same author" | planted bugs show whether tests notice; survivors are published |
| "Both sides share the same mistake" | independent judges: the third-party SysML validator, the separate evaluator, recorded packet captures |
| "Nobody understands it" | short functions, small pull requests, each with its reason and proof |
| "Something broke and nobody saw" | a green `main`, enforced |

AI review does not replace a person taking responsibility. I recommend asking your engineers to review a
**small trusted core**, not 90,000 lines: the expression translator, the unit table, the emitter and the
audit's pass/fail rules. After phases 1 and 3 that should be roughly five thousand readable lines. If those are
right, most mistakes elsewhere show up as a failed check. Two more things would help:

- give one skeptical engineer a day to break it, and publish what they find;
- show them this list. Finding and fixing your own defects in public is more convincing than claiming none.

Until phase 1 is done, do not use its verdicts for a decision that matters without checking units by hand.

## 6. Decisions for the owner

1. ~~**Mixed units:** refuse now and convert later, or refuse for good?~~ Converted, also in compiled Rust.
2. ~~**Old builder (F8)**~~: deleted.
3. ~~**`tools/small_model_eval`**~~, an older route to a first model: archived, see [ARCHIVE.md](../../ARCHIVE.md).
4. ~~**Finished plans and trials**~~: archived, see [ARCHIVE.md](../../ARCHIVE.md).
5. **A human reviewer** for the trusted core: not known yet (asked 2026-12-25).
   The guide for them: [HUMAN_REVIEW.md](../../HUMAN_REVIEW.md).

## 7. Rerunning the probes

Each file in `probes/` is a small program. Put it in a crate that depends on `sysml-dsl`, `sysml-emit`,
`sysml-lift` and `serde_json` by path, and run it. They are kept as found, and become proper tests in phase 1.
Planted bugs: `cargo mutants -p <crate> --shard <n>/<m> --baseline skip`, with shards 7/40 (`sysml-sim`),
7/150 (`sysml-lift`) and 7/300 (`sysml-emit`).

## 8. Order

Phase 0, then phase 1, both before anything else. Phase 2 before phase 3, so that nobody tidies code that is
about to go. Phase 4 could start with 4.2, which depends on nothing. Phase 5 came last.
