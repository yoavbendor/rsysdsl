# `rsysdsl` Error -> Exact Fix Lookup & SI Units Cheat Sheet

## 1. Compiler (`rustc`) & Macro Errors -> 1-Line Fix

| Error Message | Cause | Exact Fix |
| --- | --- | --- |
| `the trait bound 'PortA: PortConnectable<PortA>' is not satisfied` | Connecting two same-polarity directed ports (`out` -> `out`) | Wrap the receiving field's port type in `Conjugated<PortA>` (or mark a bidirectional port `#[sysml::port(symmetric)]`). |
| `the trait bound 'PortA: PortConnectable<Conjugated<PortB>>' is not satisfied` | Connecting incompatible port types | Ensure both ends of `#[sysml::connect]` use the same port type (one plain, one `Conjugated<...>`). |
| `unmodeled 'fn' is forbidden inside #[sysml::package]` | Raw Rust function inside a model package | Annotate pure formulas with `#[sysml::calc]`, or move execution/test runners to a separate `<system>_sim` crate or `#[cfg(test)]`. |
| `raw 'impl' block is forbidden inside #[sysml::package]` | Custom `impl` block inside a model package | Remove `impl Default` (auto-generated from `#[sysml::attr(default = ...)]`) or move logic into `#[sysml::calc]` / `#[sysml::require_constraint]` / `#[sysml::transition]`. |
| `A 'after' trigger argument must conform to ISQ::DurationValue` (strict audit) | `after = subject.x` where `x` is a `Quantity` | Make `x` a plain `f64` with `unit = "s"`, or add `ty = "ISQ::DurationValue"` to its `#[sysml::attr]`. |
| `unannotated 'struct' / 'enum' is forbidden inside #[sysml::package]` | Plain Rust type without `#[sysml::*]` | Add `#[sysml::part]`, `#[sysml::item]`, `#[sysml::port]`, `#[sysml::requirement]`, `#[sysml::state]`, etc. |
| `#[sysml::logic_rule]` goes on the package module, under `#[sysml::package]` | A logic rule or fact written on a requirement or another item | Move it to the package module: `#[sysml::package(name = "...")]` then `#[sysml::logic_rule(id = "one_mode", "mode(P, A) && mode(P, B) && A != B => false")]` then `pub mod ... {`. |
| `logic contradiction: this requirement (R1) is one of N statements that cannot all hold` | The requirements, facts and rules listed contradict each other | Real in the sources: record it (a TBD citing both passages) and comment out one statement; a wrong rule or strength: fix that. |
| `logic trade-off: these N statements cannot all hold` (warning) | A goal, option, assumption or info statement conflicts with required ones | A trade-off, not an error: note which gives way, or correct the strength if the evidence says otherwise. |
| `SysML requirement ID mismatch in #[sysml::satisfy]` | `id = "..."` does not match target `#[sysml::requirement(id = "...")]` | Copy the exact `id` string from the requirement definition. |
| `the trait bound 'X: SysmlActionCore' is not satisfied` | `#[sysml::perform(...)]` points to a non-action struct | Annotate `X` with `#[sysml::action]` or reference the right action type. |
| `the trait bound 'X: SysmlPartCore' is not satisfied` | `#[sysml::specializes(X)]` or `#[sysml::part]` field points to a non-part type | Annotate `X` with `#[sysml::part]` (cross-kind specialization is illegal). |
| `unknown field 'foo' in #[sysml::require_constraint]` | Typo in constraint expression | Use the exact Rust field name declared on that `#[sysml::requirement]` struct. |
| `cannot call unmodeled function '...' inside #[sysml::calc]` | Calling stdlib/external Rust fn in a modeled calc | Replace with arithmetic (`+`, `-`, `*`, `/`) or call another `#[sysml::calc]` function. |
| `the trait bound 'AsilD: AsilDecomposable<AsilB, AsilA>' is not satisfied` | Illegal ISO 26262-9 ASIL decomposition (rank sum < parent) | Use a legal pair from ISO 26262-9 Table 1 (e.g., `AsilD -> (AsilB, AsilB)` or `(AsilC, AsilA)`). |
| `the trait bound 'PartA: IndependentFrom<PartB>' is not satisfied` | Missing freedom-from-interference witness for `#[sysml::asil_decompose]` | Add `#[sysml::independent(PartB)]` on `PartA` (and `#[sysml::independent(PartA)]` on `PartB`). |
| `` evaluation panicked: `redefines` target item `x` does not exist on any specialized ancestor port `` | `#[sysml::out_item(redefines)]` names an item the base port does not have | Use the inherited item's SysML (camelCase) name, e.g. `redefines = "electrical"`, and make sure the port has `#[sysml::specializes(BasePort)]`. |
| `#[sysml::interface] struct must declare two 'end' port fields ...` | Concrete interface with no / one `#[sysml::end]` field | Declare exactly two `#[sysml::end]` port fields. Only an `#[sysml::interface(abstract)]` classification base may declare none. |
| `evaluation panicked: concrete #[sysml::interface] 'X' inherits no 'end' ports from its abstract base interface` | Concrete interface specializes an end-less abstract base and declares no ends itself | Add two `#[sysml::end]` port fields to `X`. |
| `the trait bound 'MyItem: Default' is not satisfied` | A `#[sysml::item]` used inside a `#[sysml::port]` lacks `Default` | Add `#[derive(Debug, Clone, Copy, Default)]` to `MyItem`. |
| `` unknown unit symbol `kgs` in #[sysml::attr(unit = ...)]; did you mean `kg` or `kg/s`? `` | Unit string is not in the closed SI table (`sysml_core::units::UNITS`) | Use the suggested symbol, or compose OMG atoms with `*`, `/`, `^`, `( )` (e.g. `"m^3/s"`, `"J/(kg*K)"`). If an exact SI equivalent exists (`2400 rpm` -> `40.0 Hz`), prefer converting to SI. Otherwise add `custom_unit = "<reason>"` (emitted via auto-generated `CustomUnitMetadata` as a counted TBD; skips dimension checks). |
| `` unit symbol `kN` (kilonewton) is not defined in the OMG SysML v2 `SI` library; ... help: use `N` instead `` | Prefixed / non-SI symbol (`kN`, `ms`, `kPa`, `rpm`, `%`, `degC`, ...) that the strict audit cannot resolve | Use the `help:` spelling and convert the value (`45.0 kN` -> `45000.0` with `unit = "N"`; `50 ms` -> `0.050` with `unit = "s"`; `%` -> replace `unit` with `dimensionless`, store a 0..1 fraction). |
| `` numeric attribute `x` declares no unit `` (help lists four options) | A `Quantity` / float / integer `#[sysml::attr]` (or item / requirement field) has no unit declaration; this used to skip dimension checks silently | Add exactly one: `unit = "<SI symbol>"`; `dimensionless` (counts, ratios, flags, dB; checked as dimension 1); `tbd_unit = "<reason>"` (the source gives no unit); `unit = "...", custom_unit = "<reason>"` (unit defined outside the SI table). Never pick a unit the source does not state. |
| `` attribute `x` declares more than one unit option (unit, dimensionless) `` | Two of `unit` / `dimensionless` / `tbd_unit` / `custom_unit` on one attribute | Keep exactly one (`custom_unit` goes together with `unit = "<symbol>"`). |
| `` `custom_unit` on attribute `x` needs a reason `` / `` ... needs the unit symbol itself `` | Bare `custom_unit` flag, or `custom_unit = "..."` without `unit` | Prefer exact SI conversion when one exists (`2400 rpm` -> `40.0` with `unit = "Hz"`). Otherwise write `#[sysml::attr(default = 2400.0, unit = "rpm", custom_unit = "supplier datasheet uses rpm")]` (auto-declared in `CustomUnitMetadata` and counted in the TBD ledger). |
| `` `tbd_unit` needs a non-empty reason `` (also `tbd_value`, `custom_unit`, `reason` in `#[sysml::tbd]`, `tbd` in `#[sysml::connect]` / `#[sysml::transition]`) | An escape hatch with an empty reason | Say what is open and where the answer will come from: `tbd_value = "spec section 4 gives no limit; ask systems"`. |
| `` attribute `x` has both `tbd_value` and `default` `` (or `value` / `expr`) | `tbd_value` means the value is not in the source, so no number may accompany it | Remove `default` (keep `tbd_value`), or remove `tbd_value` if the source states the value. |
| `` `tbd_owner` / `tbd_resolve_by` need a TBD on the same attribute `` | Owner / phase keys without `tbd_unit`, `tbd_value` or `custom_unit` | Add the TBD key, or drop the owner / phase keys. |
| `` unknown TBD phase `someday` `` | `resolve_by` / `tbd_resolve_by` not one of the four phases | Use `concept`, `preliminary`, `detailed` (default) or `release`. |
| `` #[sysml::tbd(...)] needs `reason = "..."` `` / `` unknown key `k` in #[sysml::tbd(...)] `` | Marker without a reason, or a misspelled key | `#[sysml::tbd(reason = "...", owner = "...", resolve_by = "preliminary")]` (only these three keys). |
| `` #[sysml::tbd] is not supported on #[sysml::action] `` (also calc, analysis, enum_def, connection, specification, verification) | The element kind cannot carry a TBD marker | On an action, say it on a field: `#[sysml::attr(unit = "s", tbd_value = "reason")] pub duration: Quantity<f64>`. Otherwise put the marker on the part / port / item / interface / requirement / state that is open, or use `tbd = "..."` on `#[sysml::connect]` / `#[sysml::transition]`. |
| `` error[E0609]: no field `dat` on type `Node` `` on a `#[sysml::connect(tbd = ...)]` | A TBD channel skips port-compatibility checks, not field-path checks | Fix the field path (`from = a.port_field`, `to = b.port_field`). |
| `` dimension mismatch in `<=`: `temp_k` [K] has dimension K, but `power_w` [W] has dimension kg*m^2*s^-3 (...) `` | `#[sysml::require_constraint]` / `assume_constraint` compares or adds operands of different dimensions | Compare like with like (`K` vs `K`), or convert explicitly with a ratio attribute that carries the bridging unit (e.g. `power_w / conductance_w_per_k <= temp_rise_k` with `unit = "W/K"`). Numeric literals are dimensionless wildcards. |
| `` error[E0080]: evaluation panicked: dimension mismatch in `>`: `event.cavity_temp` [K] ... `subject.max_rf_power` [W] ... `` | Same mismatch inside `#[sysml::transition(guard = ...)]` (operand units live on the `#[sysml::item]` / subject `#[sysml::part]`, so it is reported by a `const` assertion) | Fix the guard operands or their `unit = ...` on the item / part so both sides share a dimension. |
| `` mixed units in `>`: `event.inside` is in [°C], but `subject.limit` is in [K], and no factor converts one to the other `` | A guard, constraint, `#[sysml::calc]` or `#[sysml::action]` compares, adds or assigns numbers in two units that differ by more than a factor (`°C` and `K`, `dB`). `g` and `kg`, `min` and `s` are converted for you, into the unit of the left side | Declare both in one unit |
| `` a value of type `u32` is not converted to another unit `` | An action or calc mixes whole numbers in two units; the result (`30 s` in minutes) may not be a whole number | Make the attribute an `f64`, or declare both in one unit |
| `` a whole number is divided: Rust drops the rest (7 / 2 is 3), SysML does not (3.5) `` | `/` or `/=` between whole numbers in a `#[sysml::calc]` / `#[sysml::action]` | `a as f64 / b as f64`; if the rest is meant to be dropped, `(a as f64 / b as f64).floor() as u32` |
| `` a cast from `f64` to `u32` can change the number, and SysML has no casts `` | `x as u32` cuts 7.9 to 7, a cast to a smaller type wraps around | `x.floor() as u32` or `x.round() as u32`; between whole numbers use one type |
| `` the trait bound `MyEnum: Default` is not satisfied `` (on a `#[sysml::part]` / `#[sysml::product]` with an enum attribute) | An `#[sysml::enum_def]` used as an attribute type has no `Default` | `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]` and `#[default]` on one variant. |
| `no field 'p' on type 'Child'` in a `connect` after moving shared ports to an abstract base | `connect` paths are checked against Rust fields; inherited ports are not fields of the child | Re-declare the port on the child as `#[sysml::port(redefines)] pub p: PortType` (as every `sysml-std` specialization does). |
| `the trait bound 'X: PlModule' is not satisfied` (R1) | A part of a `#[sysml::product_core]` or `#[sysml::feature]` is not a module | Make `X` a `#[sysml::module]` (or a `#[sysml::module(variant_of = ..)]`) in the module library package. |
| `the trait bound 'V: Specializes<_>' is not satisfied` in `adapt(x = V)` (R2) | `V` is not a variant of the module `x` is typed by | Declare `#[sysml::module(variant_of = <x's module>)] pub struct V { .. }` and pick that. |
| `type mismatch resolving '<F as PlFeature>::Core == C'` (R3) | A product selects a product feature of another product core | Select only features with `core = <the product's core>`. |
| `evaluation panicked: product 'P' selects product feature 'F', which 'requires(...)' ...` (R4) | A required product feature is missing from `features(...)` | Add it (a variant of it also counts). To require one variant only, name the variant: `requires(FeatDrillingHeavyDuty)` is met by that variant and not by its base `FeatDrilling`. |
| `evaluation panicked: ... together with a product feature that 'F' 'excludes(...)'` (R4) | Two mutually exclusive product features in one product | Drop one of them. |
| `` `#[sysml::product_core]` does not belong in a `layer = "modules"` package `` (R6) | A layer package holds another layer's element | Move it to its own layer's package (`modules`, `core`, `features`, `products`). |
| `` no field `x` on type `MyCore` `` from a product's `adapt(x = ...)` | A product's `adapt(...)` reaches the core's usages only; `x` is a usage of a feature | Swap it in a feature variant instead: `#[sysml::feature(variant_of = FeatX, adapt(x = ModuleVariant))] pub struct FeatXHeavy {}`, and select `FeatXHeavy` in that product's `features(...)`. |
| `` error[E0204]: the trait `Copy` cannot be implemented for this type `` on a part or product with a `String` field | `String` is not `Copy`, and the scaffold derives `Copy` | Text that is fixed in the model: `pub label: &'static str` with `#[sysml::attr(default = "Flight 7")]` (keeps `Copy`; emitted as a SysML string). A closed set of values (destination, duty): an `#[sysml::enum_def]` enum, which also reads better in the matrix. |
| `no field 'x' on type '&'static Core'` in a feature's `connect` | `core.x.y` names a usage the core does not have | Use the core's Rust field name (`core.base_a.aux_in`). |

