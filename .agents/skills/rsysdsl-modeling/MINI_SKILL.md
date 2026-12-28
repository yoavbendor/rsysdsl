# `rsysdsl` Compact Authoring Guide (Small-Model Fast Path)

Use this compact guide instead of the full manual when authoring a new model with a fast/small LLM. Follow **one canonical style** (`#[sysml::*]` macros + `sysml-std`), **one step at a time**, and run `rsysdsl check` after every edit.

---

## 5 Non-Negotiable Rules

1. **Out-of-source only:** Run `rsysdsl new <name>` (scaffolds `~/my_sys/<name>`). Never write user models inside `rsysdsl/examples/`.
2. **Rust only:** Edit `src/lib.rs`, or the package files of a `rsysdsl new --split` crate (`src/types.rs`, `src/requirements.rs`, `src/subsystems.rs`, `src/context.rs`). Never hand-edit `.sysml`.
3. **No raw Rust in `#[sysml::package]`:** No raw `fn`, `impl`, `static`, `trait`, or unannotated `struct`/`enum`. Pure formulas use `#[sysml::calc] pub fn`.
4. **Never invent numbers or units:**
   - Every numeric `#[sysml::attr]` MUST declare one of: `unit = "<SI>"`, `dimensionless`, `tbd_unit = "reason"`, or `custom_unit = "reason"` (with `unit = "..."`).
   - Missing spec value? Use `tbd_value = "reason"` (NO `default = ...`).
   - Allowed base SI units: `s`, `m`, `kg`, `N`, `W`, `V`, `A`, `K`, `Hz`, `Pa`, `J`, and ASCII composites (`m/s`, `N*m`, `J/(kg*K)`). Convert non-SI source values at compile time with `sysml_dsl::prelude` constants (e.g. `default = 37.0 * WH, unit = "J"`, `default = 6.0 * BAR, unit = "Pa"`, `default = 7.5 * KW, unit = "W"`, `MM`/`CM`/`KM`/`IN`/`FT`/`NM`/`KNOT`/`KM_H`/`TONNE`/`LB`/`KN`/`LBF`/`KW`/`MW`/`PS`/`BHP`/`HP`/`WH`/`KWH`/`BAR`/`PSI`/`ATM`/`MS`/`MIN`/`HOUR`/`DAY`/`DEG`/`KHZ`/`MHZ`/`GHZ`).
   - Counts of identical parts are a multiplicity, never a `*_count` attribute: `#[sysml::part] pub impeller: [Impeller; 5]` (exact count is inferred from `[T; N]`; add `mult = "2..5"` only for ranges).
   - Every stated value carries `/// Source: <Doc> › <Section> (line N): "<quote>"` (the quote holds no `"`: for a line with quotes in it, such as a CSV row, quote a fragment between them; a compile error in `--split` crates when missing; a `#[sysml::requirement]` with `#[sysml::rationale("Source: ...")]` already covers its limit attributes).
5. **Verify every step:** Run `rsysdsl check <dir>` — read each `fix:` line and repair before adding more code. Leave the line `sysml_checks!(build_model);` at the end of `lib.rs`: it is all the checking code a model needs.

---

## Single Canonical Template (4 Layers)

Edit `src/lib.rs` (or the 4 split files) in order **STEP 1 → STEP 2 → STEP 3 → STEP 4**, running `rsysdsl check` after each step (`Debug`/`Clone`/`Default` and standard SysML imports `ScalarValues::*`, `SI::*`, `ModelingMetadata::*` are injected automatically):

