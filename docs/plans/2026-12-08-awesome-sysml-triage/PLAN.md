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
