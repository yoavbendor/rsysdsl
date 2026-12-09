# `awesome-sysml` Feature Backlog (Non-Evaluation Ideas)

> **Status 2026-12-09: triage plan parked.** Steps 0, 0b, 5 and the docmem ReqIF reader are done. The rest resumes from branch `claude/awesome-sysml-plan-parked`; see `docs/plans/2026-12-08-awesome-sysml-triage/PLAN.md` § Status: parked.

> **Source:** Curated survey of [`mycr0ft/awesome-sysml`](https://github.com/mycr0ft/awesome-sysml) (2026-12-06).
> **Verification status:** All entries below summarize *claimed* README features. Verify the actual source code before adopting any design or dependency.
> **Triage (2026-12-08):** each idea has a decision (do / ask / defer / no) and the plan that follows in [`plans/2026-12-08-awesome-sysml-triage/PLAN.md`](plans/2026-12-08-awesome-sysml-triage/PLAN.md).
> **Scope:** Features that do *not* directly target model evaluation/review (evaluation features—rule codes, cross-view checks, Model Atlas, short handles—are tracked in the active evaluation plan).

---

## 1. Model Obfuscation for External Sharing & LLM Benchmarks (`rsysdsl obfuscate`)
- **Inspired by:** [`mycr0ft/sysml-obfuscate`](https://github.com/mycr0ft/sysml-obfuscate) (Python, license undeclared)
- **Idea:** Redact proprietary `.sysml` (or lifted IR) models for external review, bug reports, or cloud-LLM benchmarks while preserving exact composition, specialization, multiplicities, imports, and `connect` topology.
- **Key details:** Style-compliant placeholder renaming (`Pkg0000`, `Obj0000`, `*Port`), replacing `doc /* ... */` / `@Rationale` with synthetic text, `--seed`-deterministic numeric scrambling that preserves SI units (`--no-scramble-values` opt-out), and a local JSON mapping file for de-obfuscation.

## 2. Semantic Model Diff & Stable Interchange IDs
- **Inspired by:** [`mycr0ft/sysmlpy`](https://github.com/mycr0ft/sysmlpy) (`MIT`: `diff`, `--stable-ids`, `--reconcile-with`), [`mycr0ft/umlmeta`](https://github.com/mycr0ft/umlmeta) (`MPL-2.0`: `mdzip_diff`, `sync`)
- **Idea:** `rsysdsl diff <old.sysml> <new.sysml>` emitting element-level semantic changes (`added`, `removed`, `renamed`, `moved`, `value_changed`, `connection_changed`) in Markdown/JSON for PR reviews, plus optional deterministic UUIDv5 element IDs and rename-reconciliation sidecars for digital-thread tools.

## 3. Interchange Formats: ReqIF 1.0, Excel (`.xlsx`), and OMG DD/DI
- **Inspired by:** `mycr0ft/sysmlpy` (`reqif-import`/`reqif-export`, `xlsx`), [`mycr0ft/diagramboxes`](https://github.com/mycr0ft/diagramboxes) (`MPL-2.0`: OMG DD/DI v1.1 `to_di`/`to_di_xmi`)
- **Idea:**
  - Bidirectional **ReqIF 1.0** XML export/import for DOORS, Polarion, and Cameo requirements handoff.
  - **`.xlsx`** export for VCRM / BOM / budget tables.
  - **OMG Diagram Interchange (DD/DI)** JSON/XMI export alongside our standalone HTML viewer.

## 4. 1D/3D Tolerance Stackups, Supplier BOM & Design Structure Matrix
- **Inspired by:** [`jackhale98/Tessera`](https://github.com/jackhale98/Tessera) (`MIT`, Rust)
- **Idea:** Optional companion analysis for physical hardware models: worst-case / RSS / Cpk / Monte Carlo (`--seed`) tolerance stackups, Design Structure Matrix (`dsm`) coupling analysis, and supplier/quote BOM rollups.

## 5. Cameo / MagicDraw `.mdzip` & SysML v1 XMI Importer with Elision Ledger
- **Inspired by:** `mycr0ft/umlmeta` (`MPL-2.0`)
- **Idea:** Read Cameo `.mdzip` / XMI 2.1 projects without vendor tooling, emit `rsysdsl` skeletons anchored to OMG `ptc/2025-04-07`, and record every unmapped v1 construct as an explicit `@TBD` / elision ledger entry instead of silently dropping or guessing.

## 6. Terminal Braille Diagrams & 6-View Deterministic CI SVGs
- **Inspired by:** `mycr0ft/diagramboxes` (Unicode braille + SVG), [`ola-coding/ortho`](https://github.com/ola-coding/ortho) (`MIT`, Rust — 6 OMG architectural views: Use Case, Logical, Implementation, Physical, Deployment, Process + light/dark themes + `--watch`)
- **Idea:**
  - Lightweight terminal Unicode block/braille previews in CLI/CI logs (zero browser/JVM).
  - Deterministic multi-view SVG export for CI documentation pipelines alongside `rsysdsl view` HTML.

## 7. MCP Server & Interactive Exploration REPL
- **Inspired by:** [`daltskin/sysml-v2-lsp`](https://github.com/daltskin/sysml-v2-lsp) (`MIT`: `sysml-mcp`), [`Open-MBEE/sysmod-sysmlv2-api`](https://github.com/Open-MBEE/sysmod-sysmlv2-api) (`Apache-2.0`: 17 MCP tools), `mycr0ft/sysmlpy` (`repl`: `%eval`, `%set` what-if, `%calc`, `%sim`)
- **Idea:** Expose `rsysdsl` queries, `review`, `budget`, `refute`, `what-if`, and `sysml-sim` state stepping via a thin MCP server for coding agents, plus an interactive REPL for rapid trade-space exploration.

## 8. KerML `.kpar` Model Packaging & Library Registry
- **Inspired by:** [`sensmetry/sysand`](https://github.com/sensmetry/sysand) (`MIT OR Apache-2.0`, Rust)
- **Idea:** Package `sysml-std` and user domain libraries as OMG KerML Clause 10.3 `.kpar` archives for interoperability with non-Rust SysML v2 toolchains.

## 9. Native SysML v2 LSP & Structural Query/Patch CLI
- **Inspired by:** [`zbigniewsobiecki/sysml2`](https://github.com/zbigniewsobiecki/sysml2) (`MIT`, C: `--select 'Pkg::*'`, `--set`, `--delete`), `daltskin/sysml-v2-lsp`, `ola-coding/ortho` (`ortho lsp`), [`vpathai-git/sysmlv2-language-server`](https://github.com/vpathai-git/sysmlv2-language-server) (`LGPL-3.0`/`MIT`)
- **Idea:** Add structural `--select 'Pkg::**'` JSON-AST querying on lifted `.sysml` files and explore LSP integration for emitted `.sysml` artifacts.

---

## 10. High-Risk / High-Work SysML v2 Lifting Constructs (Deferred)
> **Source:** 10-model `mycr0ft/awesome-sysml` round-trip inventory (`tools/eval_corpus/`). Low-risk/high-impact constructs (part-nested `attribute def`/`enum def`, top-level `satisfy` & nested `requirement` usages, inline `comment`, `flow`/`bind`) are implemented directly in `sysml-ir`/`sysml-lift`/`sysml-emit`. The three higher-risk items below are intentionally deferred until needed:

1. **Inline ports on untyped part usages (`part crankshaft { port crankshaftPort; }`)**
   - **Why high-risk:** `rsysdsl`'s Rust type system requires every `#[sysml::part]` usage to have a concrete Rust `struct` type whose ports are compile-time checked fields. Supporting anonymous/untyped inline part usages with inline ports requires synthesizing per-usage anonymous `PartDef` structs in `sysml-lift` codegen and reconciling them in `sysml-emit`/`lint` without polluting user namespaces or creating duplicate-part smells.
2. **Full `analysis` / `objective` / `return` / `calc` blocks inside part usages (~15× across corpus)**
   - **Why high-risk:** SysML v2 allows arbitrary `analysis` cases, `objective` blocks, `return` parameters, and nested `calc` usages directly inside `part` usages (e.g., `turbojet_analysis`, `ams_gra`). Lifting these cleanly into strongly typed Rust requires extending `PartUsage` + `#[sysml::calc]` / analysis macros with expression-level type inference and scoping across nested part paths.
3. **Behavioral control-flow & SysML governance constructs (`decide`, `merge`, `first ... then ...` successions, `use case`, `stakeholder`, `concern`, `viewpoint` — ~10× across corpus)**
   - **Why high-risk:** Full activity control-flow graphs (`decide`/`merge`/branching successions) and OMG governance views (`use case`, `stakeholder`, `concern`, `viewpoint`) introduce new IR node families, macro surfaces, viewer layouts, and validation rules that are orthogonal to structural/requirements/state modeling and need dedicated design passes.
   - **Triage 2026-12-08 (spike, step 5): stays deferred.** Of the 56 normative statements in the T5 key, 0 need `decide`/`merge`. The 5 behaviour facts fit `state def` with guarded transitions, and the 9 governance statements fit requirement text. The 12 eval runs write 0 transitions and give no TBD saying a fact could not be expressed. Counts: `docs/plans/2026-12-08-awesome-sysml-triage/PLAN.md` § Step 5 results.