---

## 2. Open-MBEE `rsysdsl audit --stdlib --strict` Findings -> 1-Line Fix

| Audit Rule / Message | Cause | Exact Fix |
| --- | --- | --- |
| `orphan-requirement` | A `#[sysml::requirement]` has no `#[sysml::satisfy(...)]` link | Add `#[sysml::satisfy(req = MyReq, id = "REQ-...")]` to the part that realizes it. |
| `unresolved reference 'ms'` (or `'kN'`, `'%'`) | Non-base SI unit symbol not exported by `SI::*` (now rejected at compile time unless marked `custom_unit = "reason"`) | Convert to canonical OMG `SI::*` base unit (see Section 3 below), e.g. `0.050` with `unit = "s"` instead of `50.0` with `unit = "ms"`. |
| `requirement-evaluation-error` (error with `--strict`, warning without) | The IR evaluator cannot evaluate a `require constraint`: unresolved name, dimension mismatch, units that no factor converts (`°C` vs `K`; `g` vs `kg` is converted), bad calc call or parse failure. A `fail` is a `requirement-fails` warning; `unknown` is only listed in `requirement_evaluations` | Fix the constraint, or the units of the attributes (one dimension, and a factor between them); for a lifted/brownfield file, correct the referenced name. |
| `tbd-overdue` (error with `--strict --maturity <phase>`, warning without `--strict`) | A TBD whose `resolve_by` is at or before the audited maturity is still open (`release` allows none; default maturity `concept`) | Resolve it from the source (replace `tbd_value` with `default = <source value>`, `tbd_unit` with the unit, remove `#[sysml::tbd]` once the element is decided, give a TBD channel its `interface = ...`). Only if the plan changed, move its `resolve_by` later and say why in the reason. Never replace a TBD with an invented number. |
| `rsysdsl tbd --baseline ... --check` exits 1: `TBD count rose above the baseline (total: 3 -> 4, value: 1 -> 2)` | The ratchet: a model gained TBDs (total or per kind) relative to its committed `tbd-baseline.json` | Resolve the new TBD, or, if the gap is real, raise the baseline deliberately in the same commit (`rsysdsl tbd --files ... --baseline <file> --write-baseline`, repo examples: `scripts/check-tbd-baselines.sh --write`). |
| `unresolved reference 'Rationale'` | Used `#[sysml::rationale(...)]` without importing `ModelingMetadata::*` | Add `#[sysml::import("ModelingMetadata::*")]` on that package. |
| `unresolved reference 'SafetyGoal'` / `'FMEA'` / `'AsilDecomposition'` | Used ISO 26262 macros without `ISO26262Metadata` | Include `sysml_emit::iso26262_metadata_package()` in `Model::new(...)` and add `#[sysml::import("ISO26262Metadata::*")]` to the package. |
| `validateNamespaceDistinguishibility` (duplicate / indistinguishable inherited member, e.g. `electrical`) | A port (or item / interface) specializing a base (often sysml-std) re-declares a member the base already has | Mark the re-declaration as a redefinition: port items `#[sysml::out_item(redefines)]` (same name; also `in_item` / `inout_item`) or `#[sysml::out_item(redefines = "electrical")]` (new local name); attributes `#[sysml::attr(redefines = "voltage", ...)]`; part ports `#[sysml::port(redefines)]`. Or drop the field and use the inherited one. |
| `requirement-fails` (error with `--strict` when a part supplies the values; otherwise a warning) | The values that a part supplies (`bind(...)`), or the requirement's own values when no part supplies any, do not meet the `require constraint`. With variants: no variant meets it | Compare both values with the source document. Correct the one that was copied wrongly; if both are right, report the conflict. Never adjust a value to make the requirement pass. |
| `requirement-not-judged` (error with `--strict`, warning without) | A value that a part supplies (`bind(...)`) cannot be evaluated, so nobody knows whether the part meets the requirement | Correct the value: name an attribute that the part has, in a unit of the same kind. |
| `hollow-requirement` (warning, does not fail the audit) | A requirement constraint compares two attributes with the same model value: the "measured" value was copied from the limit | Do not invent a different number. Mark the measured attribute `#[sysml::attr(unit = "W", evidence)]` with **no default** and supply it from a verification case (test / sysml-sim monitor). |
| ``trace-matrix`` shows `unverified — no evidence supplied yet` | Constrained requirement whose `evidence` attributes have no value and no `VerificationReport` verdict exists. This is the honest starting state, not an error | Verify it with a `<system>_sim` monitor (`rsysdsl verify`, `trace-matrix --verify`) when a verification case exists. Never add a default to the evidence attribute to make it look measured. |
| ``trace-matrix`` shows `unverified — evidence is a model default (placeholder)` / `— no evidence attribute` | An `evidence` attribute carries a model default (a placeholder, never verification), or the constraint has no attribute marked `evidence` at all | Remove the invented default (`#[sysml::attr(unit = "W", evidence)]`, no `default`) unless it is a documented model estimate; mark measured values `evidence`. Only `VerificationReport` verdicts count as verification. |
| `root package 'Requirements' shadows the standard library package 'Requirements'` (then `unresolved reference 'Requirements::X'`) | A `#[sysml::package(name = ...)]` reuses an OMG library package name (`Requirements`, `Parts`, `Ports`, `Items`, `Actions`, `States`, ...) | Rename the package, e.g. `<System>Requirements`. |
| `unused private import` warning | Imported `SI::*`, `ISQ::*`, or `ModelingMetadata::*` in a package that doesn't reference it | Remove unused `#[sysml::import(...)]` attributes from that package. |

