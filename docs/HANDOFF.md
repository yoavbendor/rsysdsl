# Handoff — state of work and next steps

> **Running the modeling lifecycle on a corpus (December 2026):** see [HANDOFF_LIFECYCLE.md](HANDOFF_LIFECYCLE.md).

> **Newer state (December 2026):** documents are turned into models by the docmem modeling loop
> (`docmem/tools/modeling_agent_loop.py`: plan variants, skeleton, fill, coverage, code review). The whole
> pipeline is on one page in the docmem repository: `docs/PIPELINE.md`. Eval results live in docmem
> `docs/eval/`. The loop copy that used to be in this repository's `tools/` was removed; this file's
> sections below describe the November sprint.

Written at the end of a Claude Code session (late November 2026) for whoever continues (Antigravity or another agent). Branch: `claude/antigravity-rust-review-j6vns0`, based on `main` at `bf21107` (PR #16); **not merged, no PR opened** for this sprint.

Read in this order: this file → [`SPRINT_CONSOLIDATE_PLAN.md`](SPRINT_CONSOLIDATE_PLAN.md) (current sprint: problems, design decisions D1–D7, per-stage status notes, deferred items) → [`HAIKU_TRIAL.md`](HAIKU_TRIAL.md) (trial evidence, incl. "Trial 5") → [`trials/`](trials/) (T3 and T5 protocols, keys, gradings). Older plan: [`DEVELOPMENT_PLAN.md`](DEVELOPMENT_PLAN.md).

## 0. Trying it locally (corporate network / air-gapped)
Follow [`CORPORATE_OFFLINE_SETUP.md`](CORPORATE_OFFLINE_SETUP.md) §1–2c. Verified on this branch: a fully offline build from `./scripts/vendor-offline.sh` (74 MB vendor set) checks the whole workspace and passes the starter-model tests and the strict OMG audit. Use Rust 1.96.1 through 1.99.1 (both tested in CI; older compilers are refused by `rust-version`). The PX4 corpus pipeline needs the corpus, `pypdf` and the cppognee clone fetched on a connected machine first (§2c). Quick smoke test:
```bash
cargo install --path crates/sysml-cli --locked          # add --offline when vendored
cargo test -p starter-model
rsysdsl budget --model dishwasher --format markdown
rsysdsl refute --model power-tools-family --max-mass-kg 2.20 --format markdown
cargo test -p automotive-aeb -p px4-fmuv6x            # SW/HW lint rules on macro models
```

## Conclusions (trials T1–T5 and this sprint)
1. **The core bet holds.** Haiku-class agents author clean, auditable models from written specs (T1 → T3 friction fell from 8/17/24 calls to ~5–10 with almost no failures) and from a real 16-document corpus (T5: 3/3 clean end to end).
2. **Honesty tooling works when it is structural.** TBDs, `evidence`, mandatory units and budget roles turned "silent guess" into counted, visible debt: T3 had 0 TBD misuse and 0 numeric leakage across 107 TBDs; T5 had one leaked number — copied from our own doc template.
3. **The remaining risks are checks that can pass on wrong content**, not authoring friction: the shared `emit` binary name (T5), and `reconcile` trusting the model's own list of conflicts. Silent passes were also the main finding of the operator review that started this sprint (a 2000 W heater passing a 100 W budget). Every new check should be tested against "what if the content is wrong but well-formed?".
4. **Corpus → model is the frontier.** Coverage of a real corpus is shallow (≤ ~30% of interfaces, ≤ 7 of 29 conflicts) because entity, alias, table and conflict extraction are manual. A scan → KG producer (C6.9) is the highest-leverage next feature.
5. **Process lessons:** pre-register trial protocols and answer keys, grade from source with a separate agent, keep trial agents away from reports and earlier models, one build folder per crate/run, commit after every item (usage limits interrupted agents repeatedly).

## 1. Where things stand (this sprint: "Consolidate & Deepen", no new subcommands)

| Stage | What | Status |
| --- | --- | --- |
| C1 | Budget **roles, never names** (`#[sysml::attr(budget = ...)]`, std role attributes); `untracked`/`unresolved`; budget `status` pass/fail/incomplete; refute `not_applicable`; structural `slice` | done |
| C1-T | 12 Haiku trial-3 models as regression fixtures (`tests/fixtures/haiku_t3/`), no-silent-pass tests | done |
| C1.6 | Budget rolls up over **usages** with multiplicity (two fans = 2×) | done |
| C2 / C2.1 | IR expression evaluator (dimensions, three-valued unknowns), 0 disagreements with compiled code over 1,401 cases; `audit` reports `requirement_evaluations` | done |
| C3.0b | Owner decision: `audit --strict` fails on evaluation `error` only | done |
| C3 | Requirement↔design **binding** (`#[sysml::satisfy(..., bind(...))]`, rustc-checked); aggregate roles; design space (variations × `--range`); `refute`/`trade-study`/`what-if` on real constraints | done |
| C4 | `SysmlStdSoftware` (SW/HW on the macro path); E003/E004/W001 as IR lint rules; `SwHwSystem` internal only; automotive + PX4 examples migrated | done |
| FTTI | `ftti_ms` optional; absent ⇒ TBD, never 0 | done |
| C5 (part) | Speed claims corrected (operators ~10 ms/command; macro loop = rustc) | done |
| T5 | Real-world PX4 corpus end to end, 3 Haiku runs, graded from source | **done — see results** |
| **C6** | **Fixes from T5** (plan section "C6") | **next** |

Everything on the branch passes `cargo test --workspace`; all examples pass strict audit, lint and the TBD ratchet (`scripts/check-tbd-baselines.sh`).

## 2. T5 in one paragraph
On the pinned 16-document PX4 + Pixhawk 6X corpus (answer key: 29 inter-document conflicts, 69 facts only in PDF tables), all 3 Haiku runs produced clean, honest models (strict audit 0/0, lint clean, reconcile PASS, no invented numbers except one copied from a doc template, no contamination). Weak points: shallow coverage (≤ ~30% of interfaces, 2–7 of 29 conflicts), aliases hand-curated because no scan→KG producer exists, and **two checks that can pass on wrong content** — the `emit` binary-name race and `reconcile`'s self-referential conflict check. Full results: `HAIKU_TRIAL.md` "Trial 5".

## 3. Next steps (in order)
1. **C6.1 emit integrity** (silent-wrong): unique bin name per scaffolded crate + crate/source-hash stamp in the emitted header.
2. **C6.2 `reconcile` honesty**: conflict candidates generated from the scan, coverage-gated PASS, per-value provenance, out-of-scope marker, state-def and transition-TBD matching.
3. **C6.3–C6.8**: template defaults out of PATTERNS Pattern 10; budget `no_data`; audit summary line (open TBDs / verified count); unit-table consistency (`MHz`, `degC`, `ohm`, bytes); import mismatch error; lint info for bus channels without rate/TBD.
4. **C6.9 scan→KG producer** (docmem output → `KgExport` with automatic alias grouping, table-aware), then **T6**: re-run T5's 3 runs on the same key with one target dir per run, to measure coverage and conflict recall.
5. **Open the PR** for this sprint once C6.1–C6.2 land (or earlier for review); commit history is per item and readable.
6. Later (from the earlier handoff, still open): TBD transition trigger (T3-4), narrower `overlapping_guards` (T3-7), the advisory AI reviewer (S8, now with T3 and T5 ground truth), simulation depth.

## 4. Problems found along the way (process and environment)
- **Usage limits cut agents mid-run** (four times this sprint). Agents commit/push after every item; resume with the same agent once the limit resets. Trial runs cut off are resumed or excluded, never counted as failures.
- **Shared `CARGO_TARGET_DIR` is dangerous across crates with same-named binaries** (T5 emit race) and also served one worktree another worktree's macro build. Give each worktree/trial run its own target dir; delete them after merging (disk filled twice; `target/` reaches 25–37 GB).
- **PDF extraction:** plain pypdf drops table cells; `scripts/fetch-px4-corpus.sh` now uses layout mode. Some table rows and all image-only facts are still lost.
- **The GitHub API is not available for outside repos here;** the corpus is fetched over `raw.githubusercontent.com` at pinned SHAs. cppognee (docmem) is cloned read-only at `/home/user/yoavbendor/cppognee`; only `docmem.scan` runs offline (no LLM server).
- **Parallel agents on one branch:** one agent per working tree; others in worktrees, merged by cherry-pick. Two agents both added "PATTERNS Pattern 9" — renumbered to 10 at merge.
- **Run the CI steps, not only `cargo test --workspace`:** the bare-metal `cargo check -p embedded-flight-controller --no-default-features` step is the only `no_std` build. Macro code that is always emitted (trait impls, consts) must use `::core::` paths; `::std::` only inside `reflect`/`std`-gated code. PR #17 first failed CI on exactly this (`FTTI_MS: ::std::option::Option`).
- **Trial hygiene:** `AGENTS.md` now advertises `examples/px4_fmuv6x/` (the earlier hand-built PX4 model); future corpus trials on PX4 must keep forbidding it.

## 5. Open decisions for the project owner
1. **`custom_unit` default phase** (lifted corpora fail `--maturity detailed` until units are mapped).
2. **Strict on evidence:** should `audit --strict` fail on constrained requirements with no evidence? (Evaluation gating is decided: error only.)
3. **Aggregate vs bound budgets in `refute`** beyond mass/power/runtime: which other quantities (temperature, length, max-time) should be first-class constraints?
4. **Grading rules:** TBD on a design parameter whose source gives only a bound (T3 trip point; T5 PAB channel) — honest or misuse?
5. **S3 safety placeholders:** microwave ASIL D and FMEA ratings need a real hazard analysis.

## 6. Smaller leftovers
- Deferred notes per stage are in the plan (C1.6, C2, C3.6, C4 sections): bind paths ignore usage overrides; grid-based continuous search (not interval-sound); E003 per-task checks use definition values; no `over_bus` binding for data links; bus fault modes docs-only.
- `Quantity::kn()` / `Quantity::percent()` produce units `unit = ...` rejects.
- `cli_new_scaffold_builds_audits_and_lints_clean` is `#[ignore]`d (~40 s); CI does not run it.
- Backlog: n-ary bus connections; guards referencing requirement limits; FMI/bond-graph export; Monte Carlo.
