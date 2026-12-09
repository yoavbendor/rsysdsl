# Triage of the `awesome-sysml` backlog, and the plan that follows

Input: [`docs/AWESOME_SYSML_BACKLOG.md`](../../AWESOME_SYSML_BACKLOG.md) (nine feature ideas plus three
deferred lifting constructs). Each idea is judged on one question: does it help us **produce better
models** (from documents, through the modeling loop), or **use our models better** (analysis,
simulation, review, handoff)?

What "better models" means here comes from the graded trials, not from taste. The T5 trial
(`docs/trials/T5_GRADING.md`, three Haiku runs on PX4 FMUv6X) found the following:
- every run passed `audit --strict` and lint;
- no run covered more than about 30% of the hardware interfaces in the key, or surfaced more than 7 of 29 conflicts;
- one run picked conflicting values silently;
- all of this was found by **hand grading**, a 356-line document comparing each run with the key.

The biggest lever is therefore anything that makes model quality *measurable automatically* and
shows the loop what it missed. Ideas that only add export formats help only if someone consumes them.

## Decisions

| # | Idea | Decision | Why |
|---|---|---|---|
| 2 | Semantic model diff | **Do (P1)** | Turns hand grading into a command: run vs run, run vs reference model, skeleton vs fill. Also reviews emitted `.sysml` in PRs, and network configs next to their KPI changes. |
| 9a | Structural query (`--select`) | **Do (P1)** | The grader's other half: "every attribute with a default and no source", "ports with no connection". It shares the element listing with the diff. |
| 4b | Design Structure Matrix | **Do (P2, small)** | Coupling analysis from connections we already have; it fits the `review` dossier and the viewer. |
| 1 | Obfuscation | **Do, narrow (P2)** | Real models renamed so a model under test cannot recall them from training (T5 §0.2 had to check contamination by hand). Also lets users share repro models. We reimplement it: the source repository declares no license. |
| 3a | ReqIF import / export | **Do (P1)** | Requirements live in Polarion (some projects in DOORS); both export ReqIF. Import gives the loop requirements with their real IDs, so each model requirement can be checked against its source item. Export sends the trace (which parts satisfy, which checks verify) back to the requirements tool. |
| 7a | MCP server | **Do, thin (P3, last)** | Wanted, but not urgent. It gives agents outside a shell (chat and desktop clients) `check`, `review`, `tbd`, `budget`, `diff`, `query`, `net-sim`, `net-query` and `net-view` as typed tools. Our own loop gains nothing, because it already calls the CLI. |
| 5 | Cameo `.mdzip` / SysML v1 XMI importer | **No** | There are no SysML v1 models to start from. |
| 8 | `.kpar` packaging | **Defer** | Cheap (a zip plus two JSON files). Do it when we need to hand `sysml-std` or `SysmlStdNet` to a non-Rust SysML v2 tool (sysand, SysIDE). |
| 10.3 | Behaviour control flow, use case / stakeholder / concern | **Measure first (P2 spike)** | Do it only if the trial keys show source facts the DSL cannot hold (operating sequences, actors, concerns). If they don't, defer. |
| 6b | Deterministic SVG export | **Defer** | The HTML viewer covers human review. Static SVG helps only docs pipelines that cannot embed HTML. |
| 3b | `.xlsx` export | **No** | `trace-matrix --format csv` already opens in any spreadsheet. |
| 3c | OMG DD/DI export | **No** | No consumer, and our layouts are computed, not authored. |
| 4a | Tolerance stackups, supplier BOM | **No** | Our models carry no tolerances or quotes, and the documents we model from rarely give them. This belongs in a separate hardware tool. |
| 6a | Terminal braille diagrams | **No** | CI logs gain little over `review --format markdown`. |
| 7b | Interactive REPL | **No** | Every command already answers in about 10 ms. The MCP server covers interactive use by agents. |
| 9b | LSP for emitted `.sysml` | **No** | Users author Rust, so rust-analyzer and rustc's messages are the editing experience. The `.sysml` is a build artifact. |
| 10.1 | Inline ports on untyped part usages | **Defer** | Matters only for lifting others' models; lifting already reaches Tier 2 on most of the corpus. |
| 10.2 | `analysis` / `calc` blocks in part usages | **Defer** | Same: lifting fidelity only. Our analyses are CLI operators (`budget`, `refute`, `trade-study`). |