---

## 2b. `rsysdsl lint --strict` Findings -> Fix

| Lint code | Cause | Exact Fix |
| --- | --- | --- |
| `unclassified_interfaces` | 3+ concrete `#[sysml::interface]`s with no parent | **Keep the interfaces** and classify them. Smallest working pattern: `#[sysml::interface(abstract)] pub struct EnergyChannel {}` (no `end` fields needed), then `#[sysml::specializes(EnergyChannel)]` on each concrete interface, which keeps its own two `#[sysml::end]` ports. Reuse a sysml-std base (`InfoChannel`, `ThermalLink`, `ElectricalLink`, `DigitalBusChannel`) only when its end port types match yours. |
| `untyped_connections` | A `#[sysml::connect(...)]` without `interface = ...` in a model that declares or uses typed interfaces (typically interfaces stripped to silence `unclassified_interfaces`) | Add `interface = SomeLink` to the connect; declare the link with two `#[sysml::end]` ports (`Port` + `Conjugated<Port>`, or the same `#[sysml::port(symmetric)]` type on both ends for a bus). |
| `duplicate_part_shape` | Two concrete parts share >= 3 port/attribute names with no common ancestor | Extract an `#[sysml::part(abstract)]` base with the shared features and `#[sysml::specializes(Base)]` both (a `#[sysml::module]` takes `#[sysml::specializes(Base)]` the same way; the base stays in the modules package). Every inherited port a `connect` names must be re-declared on the child as `#[sysml::port(redefines)] pub p: PortType` (see the `no field 'p' on type 'Child'` row). |
| `inherited_std_default` (info, does not fail `--strict`) | A model definition specializing a sysml-std element inherits numeric library defaults it never redefines | For each value your source document gives, `#[sysml::attr(redefines = "mainsFrequency", default = 60.0, unit = "Hz")]`; for each one the source leaves open, `#[sysml::attr(redefines = "nominalVoltage", tbd_value = "reason", unit = "V")]` (a counted TBD, no number). Leave a default only if it is irrelevant to the model; never copy a library number into a requirement. |
| `unreachable_state` (warning) | A state no transition chain reaches from the `#[sysml::initial]` state (emitted as `entry; then <state>;`) | Add the transition your source document describes into it, or delete the state. Never invent a trigger to silence it. |
| `dead_end_state` (info, does not fail `--strict`) | A state with no transition to another state | Fine for a latched fault / final state (say so in its `///` doc); otherwise add the exit transition from the source (reset, recovery). |
| `skipped_steps` (info, does not fail `--strict`; `rsysdsl check` shows it) | An event sends the run into the middle of its ordinary course, straight or through a state of its own (`Flooded` -> `Draining`): from there it ends as if the steps in between had been done | Look up what the source says happens after the event. If it does not say, give the event a state of its own (`OverflowDraining`) with `#[sysml::tbd(reason = "...")]` on what follows. If the run does go on without these steps, say so in the machine's `///` doc. |
| `overlapping_guards` (info, does not fail `--strict`) | 2+ transitions leave one state on the same event and may be enabled together (guards not provably disjoint, or 2+ unguarded) | Make the guards mutually exclusive, or keep the order on purpose: the first declared transition wins (e.g. a fault transition before the normal one). |
| `missing_physical_unit` (info, does not fail `--strict`) on an attribute you marked `dimensionless` | Lint reads the emitted `.sysml`, where `dimensionless` leaves no trace, so a `Real` number with no unit looks unitless; only names like `...Ratio`, `...Count`, `...Factor` are taken as dimensionless | A count: make the field `i64` (`Integer` is never flagged). A real ratio: name it so (`fillRatio`, `gainFactor`). Never add a unit the source does not state. |
| `missing_doc` (info) | A part, feature, core or product has no `///` doc comment | Add one line of `///` saying what it is, from the source. |
| `summary.tbd_count` / `TBDs (info)` line | Count of TBD markers; informational, never a warning | Nothing to fix for lint; list them with `rsysdsl tbd` and gate them with `audit --maturity`. `untyped_connections` does not count TBD channels (`#[sysml::connect(tbd = ...)]`). |
| `flat_god_assembly` | A part owns > 10 leaf parts directly | Group them into domain subsystem parts (Power, Electronics, Mechanics, HMI). |
| `PL001` unused module (warning) | A module no core, feature, product or variant uses | Use it, or remove it from the module library. |
| `PL002` product feature without modules (error) / never selected (warning) | A feature must add optional modules, or be a capability: `requires(...)` the feature with the modules and state what it is (attribute, `perform`, `satisfy`); every feature belongs to some product | Add its part usages (and wiring to the core), or make it a capability; add it to a product's `features(...)` or remove it. |
| `PL003` usage name collision (error) | Two features (or a feature and the core) declare the same usage name | Rename one (a module may be used many times under different names), or `adapt` the existing usage. |
| `PL004` product-specific parts (info) | A product adds its own parts | Fine for one product (a SW capability, an approval sticker); if several products need it, make it a product feature. |
| `PL005` product edits a module in place (warning) | A product redefines the inside of a core usage | Make the change a `#[sysml::module(variant_of = ..)]` and pick it with `adapt(...)`. |
| `product-matrix` (or a parts check) shows a product with parts it does not have, inherited through `variant_of` | The "variant" is a different design, not a modified version: a variant keeps every part of its base | Drop `variant_of` and the core usage; one feature per design, each `excludes(..)` the others, each product selects one (PATTERNS Pattern 11, "different designs"). |
| `PL006` module variant changes nothing (warning) | A variant with no redefinition | Redefine what differs, or, if the module has no attribute for the difference (a processor type), add an enum attribute to it and redefine that; else use the module itself. |
| `PL007` requires / excludes / other core (error, lifted models) | Same as R3/R4, found in `.sysml` input | Fix the product's feature list. |
| `PL008` identical products (warning) | Two products with the same parts, attribute values and satisfied requirements | Merge them, or model what tells them apart: a feature, a module variant, a product-specific part, or (same hardware, other use) the product's own attributes, e.g. `destination: Destination`. |

