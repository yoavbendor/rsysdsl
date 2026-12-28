# Checklists for the phases of a system model

## Phase 0: One Product or a Product Line?
- [ ] Do the sources describe **two or more products** (models, editions, versions, missions, configurations) built from shared parts? Then it is a **product line**: never one model with every product mixed in, never one copy of the model per product. A single product (or several products that share nothing): go to Phase 1.
- [ ] Product line: before writing Rust, follow PATTERNS Pattern 11 **Deriving the layers from the sources**:
  1. list the products by the names the sources give them;
  2. write the **product x component table** (`PRODUCT_TABLE.md` in the crate: has / lacks / unstated / a count / the type that differs, each cell with its source);
  3. place every row with the placement rules (core, feature, module variant, core count + extra feature, product attribute);
  4. scaffold with `rsysdsl new <name> --product-line` and write the four layer files;
  5. check: `rsysdsl product-matrix --files <out>.sysml --format markdown` must reproduce your table cell by cell, and `rsysdsl lint` must report no `PL0xx`.
- [ ] Phases 1-4 then apply per layer: modules carry the module values and ports, products carry only their own values.

## Phase 1: Visio Diagram -> Compiling Architecture Draft
- [ ] **Out-of-source only:** Scaffold a standalone user crate with `rsysdsl new <name>` (defaults to `~/my_sys/<name>`, or pass `--dir <path-outside-rsysdsl>`). **NEVER** create user models inside `rsysdsl/examples/`.
- [ ] Every Visio box is a `#[sysml::part] struct`.
- [ ] Every Visio arrow has a `#[sysml::item]` payload, `#[sysml::port]` (`out_item`/`in_item` or `symmetric`), and `#[sysml::interface]`.
- [ ] One top-level assembly `#[sysml::part]` composes all boxes as `#[sysml::part]` fields and wires every arrow with `#[sysml::connect(...)]`.
- [ ] Only import `ScalarValues::*` / `SI::*` / `ISQ::*` / `ModelingMetadata::*` in packages that use them.
- [ ] Passes `rsysdsl check` (writes `target/<snake>.sysml`, audits and lints it) and `cargo test` (TBDs are expected in the skeleton).

## Phase 2: Spec Corpus -> Requirements & Provenance
- [ ] **Model ALL source requirements** (never skip requirements or leave a part-only model with 0 requirements). Each requirement has a stable, unique `id = "REQ-..."`, concise `///` doc, and `#[sysml::rationale("Source: <doc> §<sec>")]`.
- [ ] Every leaf requirement is testable: quantitative limits use `#[sysml::require_constraint(...)]` over `Quantity<f64>` fields (with measured values marked `evidence` and no default); non-numeric rules use `#[sysml::require_logic("...")]`; genuine source gaps use `#[sysml::tbd(...)]`. Prose-only leaf requirements fail `preliminary` readiness.
- [ ] **Wire every requirement to the implementation — bare `satisfy` is NOT implementation-ready:** attach `#[sysml::satisfy(req = ..., id = "...", bind(...))]` to design attributes / `budget(role)` totals, and/or add `#[sysml::verification]` + `#[sysml::verify(req = ...)]` (linked to `Monitor::verified_by::<V, R>` in `*_sim`). If `rsysdsl blast-radius --files <out.sysml> --req <ID> --strict` reports `design_coupled: false`, the implementation model is incomplete.
- [ ] `rsysdsl audit --files <out.sysml> --stdlib --strict` reports `orphan_requirements: []`; check the `readiness:` line (`achieved_phase` and `blockers_for_next_phase`) and target `--maturity preliminary` (PDR: 0 uncoupled/prose-only reqs), `--maturity detailed` (CDR: 0 tautological/hollow reqs, all `@SafetyGoal` `safe_state`s modeled), and `--maturity release` (0 TBDs + 100% passing verification verdicts).
- [ ] `rsysdsl trace-matrix --files <out.sysml> --format markdown` generated and reviewed.
- [ ] Every gap in the source is a TBD with a reason (`tbd_value` / `tbd_unit` / `#[sysml::tbd]` / `connect(tbd = ...)`, PATTERNS Pattern 8), never an invented number or unit; `rsysdsl tbd --files <out.sysml> --format markdown` reviewed.

## Phase 3: Behavior, Modes & Parametric Budgets
- [ ] Functions modeled as `#[sysml::action]` and allocated via `#[sysml::perform(...)]`.
- [ ] Operating modes / fault transitions modeled as `#[sysml::state(subject = ...)] pub enum`, exhibited by their part (`#[sysml::exhibit(name = "mode", state = ...)]`).
- [ ] **A second pass for what the system does**, once the first model is complete: the questions of [`lifecycle/BEHAVIOUR.md`](../lifecycle/BEHAVIOUR.md) for each part, sensor and fault. No open `skipped_steps` line in `rsysdsl lint`.
- [ ] **When the model is to be simulated, a third pass that makes it run**: [`lifecycle/RUN.md`](../lifecycle/RUN.md) (actions on the states, a test that runs the whole cycle and each fault, the run read beside the sources).
- [ ] Budgets / engineering formulas modeled as `#[sysml::calc] pub fn`.
- [ ] Unit tests execute `evaluate()`, `dispatch_with()` (`Ignored` for unmatched events) / `step_with()` (`Err` for them), and `#[sysml::calc]` directly.

## Phase 4: ISO 26262 Safety & Simulation (When Applicable)
- [ ] Top-level safety goals annotated with `#[sysml::safety_goal(asil = ..., safe_state = "...", ftti_ms = ...)]`.
- [ ] Failure modes documented via `#[sysml::fmea(...)]` (ratings `1..=10`).
- [ ] Dual-channel decompositions verified at compile time with `#[sysml::independent(...)]` + `#[sysml::asil_decompose(...)]`.
- [ ] `iso26262_metadata_package()` included in `Model::new(...)` so `@SafetyGoal`/`@FMEA`/`@AsilDecomposition` validate with 0 warnings.