This backlog ranks **below** the open findings in `docs/trials/T5_GRADING.md` §5 and in
`docs/reviews/2026-12-07-eval-work-review/REVIEW.md` (false positives in `review`, conflict
accounting in `reconcile`, value-level provenance). Their current status was not rechecked for this
plan. Step 0 rechecks them, so that the diff and query below are not built on a grader that still
gives false passes.

## Plan

### Step 0: recheck the open evaluation findings (me, half a day)
- Re-run the T5 §5 sharp edges and the REVIEW.md repros on main. Record which are fixed.
- Put any still open into this plan, ahead of step 1.
- DoD: a short table (finding, status, repro command) appended here.

### Step 1: canonical element listing + `rsysdsl diff` (P1; Haiku implements, I review)
- **Element listing:** one function over the lifted IR. It lists every element as `(qualified path, kind, type, multiplicity, value + unit, doc/source text, connections)`. The path is the identity: we need no UUIDs, since our paths are stable and the Rust source is under git.
- **`rsysdsl diff <old> <new>`** (files or built-in models) reports:
  - `added`, `removed`, `value_changed` (with units, normalised to SI);
  - `type_changed`, `multiplicity_changed`, `connection_added` / `removed`, `tbd_resolved` / `tbd_added`, `source_changed`;
  - `renamed`, only when an element's kind, type and children match exactly.
  - Output is markdown or JSON, and `--summary` gives counts per kind.
- **Recall mode (`--against <reference>`):** what fraction of the reference's parts, ports, connections, attribute values and requirements the candidate has, matched by path, then by name, then by aliases from a `kg_export.json` when given. This is the T5 grading's coverage columns as a command.
- **DoD:**
  - golden tests on pairs of example models;
  - a test that a rename with changed children is reported as a remove plus an add;
  - recall of T5 run 2's model against run 1's, compared with the hand grading's direction (run 1 broader);
  - the loop prints `diff --summary` after each fill and coverage round.

### Step 2: `rsysdsl query --select` (P1; Haiku implements)
- Uses the same element listing.
- **Selectors:** `'Pkg::**'`, `'**::*Port'`, `kind=attribute`, `has=default`, `missing=source`, `unconnected`, `tbd`. JSON output.
- The loop's coverage step and the graders use it: "attributes with a value and no `Source:`" is the T5 §5 item 3 leak as one query.
- **DoD:** tests per selector on the example models. One query reproduces run 2's `cores = 1` leak from T5.

### Step 2b: ReqIF in and out (P1; Haiku implements the reader and the writer, I review)
Polarion is the main source; DOORS (Classic through its ReqIF export, or DOORS Next) must also work. Both write ReqIF 1.x, as a `.reqif` file or as a `.reqifz` zip.

- **Read (docmem):** a `reqif` reader in `docmem/readers.py`, under the reader contract test.
  - Each SPEC-OBJECT becomes one section. The heading is the requirement's ID and title, and the body is the text (XHTML rendered to markdown) plus its attributes (type, status, ...).
  - The SPECIFICATION hierarchy becomes heading levels, and SPEC-RELATIONS become "links to" lines.
  - Passages therefore cite the requirement ID, and `docmem find` / `next-fact` work on requirements like on any document.
- **Use in the model:**
  - The loop's prompt tells the model to use the source requirement's ID as `#[sysml::requirement(id = ...)]` and to quote its text in `#[sysml::rationale]`.
  - A new `reconcile` check (or a `--reqif` input to it) lists source requirements with no model requirement. It also lists model requirement IDs that are missing from the ReqIF file, and requirements whose text differs from the source.
- **Write (rsysdsl):** `rsysdsl reqif-export` writes the model's requirements, with the same IDs, plus relations (satisfied by part, verified by scenario or verdict).
  - The file goes back into Polarion or DOORS as an update of the same items.
  - Which relation types and attribute names the import maps is set in the tool's ReqIF import configuration. Step 2b finds the minimal set that works.