---

## 3. Canonical OMG Standard Library Units & Scalar Types (0-Warning Safe)

Use these exact unit strings with `#[sysml::import("SI::*")]` and `Quantity<f64>`:

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

| Quantity | Unit String (`unit = "..."`) | Example |
| --- | --- | --- |
| Time | `"s"` | `#[sysml::attr(default = 0.050, unit = "s")]` |
| Length / Distance | `"m"` | `#[sysml::attr(default = 1.5, unit = "m")]` |
| Mass | `"kg"` | `#[sysml::attr(default = 42.0, unit = "kg")]` |
| Force / Thrust | `"N"` | `#[sysml::attr(default = 45000.0, unit = "N")]` |
| Velocity | `"m/s"` | `#[sysml::attr(default = 3.0, unit = "m/s")]` |
| Acceleration | `"m/s^2"` | `#[sysml::attr(default = 9.81, unit = "m/s^2")]` |
| Power | `"W"` | `#[sysml::attr(default = 250.0, unit = "W")]` |
| Voltage / Current | `"V"`, `"A"` | `#[sysml::attr(default = 28.0, unit = "V")]` |
| Temperature | `"K"` | `#[sysml::attr(default = 310.0, unit = "K")]` |
| Pressure | `"Pa"` | `#[sysml::attr(default = 101325.0, unit = "Pa")]` |
| Frequency | `"Hz"` | `#[sysml::attr(default = 100.0, unit = "Hz")]` |
| Energy / Angle | `"J"`, `"rad"` | `#[sysml::attr(default = 1000.0, unit = "J")]` |
| Volume flow / density | `"m^3/s"`, `"kg/m^3"`, `"kg/s"` | `#[sysml::attr(default = 0.002, unit = "m^3/s")]` |
| Torque / thermal | `"N*m"`, `"W/K"`, `"J/(kg*K)"`, `"°C"` | `#[sysml::attr(default = 1.5, unit = "N*m")]` |
| Ratio / fraction / dB (no unit) | `dimensionless` (not `unit = ...`) | `#[sysml::attr(default = 0.92, dimensionless)]` |
| Count (flights, cells, channels) | `dimensionless` on an `i64` field (SysML `Integer`), not `f64` | `#[sysml::attr(default = 3, dimensionless)] pub flights: i64` |
| Unit not given by the source | `tbd_unit = "reason"` | `#[sysml::attr(default = 0.8, tbd_unit = "datasheet gives no unit")]` |

Composite units are written in plain ASCII (`*`, `/`, `^<int>`, parentheses) over OMG `SI` atoms; they
emit as unquoted SysML unit expressions (e.g. `[m^3/s]`) that resolve against `SI::*` with 0 warnings.
Prefixed atoms that the OMG `SI` library *does* define are also accepted: `km`, `cm`, `mm`, `nm`, `mL`,
`L`, `g`, `kJ`, `MJ`, `kW`, `min`, `h`, `d`, `eV`.

**Rust -> SysML v2 Scalar Types** (requires `#[sysml::import("ScalarValues::*")]`):
- `f64` / `f32` / `Quantity<f64>` -> `Real`
- `i32` / `i64` / `u32` / `u64` -> `Integer`
- `bool` -> `Boolean`
- `String` / `&'static str` -> `String`
