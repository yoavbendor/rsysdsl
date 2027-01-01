# Fixes for common messages

`rsysdsl check` prints a `fix:` line under each problem; follow that first. The long list is
`references/ERRORS.md`. `rsysdsl explain <code>` says what a code means.

| Error | 1-Line Fix |
| --- | --- |
| `expected &Conjugated<P>, found &P` | Receiving port field must be `Conjugated<P>`, or swap `from`/`to`. |
| `must declare one of: unit = ...` | Add `unit = "W"` (or `dimensionless` / `tbd_unit = "..."`). |
| `dimension mismatch in <=` | Both sides of `<=` / `+` / `-` must have identical SI dimensions. |
| `orphan-requirement` | Add `#[sysml::satisfy(req = MyReq, id = "REQ-...", bind(...))]` on a realizing `#[sysml::part]`. |
| `requirement-not-satisfied` | The design says `not satisfy`: change it, or agree on another requirement. |
| `uncoupled-requirement` / `paper_satisfy` | Bare `satisfy` = blast radius 0 (NOT ready for `preliminary`). Add `bind(req_attr = self.path)` or, for a sum over all parts, `bind(req_attr = budget(power))` (also `mass`, `waste_heat`, `cost`); a formula such as `a + b` is refused or a `#[sysml::verification]` + `#[sysml::verify(req = ...)]`. |
| `prose-only-requirement` | Add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic("...")]`, refine with child requirements, or mark `#[sysml::tbd(reason = "...")]`. |
| `missing-safe-state` | Add a state matching `@SafetyGoal.safe_state` to the satisfying part/assembly's `#[sysml::state]` enum. When using `#[sysml::safety_goal]`, include `sysml_emit::iso26262_metadata_package()` in `build_model()` and `#[sysml::import("ISO26262Metadata::*")]`. |
| `unclassified_interfaces` (lint) | Add `#[sysml::interface(abstract)] pub struct BaseChannel {}` and `#[sysml::specializes(BaseChannel)]`. |
| `duplicate_part_shape` (lint) | Extract shared fields into `#[sysml::part(abstract)]` + `#[sysml::specializes(Base)]` (modules too); re-declare each inherited port a `connect` uses as `#[sysml::port(redefines)]`. |
| `renamed_inherited_attribute` / `repeated_sibling_attribute` (lint) | Declare the attribute once on the parent; on each child use `#[sysml::attr(redefines = "camelName", default = ..., unit = "...")]` (`structure.md`). |
| `repeated_sibling_part` (lint) | A part every variant has goes once on the abstract base (`#[sysml::part] pub controller: Controller`); delete the copies. A variant with a different count uses `#[sysml::part(redefines = "inletValve", mult = "4")] pub inlet_valve: [InletValve; 4]`, and the base states the range (`mult = "2..4"`). |
| `count_attribute_instead_of_multiplicity` (lint) | Delete the count attribute; put `mult = "<n>"` on the part usage and make the field `[Part; n]`. |
| `attribute ... states a value but has no source` | Add the `/// Source: ...` line above it, or turn the value into `tbd_value = "reason"`. |
| `requirement ... has no source` | Add `#[sysml::rationale("Source: <Doc> › <Section> (line N): <shall sentence>")]`. |
| SW/HW modeling? | Specialize `SwPartition` / `SwTask` / `ComputeNode` / `BusChannel` from `SysmlStdSoftware` (`#[sysml::*]` macros only). |
| `PL0xx` (lint) / `PlModule` / `PlFeature` (rustc) | Product-line layering: see `product-lines.md` and `references/ERRORS.md`. |
| PTP / TSN / packet sim? | Model declaratively with `SysmlStdTiming` (`examples/ptp_switch`); put `sysml_sim::des` (gPTP/QoS) & `sysml_sim::bfs` (BMCA) runners in a separate `<name>_sim` crate (`examples/ptp_switch_sim`). |