```rust
use sysml_dsl::prelude::*;

// STEP 1: Payloads, Ports, Interfaces (marker items may be unit structs: `pub struct Signal;`)
#[sysml::package(name = "DemoTypes")]
pub mod types {
    use super::*;

    #[sysml::item]
    pub struct PowerFlow {
        #[sysml::attr(default = 100.0, unit = "W")]
        pub power: Quantity<f64>,
    }

    #[sysml::port]
    pub struct PowerPort {
        #[sysml::out_item]
        pub flow: PowerFlow,
    }

    // With 3+ interfaces, add: #[sysml::interface(abstract)] pub struct DemoChannel {}
    // and #[sysml::specializes(DemoChannel)] on each concrete interface.
    #[sysml::interface]
    pub struct PowerLink {
        #[sysml::end] pub src: PowerPort,
        #[sysml::end] pub dst: Conjugated<PowerPort>,
    }
}

// STEP 2: Requirements (limit = default or tbd_value; measured = evidence, NO default)
#[sysml::package(name = "DemoRequirements")]
// Logic rules and facts go here, on the package module (not on a requirement); they check its require_logic statements:
#[sysml::logic_rule(id = "one_mode", "mode(P, A) && mode(P, B) && A != B => false")]
pub mod requirements {
    use super::*;

    #[sysml::requirement(id = "REQ-001")]
    #[sysml::rationale("Source: Spec §2.1")]
    #[sysml::require_constraint(actual_power <= max_power)]
    pub struct PowerBudgetReq {
        #[sysml::attr(default = 500.0, unit = "W")]
        pub max_power: Quantity<f64>,
        #[sysml::attr(unit = "W", evidence)]
        pub actual_power: Quantity<f64>,
    }

    // Non-numeric relational requirement: #[sysml::require_logic("feeds(supply, load)")]
    // Not binding? #[sysml::requirement(id = "REQ-002", strength = "goal", strength_evidence = "Priority: Medium")]
    // (required | goal | option | assumption | info). A requirement about a part not modeled yet: add the part as an
    // abstract #[sysml::part] + #[sysml::tbd(...)] stub and satisfy the requirement on it; fill it in later.
    // Verification case (links test -> req):
    #[sysml::verification]
    #[sysml::verify(req = PowerBudgetReq, id = "REQ-001")]
    pub struct VerifyPowerBudget {}
}

// STEP 3: Subsystems (realizing part carries #[sysml::satisfy(..., bind(...))])
#[sysml::package(name = "DemoSubsystems")]
#[sysml::import("DemoTypes::*")]
pub mod subsystems {
    use super::requirements::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::satisfy(req = PowerBudgetReq, id = "REQ-001", bind(actual_power = self.rated_power))]
    pub struct Supply {
        #[sysml::attr(default = 24.0, unit = "V")]
        pub voltage: Quantity<f64>,
        #[sysml::attr(default = 100.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port]
        pub out: PowerPort,
    }

    #[sysml::part]
    pub struct Load {
        #[sysml::port]
        pub input: Conjugated<PowerPort>,
    }
}

// STEP 4: Single Top-Level Context (wires subsystems with #[sysml::connect])
#[sysml::package(name = "DemoContext")]
#[sysml::import("DemoTypes::*")]
#[sysml::import("DemoSubsystems::*")]
pub mod context {
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::connect(interface = PowerLink, name = "pwr", from = supply.out, to = load.input)]
    pub struct DemoSystem {
        #[sysml::part] pub supply: Supply,
        #[sysml::part] pub load: Load,
    }
}
```

---

**Behaviour details that are easy to miss:**
- An action's inputs and outputs are fields marked `#[sysml::in_param]` / `#[sysml::out_param]`, typed by an item
  (PATTERNS Pattern 3); an output no action takes is a loose end to look up.
- Something open about an action goes on a field of it: `#[sysml::attr(unit = "s", tbd_value = "reason")] pub duration:
  Quantity<f64>`. `#[sysml::tbd]` is refused on an action.
- A part shows its state machine with `#[sysml::exhibit(name = "mode", state = PumpMode)]` on the part;
  `subject = Pump` on the enum only lets its guards read the part.
- No state is called `Done` or `Start`: SysML gives every state machine these. Use `Finished`, `Starting`.
- **When the first model is complete, go over it once more for what the system does**: for each part an action, for
  each sensor and fault the reaction and what follows it ([`lifecycle/BEHAVIOUR.md`](lifecycle/BEHAVIOUR.md)).
  When it is to be simulated, once more to make it run ([`lifecycle/RUN.md`](lifecycle/RUN.md)).
- An enum variant the sources name in a way Rust cannot (`802.11b`) takes `#[sysml::name("802.11b")]`; an attribute
  set to it refers to it by that name, and the truth check reads it there.

## Reuse `sysml-std` & Hierarchies (Before Reinventing Parts)

Add `use sysml_std::prelude::*;` (Rust) + the matching `#[sysml::import("SysmlStd...::*")]` (SysML) and specialize instead of copy-pasting:

| Domain | `sysml-std` Package | Common Base Parts |
| --- | --- | --- |
| Power | `SysmlStdPower::*` | `PowerSource`, `BatteryPack`, `PowerConverter` |
| Mechanics | `SysmlStdMechanics::*` | `ElectricMotor`, `ThermalEnclosure` |
| Electronics | `SysmlStdElectronics::*` | `Microcontroller`, `SensorBase` |
| HMI / SW | `SysmlStdHmi::*`, `SysmlStdSoftware::*` | `HmiPanel`, `ComputeNode`, `SwPartition`, `SwTask`, `BusChannel` |
| Timing / TSN | `SysmlStdTiming::*` | `PtpGrandmaster`, `TimeAwareBridge`, `PtpEndStation`, `PtpSyncLink` |

```rust
// Specializing a sysml-std base (bare `redefines` matches the Rust field name automatically):
#[sysml::part]
#[sysml::specializes(SensorBase)]
pub struct TempSensor {
    #[sysml::attr(redefines, default = 10.0, unit = "Hz")]
    pub sample_rate: Quantity<f64>,
}
```

**Override, never copy:** declare a property ONCE on the class; each variant/instance redefines it with its own value. A renamed copy (`housing_length` beside inherited `length`) or the same attribute repeated on siblings (`width` on both `P20` and `P40`) is a lint warning (`renamed_inherited_attribute`, `repeated_sibling_attribute`).

```rust
#[sysml::part(abstract)]
pub struct PumpPlatform {                  // the class: declare once
    #[sysml::attr(unit = "kg", tbd_value = "varies by model")]
    pub dry_mass: Quantity<f64>,
}
#[sysml::part]
#[sysml::specializes(PumpPlatform)]
pub struct P40 {                            // a variant: override the value
    /// Source: P-series datasheet (rev C) › Model P40 (line 9): "dry mass of 19.3 kg"
    #[sysml::attr(redefines, default = 19.3, unit = "kg")]
    pub dry_mass: Quantity<f64>,
}
```

When 2+ sibling parts share attributes/ports, run `rsysdsl elevate --files target/<snake>.sysml --format markdown` to generate an `#[sysml::part(abstract)]` parent skeleton.

---

## Product Lines (several products from shared modules)

Never put every product in one model. Use four layer packages (PATTERNS Pattern 11; `rsysdsl new <name> --product-line` scaffolds them):

| Layer | Write |
| --- | --- |
| `layer = "modules"` | `#[sysml::module] pub struct ModA {..}`, `#[sysml::module(variant_of = ModA)] pub struct ModAVariantX {..}` |
| `layer = "core"` | `#[sysml::product_core] pub struct Core { #[sysml::part] pub base_a: BaseA, .. }` (base modules, wired once) |
| `layer = "features"` | `#[sysml::feature(core = Core)] #[sysml::connect(from = mod_a.out, to = core.base_a.aux_in)] pub struct FeatA { #[sysml::part] pub mod_a: ModA }` |
| `layer = "products"` | `#[sysml::product(core = Core, features(FeatA), adapt(base_a = BaseAVariantB))] pub struct ProductA {}` |

**What only some products have, and what is outside every product:**
- A feature's parts connect to the core's parts by path: `#[sysml::connect(from = mod_a.out, to = core.base_a.aux_in)]`.
- A requirement may concern one product's part: a product's slice (`emit --product P`) drops a requirement whose
  every satisfier that product lacks, so the others' slices still audit.
- Something outside every product (a ground station, an operator, a grid) goes in its own package, with a context
  part that holds a product and it: `#[sysml::connect(from = sat.core.radio.link, to = ground.link)]` reaches the
  product's core parts through `core`. A slice drops the contexts of the other products.

**Before writing Rust, write `PRODUCT_TABLE.md`:** one row per component, one column per product (named as the sources name them), each cell `has` / `lacks` / `unstated` / a count / the other type, with its source. Then place each row (PATTERNS Pattern 11, "Deriving the layers"):

- every product has it -> core; some have a *modified version* of it (same parts, values changed or parts added) -> module variant + `adapt` (the common type is the base, not a variant);
- every product has *one of several different designs* (one lacks parts the other has, or the sources describe them as separate products) -> no variant: one feature per design, each `excludes` the others, every product selects exactly one. A variant inherits every part and value of its base and cannot remove one, so a different design made a variant still "has" the base's parts;
- every product has it, counts differ -> core gets the smallest count, a feature adds the rest;
- some have it, others lack it -> a feature selected by exactly those products; rows with the same products that the sources call one capability -> one feature;
- `unstated` for some -> core only if the sources call it standard, else a feature for the stated products + a TBD note;
- only a value differs -> an attribute on the product, not a variant. Products declare no module parts.