- **Needs from you:**
  - one small ReqIF export from Polarion, and one from DOORS if possible;
  - a few requirements are enough, renamed if needed (step 4's obfuscation can do this once it exists);
  - the Polarion work item types and link roles you use (e.g. "verifies", "is satisfied by").
  - Without real exports the reader is built against the ReqIF 1.2 schema and public samples, and checked on your files when they arrive.
- **DoD:**
  - the reader passes the contract test, and a Polarion-style and a DOORS-style sample both render with IDs, hierarchy and relations;
  - `.reqifz` is read too;
  - a model built from a ReqIF source passes the new reconcile check;
  - `reqif-export` output validates against the ReqIF 1.2 XSD and re-reads through the docmem reader with the same IDs and text;
  - a real Polarion import of the export is done with you.

### Step 3: Design Structure Matrix (P2; Haiku implements)
- **N×N matrix** of the parts under a root, built from connections (`connect`, flows, bindings).
- **Outputs:** the matrix with clustering (a reordering that puts coupled parts together), coupling counts, and parts whose links cross subsystem boundaries.
- **Where it shows:** in the `review` dossier (markdown and JSON), and as a `view --view dsm` panel built with the same chart rules as `net-view`.
- **DoD:**
  - a golden test on `dishwasher` and `apollo11-model`;
  - the clustering keeps the existing subsystems together on `automotive_aeb`.

### Step 4: `rsysdsl obfuscate` (P2; Haiku implements, I review)
- **Placeholders by kind:** `Pkg0000`, `Part0000` and `*Port`.
- **Text:** docs and sources are replaced with synthetic text.
- **Numbers:** scrambled with a seed, keeping the unit and the order of magnitude. `--no-scramble-values` turns this off.
- **Mapping:** a local JSON mapping for de-obfuscation. It is never written next to the output by default.
- **Preserved exactly:** composition, specialization, multiplicities, imports and connection topology.
- **DoD:**
  - `diff` between the original and the obfuscated model, after mapping the names back, shows only `value_changed` and doc changes;
  - `audit --strict` and lint give the same verdict on both;
  - the same seed gives byte-identical output.
- **Use:** build a held-out benchmark set from the T3/T5 reference models for the small-model evaluation.

### Step 5: spike on behaviour and governance constructs (P2; me, one day)
- Go through the T3 and T5 keys and the Apollo and U-boat runs. Count source facts that are operating sequences (decide/merge, successions), actors, stakeholders or concerns, and that the model could not hold.
- Decide from the counts whether 10.3 becomes a feature, and write the decision into the backlog.

### Step 6: thin MCP server (P3; Haiku implements, I review)
- **What:** a stdio MCP server (`rsysdsl mcp`) exposing the read-only operators as tools: `check`, `review`, `tbd`, `budget`, `diff`, `query`, `net-sim`, `net-query`, `net-view`.
- **How:** typed inputs, JSON results, file paths limited to a root given at start.
- **Limits:** no file writes except `net-sim` / `net-view` outputs under that root.
- **DoD:** an MCP client smoke test lists the tools, then runs `check` on an example and `net-query` on a run.

### After each step
- Update `docs/AWESOME_SYSML_BACKLOG.md` with the decision and the shipped command.
- Commit, push, and run the CI pages smoke test.

## Answers (2026-12-08)

1. Requirements are mainly in Polarion, some projects in DOORS: ReqIF import and export are step 2b.
2. No SysML v1 models: the importer is declined.
3. A thin MCP server is wanted, at low priority: step 6 stays last.

Order: step 0, step 1 (diff), step 2 (query), step 2b (ReqIF), step 3 (DSM), step 4 (obfuscation), step 5 (spike), step 6 (MCP).

## Step 0 results (main 9d03bc3)

Measured on the pinned binary `/tmp/claude-0/haiku-step0/rsysdsl` (built from this code). Repro files are in `step0-repros/`. Counts: 7 fixed, 8 partly fixed, 31 open, 1 data row, 2 could not check (49 rows). Reviewed by the coordinator: the N3 clash, the seeded-defect verdicts, the attribute-def drop (`unsupported_count: 0`) and the unit messages were re-run and match; T5 #8 was reclassified (non-SI symbols are rejected by design, with a hint).

Repro paths: `R/` = `docs/reviews/2026-12-07-eval-work-review/repros/`, `S/` = `step0-repros/`.

### Table

| Source | Finding (short) | Status | Evidence (command or file:line) | Decisive output |
|---|---|---|---|---|
| T5 #1 | bin name per crate | fixed | probe `Cargo.toml` from `rsysdsl new probe_model` | `name = "emit-probe-model"` |
| T5 #1 | header stamp (crate name or source hash) | open | `/tmp/claude-0/haiku-step0/probe_model/target/probe_model.sysml` line 1 | file starts `package ProbeModelTypes {`, no stamp |
| T5 #2 | reconcile PASS and R004 matching | open | `crates/sysml-emit/src/reconcile.rs:246`, `:330` | `all_docs_lower.contains(&c.id…)`; `ok: !has_errors` |
| T5 #3 | provenance per part, token only | open | `reconcile.rs:142` | `has_citation(doc_str, …) \|\| !p.tbd.is_empty()` per part |
| T5 #4 | template literal defaults (`cores = 1`) | open | `.agents/skills/rsysdsl-modeling/references/PATTERNS.md:730-732` | `default = 1` (cores), `default = 0.69` |
| T5 #5 | budget PASS with 0 contributors | open | `budget --files probe_model.sysml` ; `budget.rs:1096` | mass `"status":"pass","contributors":0,"reasons":["no contributors"]` |
| T5 #6 | audit gate passes an unverified model | partly | `audit --files probe.sysml --stdlib --strict`; same with `--maturity release` | default rc=0 with `tbd_count: 2`, verdicts `unknown`; `release` rc=1; `AGENTS.md:122` gate has no `--maturity` |
| T5 #7 | bus rates blank, no lint says so | open | `crates/sysml-emit/src/lint.rs:20-40` (rule list) | no rule for interface without rate |
| T5 #8 | unit table (ohm, MHz, degC, bytes) | partly (by design) | `crates/sysml-core/src/units.rs` marks `ohm`, `MHz`, `degC` as known non-SI symbols (`x(...)`); `S/t5_08_units_cargo_check.txt` | each is rejected with a conversion hint (`help: use \`Hz\` instead…`), because the OMG `SI` package lacks them; the real gap is information units (`unknown unit symbol \`B\``) |
| T5 #8 | units accepted | (data) | same log | accepted: `Ω`, `K`, `mm`, `V`, `W`, `s`; rejected with a hint: `ohm`, `MHz`, `kHz`, `degC`, `mA`, `ms`, `GHz`; unknown: `B`, `bit`, `byte`, `kB`, `MB`, `MiB`, `Mbit` |
| T5 #9 | import hint names the package | open | `S/t5_09_no_import.sysml` (audit) | `unresolved reference \`DataBusPort\`` (no package named); with `SysmlStdFlows` import rc 0 (`S/t5_09_with_import.sysml`) |
| T5 #10 | docmem to KG with alias mining | partly | `tools/corpus_kg/px4_docmem_kg.py:33` | `CANONICAL_ALIASES` is a hand-seeded dict; no "also known as" or `X (Y)` mining (grep) |
| T5 #11 | R001 misses state defs, protocols, terms; no out-of-scope marker | open | `reconcile.rs:132`, `:158`, `:161`, `:187` | only part, requirement and item names are inserted |
| T5 #12 | PDF page markers as sections | open | grep of `tools/corpus_kg/px4_docmem_kg.py` (no page markers); docmem is external (`CPPOGNEE_ROOT`) | repo side has no page handling |
| T5 #13a | scaffold tests assume placeholder | open | probe `src/lib.rs:248` | `fn placeholder_requirement_is_satisfied_by_a_subsystem` |
| T5 #13b | `overlapping_guards` false positive | open | `S/t5_13b_guards_fp.sysml` via `review --files` | flags `s.a and not s.b` vs `s.b`; control `S/t5_13b_guards_control.sysml` correctly flags `s.a` vs `s.b` |
| T5 #13c | refute scope misunderstood | partly | `rsysdsl refute --help` | help now says "design space (variation usages + --range)"; agent-facing docs not checked |
| T5 #14 (extra) | AGENTS advertises `examples/px4_fmuv6x/` | open | `AGENTS.md:149` | listed under "Working reference examples" |
| T5 #14 (extra) | usage-limit interruption | could not check | trial history, not in repo | n/a |
| REVIEW bug 1 | `--ignore` hides errors | fixed | `review --files R/defect_orphan_req.sysml --ignore orphan-requirement` | verdict FAIL, rc 1, `suppressed: 0` |
| REVIEW bug 2 | `unperformed_action` false positives | fixed | `review --files R/fp_subaction.sysml`; `review --model apollo11-model` | fp_subaction PASS; apollo11 has 1 info left (ExecuteLunarAscentBurn) |
| REVIEW bug 3 | `unused_definition` false positives | fixed | `review --files R/fp_nested_port.sysml`, `R/fp_flow_item.sysml` | both PASS, 0 findings |
| REVIEW bug 4 | `unconnected_port` ignores flows | fixed | `review --files R/fp_flow_item.sysml` | no `unconnected_port` finding |
| REVIEW bug 5 | untyped port | fixed | `review --files R/untyped_port.sysml` | PASS |
| REVIEW bug 6 | `--files` locations and package | partly | `review --files R/defect_unresolved_typo.sysml` | element `…defect_unresolved_typo.sysml:8:29` (fixed); `package` still holds the directory path |
| REVIEW bug 7 | loop gate treats 3 info codes as actionable | open | `tools/modeling_loop/modeling_agent_loop.py:676-680`, `:698` | `_CROSS_VIEW_INFO_CODES` still gates |
| REVIEW bug 8a | stale `target/{crate}.sysml` | open (code) | `modeling_agent_loop.py:1067` | emit only `if not sysml_out.exists()`; mitigated because `check` rewrites the file first (`check.rs:232-233`) |
| REVIEW bug 8b | empty markdown passes | open | `modeling_agent_loop.py:1257` | `if block and rev_md:`; otherwise falls through to coverage and LLM review |
| REVIEW bug 8c | review failure crashes loop | open | `modeling_agent_loop.py:1078`, `:1089`; call site `:1254` has no `try` | `raise RuntimeError(...)` |
| REVIEW bug 8d | residual findings not logged | partly | `modeling_agent_loop.py:1102-1110` | logs counts (`actionable`), not finding text |
| REVIEW bug 8e | binary chosen by mtime | open | `modeling_agent_loop.py:683-689` | `max(existing, key=lambda p: p.stat().st_mtime)` |
| REVIEW bug 9 | seeded defects graded | open | `review --files R/defect_unconnected_ports.sysml`, `R/defect_unperformed_action.sysml` | both PASS (info only); `defect_unresolved_typo` NEEDS_FIXES, not FAIL |
| REVIEW bug 9 | `expected_codes` names and scoring | open | `tools/eval_corpus/small_model_review_bench.py:34`, `:55`, `:86`, `:115`, `:132` | `orphan_requirement`, `duplicate_parts`, `validation_error` are not rsysdsl codes; `score_response` (`:249`) never reads them |
| REVIEW bug 10 | compare ignores interface abstract/specializes | open | `crates/sysml-lift/src/compare.rs:239` | key is `{qi}({ends})` only |
| REVIEW bug 10 | `diff_imports` exempts ScalarValues/SI | open | `compare.rs:652-653` | `!imp.ends_with(" -> ScalarValues::*")` |
| REVIEW bug 10 | Tier 2 checks validity only, count printed | open | `tools/eval_corpus/roundtrip_harness.py:108-111`, `:121-130` | pass = `validate` rc; fact count is printed, not diffed |
| REVIEW bug 11 | rustfmt noise in feature commits | could not check | would need a per-commit diff audit of history | n/a |
| REVIEW rec 1 | independent ground truth (mutations) | open | `small_model_review_bench.py:250` ; `.agents/skills/rsysdsl-modeling/EVAL_SKILL.md` | `gt_verdict = gt_review["summary"]["verdict"]`; "never override" text present |
| REVIEW rec 5 | unresolved references as errors | open | `review --files R/defect_unresolved_typo.sysml` | `openmbee:warning:model_ref` warning, NEEDS_FIXES |
| REVIEW rec 8 | apollo11 gets PASS with 0 warnings | open | `review --model apollo11-model --format json` | NEEDS_FIXES, W=1 (`hollow-requirement`, CLR-R057) |
| REVIEW rec 10 | formatting-only commits | could not check | same as bug 11 | n/a |
| Addendum 1 N1 | flow, bind, nested defs dropped in Rust | partly | `lift` on `R/fp_flow_item.sysml`, `R/toplevel_attrdef.sysml` | comment `// [sysml-lift] unsupported in Rust DSL` present; `unsupported_count: 0`, `unsupported: []` |
| Addendum 1 N2 | compare misses flows and bindings | fixed (Tier 1) | `S/n2_bind_present.sysml` vs `S/n2_bind_absent.sysml`; `S/n2_flow_present.sysml` vs `S/n2_flow_absent.sysml` | bind 7 vs 6 facts; flow 11 vs 10 facts |
| Addendum 1 N3 | satisfy matched by simple name | open | `S/n3_satisfy_name_clash.sysml`; `crates/sysml-emit/src/audit.rs:398-400` | `orphan_requirements: []`, `total_requirements: 1` for two `MaxTempReq` defs (control `S/n3_control_no_satisfy.sysml` gives 1 orphan) |
| Addendum 2 | Tier 2 regression (attribute defs as items) | partly | `S/tier2_attrdef_repros_run.txt`; `S/tier2_corpus_run.txt` | 4/4 repros T2 PASS, but the re-emitted file drops `attribute def Temp`; corpus 7/10 (FAIL: drone_logical, batmobile, lawnmower) |
| Addendum 2 #1 | `unsupported_count` 0 for dropped constructs | open | `lift` stats on `R/toplevel_attrdef.sysml` | `"unsupported_count":0,"unsupported":[]` |
| Addendum 2 #2 | Tier 2 fidelity is a count, not a diff | open | `roundtrip_harness.py:121-130` | `facts=n/m` printed only |
| Addendum 2 #3 | error gate has no retry cap | open | `modeling_agent_loop.py:703-707` | `if any(… == "error"): return True, "blocking errors"` with no cap |
| Addendum 2 #4 | `reviewed_code_hash` only stored when clean | open | `modeling_agent_loop.py:1269-1270` | `if not actionable: state["reviewed_code_hash"] = cur_hash` |
| Addendum 2 #6 | connected untyped port fails Tier 2 | open | `S/untyped_connected.sysml` through the harness | `FAIL(rustc)`: `(): PortConnectable<_>` not satisfied |
| Addendum 2 #7 | corpus Tier 2 not gated in CI | open | `.github/workflows/` contains only `ci-pages.yml` | no harness job |

### Still open, ranked

Silent wrong results first:
1. Lift and Tier 2 silently drop `attribute def` and `flow` (`unsupported_count: 0` while the Rust comment says unsupported); Tier 2 still reports PASS (`R/toplevel_attrdef.sysml`, `R/fp_flow_item.sysml`).
2. Same-named requirements in another package are hidden: `S/n3_satisfy_name_clash.sysml` gives 0 orphans and `total_requirements: 1` for two defs (`audit.rs:398-400`).
3. Loop: an empty review markdown lets actionable findings through (`modeling_agent_loop.py:1257`).
4. Template defaults ship as model values: `cores = 1`, `maxUtilization = 0.69` (`PATTERNS.md:730-732`).

False passes:
5. `audit --strict` exits 0 at default maturity with 2 open TBDs and every requirement `unknown` (AGENTS gate, `AGENTS.md:122`, has no `--maturity`).
6. `budget` reports `status: pass` with 0 contributors for mass and cost (`budget.rs:1096`).
7. `reconcile` is PASS whenever there are no errors (`reconcile.rs:330`), and R004 is a substring match (`reconcile.rs:246`).
8. Seeded defects give PASS (`R/defect_unconnected_ports.sysml`, `R/defect_unperformed_action.sysml`); the benchmark ground truth is the review output (`small_model_review_bench.py:250`).
9. Tier 2 PASS means only that `validate` exits 0; `validate` does not catch the unresolved `Temp` that `audit --strict` reports.

Cost and noise:
10. The loop gate still treats 3 info codes as actionable (`modeling_agent_loop.py:676-680`). Separately, apollo11-model is NEEDS_FIXES on one `hollow-requirement` warning (CLR-R057).
11. No information units (`B`, `bit`, `byte`, ...), so memory sizes and data rates cannot be modelled. Non-SI symbols such as `MHz` and `degC` are rejected by design, with a conversion hint.
12. `overlapping_guards` false positive on mutually exclusive guards (`S/t5_13b_guards_fp.sysml`).
13. Unresolved references are warnings, not errors (`R/defect_unresolved_typo.sysml`).
14. A `DataBusPort` unresolved reference names no package (`S/t5_09_no_import.sysml`).
15. Loop robustness: a review failure raises and ends the loop (`:1078`, `:1089`); the binary is chosen by mtime (`:683-689`); the error gate has no cap (`:703-707`).
16. Corpus Tier 2 is not run in CI (`.github/workflows/` has only `ci-pages.yml`).
17. Scaffold tests assert placeholder names (probe `src/lib.rs:248`); `AGENTS.md:149` still lists `px4_fmuv6x`.

Top 5, verbatim as above: items 1, 2, 3, 4 and 5.

### Could not check

- T5 #2 silent value picks (r1 480 MHz, r3 BMM150): needs the trial runs' KG and models, which are not in the repo.
- T5 #12 page markers: the docmem scanner is external (`CPPOGNEE_ROOT`); only the repo side was read.
- T5 #14 usage-limit interruption: trial history, not in the repo.
- REVIEW bug 11 and rec 10 (rustfmt-only commits): needs a per-commit diff audit of history, which was out of the time budget.

### Method notes

- Tier 1 and Tier 2 ran with the shared harness on the repros and the 10-model corpus (`/tmp/claude-0/haiku-step0/corpus`, fetched 10/10).
- The units probe was checked with `cargo check` on a scaffolded crate, not `cargo build`. The probe emit and the Tier 2 harness used `CARGO_TARGET_DIR=/tmp/claude-0/haiku-step0/target`, which is removed after this run.
- The loop (`modeling_agent_loop.py`) was checked by reading code only. It was not run, as no LLM calls were allowed.

## Step 0b results (batches A and B, merged)

| Fix | What changed | Check |
|---|---|---|
| A1 | `audit` matches requirements by qualified name and resolves `satisfy` through scope and imports | N3 repro: 2 requirements, 1 orphan (`PkgB::MaxTempReq`); built-in orphan counts unchanged; import and usage probes satisfied |
| A2 | `lift` reports `rust_dropped` (what the Rust DSL drops); the harness prints `PASS(lossy:N)` | 4 attrdef repros: lossy 1, 1, 2, 2 |
| A3 | `budget` status `not_applicable` (no contributors, no limit); overall not PASS when all are | test + built-ins |
| A4 | `audit` JSON `verification` + stderr `audit:` line (open TBDs, requirement verdict counts) | test |
| A5 | `reconcile` status pass / incomplete / fail, `--min-entity-coverage` (default 80) | test (1 of 4 entities = incomplete) |
| B1-B6 | loop: fail closed on empty review markdown; review failure blocks twice (own counter), then logs `review_unavailable`; pinned binary (`--rsysdsl-bin`, `$RSYSDSL_BIN`); only errors and warnings gate; error rounds capped (`--max-review-error-rounds 4`); hash recorded and residual findings logged; `.sysml` always re-emitted | 25 pytest pass; sabotage per item |
| B7 | "example values: never copy" notes above 13 template blocks | Pattern 10 values stay: `crates/sysml-std/tests/patterns_c4.rs` pins them, and they demonstrate the E003 and E004 rules |
| B8 | AGENTS: gates keep plain `--strict` and point at the `audit:` summary line; px4 example marked "trial reference" | a `--maturity detailed` gate was rejected: it fails every legitimate TBD (Rule 3) and the scaffold's placeholder |

Carried into step 1: Tier 1 still says `lossless` for constructs codegen drops (the compare path works on the IR).

## Step 5 results: behaviour and governance spike (decision: defer 10.3)

**What I counted.**
- **T5 key §5:** all 56 normative statements, each sorted into one bucket.
- **The 12 no-leakage runs** (`docmem/docs/eval/2026-12-06-no-leakage/runs`; Apollo, OreSat, U-boat × 4): behaviour constructs in the final `.sysml`, and all 114 TBD reasons.
- **The T3 grading** (greenhouse, e-bike, water heater, ventilation; 12 runs).

| Bucket (T5 §5, 56 statements) | Count | IDs | Can the DSL hold it today? |
|---|---|---|---|
| Modes, timeouts, state changes | 5 | R-44, R-45, R-48, R-53, R-54 | Yes: `state def` with triggered and guarded transitions. R-44's three branches are guards on one mode state machine, and R-48 is two timed transitions. |
| Ordering of steps | 2 | R-27, R-38 | Yes: `then` successions in an `action def`, or the statement as requirement text. |
| Branching that needs `decide`/`merge`/`fork` | 0 | — | — |
| Governance: actors, process, compliance, scope | 9 | R-7, R-8, R-15, R-20, R-21, R-22, R-31, R-52, R-56 | As requirement text, yes. `stakeholder`/`concern` would add a label, not a checkable fact. |
| Structure, interfaces, values | 40 | the rest | Yes |

**The runs.**
- Across the 12 eval models: 0 transitions, 5 `state` lines (U-boat only), 10 `action` lines and 6 `then` successions (OreSat).
- None of the 114 TBD reasons says a fact could not be expressed. They are values the source gives per boat, fill-phase placeholders, and so on.
- T3: the ventilation runs model their modes (Boost, Frost, Normal) as states with TBD transitions. Those fit the existing constructs.

**Decision.** Backlog 10.3 stays deferred.
- No source fact in either key needs `decide`/`merge`. The behaviour facts that do exist (5 of 56) already fit states and transitions, and the models simply do not write them.
- The gap is in prompting and coverage, not in the IR. So the follow-ups are cheap:
  1. A PATTERNS.md entry: "mode / timeout / fallback text → `state def` with guarded transitions". Use R-48 as the shape (0.5 s → zero setpoints, 5 s → HOLD), with `tbd_value` for any number the source does not give.
  2. When a trial key marks behaviour rows (T5 R-44/45/48/53/54), grade them as a coverage column, the same way `rsysdsl diff --against` measures structure.
- Revisit 10.3 if a future key holds source branching (`if … else …` procedures, checklists with decisions) that guards cannot express.

## Status: parked (2026-12-09)

The plan is on hold while more pressing problems are solved. It resumes from branch **`claude/awesome-sysml-plan-parked`**, which holds everything below, the unmerged work included.

| Step | State | Where |
|---|---|---|
| 0, 0b | Done, merged | session branch, commits up to fb0ce39 |
| 1 `rsysdsl diff` + recall | **Unreviewed, tests never run.** About 2,300 lines from a Haiku agent that stopped on a usage limit. | `claude/awesome-sysml-plan-parked`, commit "WIP (unreviewed, untested)" |
| 2 `query --select` | Not started | — |
| 2b ReqIF reader (docmem) | Done, merged | docmem branch `claude/medium-models-failure-investigation-1ha1lw` (1f124e3) |
| 2b ReqIF export, `reconcile --reqif` (rsysdsl) | Not started. The ReqIF 1.2 XSD is patched for offline `xmllint` validation. | `docs/plans/2026-12-08-awesome-sysml-triage/reqif-schema/` on the parked branch |
| 3 DSM, 4 obfuscate, 6 MCP | Not started | — |
| 5 behaviour spike | Done: 10.3 stays deferred | this file, § Step 5 results |

**Resuming:**
1. Check out the parked branch.
2. Run step 1's DoD: `cargo test -p sysml-emit -p sysml-cli`, clippy, and the two report commands.
3. Review step 1 in three pieces: the element listing, the diff, then recall + CLI. Commit each separately.
4. Continue with 2b (export, `reconcile --reqif`), then 2, 3, 4 and 6.

**Rules for agent work:**
- One bounded piece per agent, ending in a commit.
- Keep working while agents run, and schedule a fallback wake-up.
- If an agent stops on a usage limit, take its piece over rather than wait.

**Open inputs:** real Polarion and DOORS `.reqif` sample exports. The reader is tested only on hand-written fixtures.
