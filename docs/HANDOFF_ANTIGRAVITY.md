# Handoff: requirements-only modeling and compile-time logic checks

State on 2026-12-15, for the next agent. Read this, then `AGENTS.md`, then
`docs/LOGIC_REQUIREMENTS.md`.

## 1. The goal of this line of work

The owner wants rsysdsl to build a model **from requirements alone** and have **rustc itself** reject
requirement sets that contradict each other. Two steps so far:

1. **Numeric requirements** (limits with units) were modeled for five public specifications and
   checked with `rsysdsl refute`: design-space search, cores, range bisection. Results are in §4.
2. **Non-numeric requirements** (relations, named values, qualified concepts) are now checked at
   compile time: `#[sysml::require_logic]`, `#[sysml::logic_rule]` and `#[sysml::logic_fact]`
   (PR yoavbendor/rsysdsl#70).

The owner's next ask is broader. Take **every** requirement (batches of 20 to 50, eventually all),
not only the numeric or contradictory ones, and build the widest, most abstract model they imply:
- parts from the nouns, states and actions from the verbs, relations between them;
- abstract like Rust traits, so a real design can later specialize and fill it in.

Contradiction checks are a by-product of that model, not its purpose.

## 2. Repository state

| item | state |
|---|---|
| branch | `claude/affectionate-ride-n98qlg` (pushed) |
| PR | https://github.com/yoavbendor/rsysdsl/pull/70, open, base `main` |
| tests | `cargo test --release --workspace`: 122 test binaries, all pass |

PR #70 contains:
- **55bcfeb**, the compile-time logic check:
  - `crates/sysml-macros/src/logic.rs`: parser, Datalog fixpoint with provenance, deletion-minimal
    clashing set, shape errors, and the package hook `package_errors`;
  - `package.rs` calls the hook, in the same pattern as `check_sources`;
  - `requirement.rs` appends `Logic: …` lines to the requirement doc;
  - `util.rs` adds the new helper attribute names, which are stripped.
- **Tests:**
  - engine unit tests in `logic.rs` (`cargo test --release -p sysml-macros --lib logic`);
  - trybuild cases in `crates/sysml-dsl/tests/logic_contradictions.rs` with `tests/ui/logic_consistent.rs`
    and `tests/ui/bad_logic_*.rs` and their `.stderr` snapshots. Regenerate a snapshot with
    `TRYBUILD=overwrite` and read it before committing.
- **955bf67 and d7ebd13** (the lifter keeps variations and unit-scoped expressions; units survive
  on attributes without values). These were pushed after #69 merged, so they reach `main` only
  through #70.

### Logic check: known limits and natural next steps

- **Scope:** rules are per package, with no shared rule library across packages yet. Horn clauses
  only (no "or", no "some"). One contradiction is reported per build.
- **Statement text:** it lives only in the requirement doc. There is no IR field, and lift does not
  turn `Logic:` lines back into `require_logic`.
- **Possible next steps:**
  - a shared rule library (for example a `library` package of `logic_rule`s that others import);
  - sugar for named values (`optics == opaque` instead of a `one_value` rule);
  - a determinism/completeness rule pattern ("each configuration has exactly one response per
    fault");
  - an IR field plus emit and lift round-trip;
  - a `rsysdsl refute --logic` that prints a witness (all derived facts) when consistent.

## 3. Haiku modeling run (finished; first review done)

**Result (10 min, 32 turns, about $0.43):**
- **Coverage:** 47 of 47 requirements modeled and linked: 10 numeric, 30 logic, 2 both, 5 linked
  only.
- **Checks I reran:**
  - all 47 `Source:` quotes match their lines;
  - `rsysdsl audit --strict` is ok (47 of 47 satisfied, 0 warnings);
  - the logic check finds no contradiction.
- **What it found by reading:** on its own it found **SRS205 vs SRS208** (the power-cycle ladder
  always misses the 1.5 min recovery) and **SRS214 vs SRS015**, the same findings as the numeric
  X-38 model in §4. It also flagged SRS109's scope against SRS254/245/284, and SRS128 against
  SRS284 (whether masking the NE keeps it in the configuration table).
- **Tool gaps it hit (backlog):**
  1. Conditions that come from outside the model (`icp_ready_missing`, a fault diagnosed) trip
     the "no statement concludes" error. It had to add 13 identity rules to get past it. Add a
     declaration for input relations, for example `#[sysml::logic_input("icp_ready_missing")]`.
  2. Counts ("at least 4 NEs", "3 of 5 FCRs") don't fit the logic language. A bridge between the
     logic and numeric checks is needed.
  3. Configurations were modeled as a variation, not as `#[sysml::state]`, and actions as logic
     terms, not `#[sysml::action]`. A broad model wants states and actions to be first-class
     targets of logic statements.
- **Also:** a `require_logic` behind `#[cfg_attr]` on a requirement is invisible to the package
  check.

The original brief:

The broad-model experiment, given to the Haiku modeling agent (`claude -p --model haiku`):

| item | value |
|---|---|
| input | 47 X-38 FTSS "shall" lines: system initialization and redundancy management (`batch.txt`, from lines 367-383 and 657-705 of the source text) |
| instructions | `PROMPT.md` |
| what it should do | an abstract model with every requirement quoted and linked; numeric checks through `require_constraint`, configurations and actions through `require_logic`; fault-down rules (one successor per configuration and fault); build, emit, strict audit; write `REPORT.md` |
| where | `/home/user/work/reqs/pure/x38/haiku/` (crate in `crate/`, output `model.sysml`, `REPORT.md`, `run.json`) |

**This folder is in the old container, not in any repository.** If that container is gone, rerun
the experiment from §5.

**Review checklist:**
1. Spot-check that every `Source:` quote matches its line.
2. Count the requirements with a satisfy link out of 47.
3. Confirm that no values were invented.
4. Confirm that logic statements reflect the text (SRS106, SRS282, SRS284, SRS254, SRS245 and
   SRS283 are the fault-down map).
5. Confirm that any contradiction it claims is real in the text.
6. Note which rsysdsl gaps it hit. Those are the feature backlog.

## 4. Exercise results so far (numeric, `rsysdsl refute`)

All five pass the same gates: every quote matches its source line, strict audit is clean, lint is
clean, and `refute --files` on the emitted SysML agrees with the in-memory model. The work folders
(`/home/user/work/reqs/{cds,tmt,r157,pure}`) are **not** in a repository, and the findings are
recorded here so they survive.

| exercise | reqs | result |
|---|---|---|
| CubeSat Design Spec 14.1 + launch-provider LSP-REQ-317.01 | 27 | LSP forbids 12U (6.2.3), propulsion (6.2.5) and pyrotechnics (6.2.7), all of which CDS allows; only 1U, 3U and 6U pass |
| TMT: SRD 2017/2021, ORD 2017, OAD 2018 | 13 | ORD throughput ≥ 0.91 allows 9% thermal background against the SRD's 7% (2021) and 5% (2017); ORD instrument mass 50 t against SRD 2021's 55 t; slew, offset, guide rate and wavelength are consistent; 91 of 171 SRD ids changed numbers between revisions |
| UN R157 (lane keeping), OJ 2021 | 7 | 24 of 28 points pass; the Annex 3 careful driver fails at 7.2, 10 and 20 km/h; ALKS reaction time is capped at 0.79 s (full braking), 0.70 s (5 m/s²) and 0.38 s (4 m/s² at 60 km/h) |
| PURE: EIRENE FRS 7 + SRS 15 | 7 | consistent; direct mode reaches 2000 m with 6 dB margin under flat-earth hand-held to hand-held propagation |
| PURE: NASA X-38 FTSS SRS/IRS 2000 | 15 | FTPP 3.1.16 (60 ms) against SRS109 + SRS096 (up to 1.06 s); recovery and incorporation (1.5 min) against SRS015 initialization (1.5 min), so start-up must stay ≤ 87 s (1 MB) or 78 s (10 MB); the SRS208 power cycle always misses SRS205; frame budget 9.4 of 20 ms |

What was learned:
- Findings sit between documents or levels. The productive variation is "the weakest value the
  lower document admits".
- Range bisection yields limits the documents never state.
- Information-system requirements give numeric checks little to work with: only 7 of PURE's 79
  documents have more than 5 numeric "shall" lines. That is what motivated the logic check and
  the broad-model ask.

## 5. How to rerun the Haiku experiment from scratch

1. The PURE dataset (Ferrari et al., RE 2017) is `requirements.zip`, uploaded by the owner. The
   X-38 document is `2000 - nasa x38`.
2. Convert it to text, keeping line numbers stable (`pdftotext -layout`, or `soffice` for .doc).
3. Put the extracted shall lines in `batch.txt`.
4. Scaffold a crate as in §3, with path dependencies on `crates/sysml-{dsl,std,emit}` and an
   `emit` binary that calls `sysml_emit::emit_cli::main`. Give it the same prompt.
5. Run it with `ANTHROPIC_API_KEY="$EVAL_ANTHROPIC_API_KEY" claude -p --model haiku --allowedTools "Bash Read Write Edit Glob Grep"`.

## 6. Rules that bit before

- **Eval-domain-term guard:** `crates/sysml-cli/tests/no_eval_domain_terms.rs` forbids terms such
  as apollo, cubesat, oresat, saturn v and u-boat under the skill, `tools/modeling_loop`,
  `tools/small_model_eval` and the crates' `src/`. Keep exercise data out of those paths (docs/ is
  not scanned).
- **API key:** use it only as `ANTHROPIC_API_KEY="$EVAL_ANTHROPIC_API_KEY"`. Don't pass
  `--dangerously-skip-permissions`; pass `--allowedTools` instead.
- **Bot protection:** UNECE, EUR-Lex and Zenodo block automated downloads. Don't get around that;
  ask the owner to upload the file.
- **Units:** OMG SI only, so no MHz (use Hz), no dBm (use `dB` and document it), no MB (use
  `dimensionless`). A part and an attribute with the same name (`speed.speed`) break the strict
  audit's name resolution.
- **Refute output:** the unsat core is deletion-minimal and names one blocker. Drop requirements
  one at a time to see the rest.
- **Disk:** the container's disk is small. Share one `CARGO_TARGET_DIR` (rsysdsl's own `target/`)
  for side crates, and build with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`.
- **Commits and PRs:** don't put model identifiers in commits or artifacts, and don't open a PR
  unless the owner asks.