Check with `rsysdsl product-matrix --files <f>.sysml --format markdown` (it must reproduce your table cell by cell) and `rsysdsl lint` (PL001-PL008); `rsysdsl view --product-line <f>.sysml` draws the layers as a page; plain `rsysdsl view <f>.sysml` gets product buttons that grey out the boxes and lines the picked product does not use (`#product=<Name>` in the URL opens it picked). To split an existing mixed model into layers, start from `rsysdsl layer --files <old>.sysml` (it proposes the core, module variants and feature candidates).

---

## More Per Topic

[`references/REFERENCE.md`](references/REFERENCE.md) has one short section per topic: `skeleton` (compile the architecture with TBD values first), `override`, `multiplicity`, `tbd`, `source`, `units`, `requirement`, `connect`, `instances`.

---

## Fast Fixes for Common Errors

| Error | 1-Line Fix |
| --- | --- |
| `expected &Conjugated<P>, found &P` | Receiving port field must be `Conjugated<P>`, or swap `from`/`to`. |
| `must declare one of: unit = ...` | Add `unit = "W"` (or `dimensionless` / `tbd_unit = "..."`). |
| `dimension mismatch in <=` | Both sides of `<=` / `+` / `-` must have identical SI dimensions. |
| `orphan-requirement` | Add `#[sysml::satisfy(req = MyReq, id = "REQ-...", bind(...))]` on a realizing `#[sysml::part]`. |
| `uncoupled-requirement` / `paper_satisfy` | Bare `satisfy` = blast radius 0 (NOT ready for `preliminary`). Add `bind(req_attr = self.path)` or, for a sum over all parts, `bind(req_attr = budget(power))` (also `mass`, `waste_heat`, `cost`); a formula such as `a + b` is refused or a `#[sysml::verification]` + `#[sysml::verify(req = ...)]`. |
| `prose-only-requirement` | Add `#[sysml::require_constraint(...)]`, `#[sysml::require_logic("...")]`, refine with child requirements, or mark `#[sysml::tbd(reason = "...")]`. |
| `missing-safe-state` | Add a state matching `@SafetyGoal.safe_state` to the satisfying part/assembly's `#[sysml::state]` enum. When using `#[sysml::safety_goal]`, include `sysml_emit::iso26262_metadata_package()` in `build_model()` and `#[sysml::import("ISO26262Metadata::*")]`. |
| `unclassified_interfaces` (lint) | Add `#[sysml::interface(abstract)] pub struct BaseChannel {}` and `#[sysml::specializes(BaseChannel)]`. |
| `duplicate_part_shape` (lint) | Extract shared fields into `#[sysml::part(abstract)]` + `#[sysml::specializes(Base)]` (modules too); re-declare each inherited port a `connect` uses as `#[sysml::port(redefines)]`. |
| `renamed_inherited_attribute` / `repeated_sibling_attribute` (lint) | Declare the attribute once on the parent; on each child use `#[sysml::attr(redefines = "camelName", default = ..., unit = "...")]` (example above). |
| `repeated_sibling_part` (lint) | A part every variant has goes once on the abstract base (`#[sysml::part] pub controller: Controller`); delete the copies. A variant with a different count uses `#[sysml::part(redefines = "inletValve", mult = "4")] pub inlet_valve: [InletValve; 4]`, and the base states the range (`mult = "2..4"`). |
| `count_attribute_instead_of_multiplicity` (lint) | Delete the count attribute; put `mult = "<n>"` on the part usage and make the field `[Part; n]`. |
| `attribute ... states a value but has no source` | Add the `/// Source: ...` line above it, or turn the value into `tbd_value = "reason"`. |
| `requirement ... has no source` | Add `#[sysml::rationale("Source: <Doc> › <Section> (line N): <shall sentence>")]`. |
| SW/HW modeling? | Specialize `SwPartition` / `SwTask` / `ComputeNode` / `BusChannel` from `SysmlStdSoftware` (`#[sysml::*]` macros only). |
| `PL0xx` (lint) / `PlModule` / `PlFeature` (rustc) | Product-line layering: see the Product Lines section above and ERRORS.md. |
| PTP / TSN / packet sim? | Model declaratively with `SysmlStdTiming` (`examples/ptp_switch`); put `sysml_sim::des` (gPTP/QoS) & `sysml_sim::bfs` (BMCA) runners in a separate `<name>_sim` crate (`examples/ptp_switch_sim`). |
