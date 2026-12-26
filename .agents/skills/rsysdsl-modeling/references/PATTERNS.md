# `rsysdsl` Copy-Pasteable Rust Modeling Patterns

Every pattern below compiles with `rustc` and emits OMG-valid SysML v2 (0 errors, 0 warnings against `sysml.library`).

---

## Pattern 1: Visio Boxes & Arrows (IBD-Ready Architecture)

Use **one top-level context `#[sysml::part]`** composing all boxes and wiring every arrow with `#[sysml::connect]` so VS Code `sysml-reactflow` renders a connected Internal Block Diagram.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
use sysml_dsl::prelude::*;

#[sysml::package(name = "VehicleArchitecture")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod vehicle_arch {
    use super::*;

    /// Directed signal payload (for a one-way arrow).
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SpeedSignal {
        #[sysml::attr(default = 0.0, unit = "m/s")]
        pub velocity: Quantity<f64>,
    }

    /// Directed port: producer uses `SpeedPort`, consumer uses `Conjugated<SpeedPort>`.
    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SpeedPort {
        #[sysml::out_item]
        pub signal: SpeedSignal,
    }

    /// Bidirectional bus port (CAN / Ethernet / mechanical coupling): connects `CanPort` <-> `CanPort`.
    #[sysml::port(symmetric)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CanBusPort {
        #[sysml::inout_item]
        pub frame: SpeedSignal,
    }

    /// Abstract classification base for every arrow type (no ends needed). Classifying
    /// interfaces under it clears the `unclassified_interfaces` lint.
    #[sysml::interface(abstract)]
    pub struct VehicleChannel {}

    #[sysml::interface]
    #[sysml::specializes(VehicleChannel)]
    pub struct SpeedLink {
        #[sysml::end]
        pub tx: SpeedPort,
        #[sysml::end]
        pub rx: Conjugated<SpeedPort>,
    }

    /// Symmetric bus: both ends use the same (symmetric) port type.
    #[sysml::interface]
    #[sysml::specializes(VehicleChannel)]
    pub struct CanLink {
        #[sysml::end]
        pub a: CanBusPort,
        #[sysml::end]
        pub b: CanBusPort,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct WheelSensor {
        #[sysml::port]
        pub speed_out: SpeedPort,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Ecu {
        #[sysml::port]
        pub speed_in: Conjugated<SpeedPort>,
        #[sysml::port]
        pub can: CanBusPort,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct TelemetryGateway {
        #[sysml::port]
        pub can: CanBusPort,
    }

    /// Top-level Visio context assembly.
    #[sysml::part]
    #[sysml::connect(interface = SpeedLink, name = "wheelToEcu", from = wheel.speed_out, to = ecu.speed_in)]
    #[sysml::connect(interface = CanLink, name = "ecuToGateway", from = ecu.can, to = gateway.can)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleContext {
        #[sysml::part]
        pub wheel: WheelSensor,
        #[sysml::part]
        pub ecu: Ecu,
        #[sysml::part]
        pub gateway: TelemetryGateway,
    }
}
```

### Connecting to an inherited port

`#[sysml::connect]` checks `from` / `to` against the fields of the Rust struct, and a child struct does not contain its parent's fields. To wire a port declared on an abstract parent, **redeclare it on the child as `#[sysml::port(redefines)]` with the same field name and type** (the SysML becomes `port :>> powerOut : PowerPort;`, so no duplicate-member warning):

```rust
#[sysml::part(abstract)]
#[derive(Debug, Clone, Copy)]
pub struct PowerSourceBase {
    #[sysml::port]
    pub power_out: PowerPort,
}

#[sysml::part]
#[sysml::specializes(PowerSourceBase)]
#[derive(Debug, Clone, Copy)]
pub struct Mains {
    #[sysml::port(redefines)] // required to use `mains.power_out` in a connect
    pub power_out: PowerPort,
}

#[sysml::part]
#[sysml::connect(interface = PowerLink, name = "mainsToLoad", from = mains.power_out, to = load.power_in)]
#[derive(Debug, Clone, Copy)]
pub struct Appliance {
    #[sysml::part]
    pub mains: Mains,
    #[sysml::part]
    pub load: Load, // has `#[sysml::port] pub power_in: Conjugated<PowerPort>`
}
```

---

## Pattern 2: Requirements, Provenance & Compiled Constraints

Record document provenance in `#[sysml::rationale("Source: ...")]` (requires `#[sysml::import("ModelingMetadata::*")]`) and express quantitative bounds in `#[sysml::require_constraint(...)]` (compiles into both SysML `require constraint` and Rust `EvaluableRequirement::evaluate(&self)`).

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "PowerRequirements")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("ModelingMetadata::*")]
pub mod requirements {
    use super::*;

    /// The power supply shall deliver at least 120 W continuously.
    #[sysml::requirement(id = "PWR-001")]
    #[sysml::rationale("Source: Power Budget Spec Rev 2.1, Section 4.3, Table 2")]
    #[sysml::require_constraint(delivered_power_w >= min_power_w)]
    #[derive(Debug, Clone, Copy)]
    pub struct MinimumPowerOutput {
        /// Spec LIMIT (from the source document).
        #[sysml::attr(default = 120.0, unit = "W")]
        pub min_power_w: Quantity<f64>,
        /// EVIDENCE (measured / achieved): not in the spec, so NO default. It is NaN until a
        /// verification case (test or sysml-sim monitor) sets it, so `evaluate()` is false on
        /// `Default`. Never copy the limit here: the audit reports that as `hollow-requirement`.
        #[sysml::attr(unit = "W", evidence)]
        pub delivered_power_w: Quantity<f64>,
    }
}

// In tests / a `<system>_sim` crate, supply the evidence explicitly:
// let r = MinimumPowerOutput { delivered_power_w: Quantity::new(measured_w, "W"), ..Default::default() };
// assert!(r.evaluate());
// Only a `VerificationReport` verdict (e.g. from sysml-sim monitors, see examples/microwave_sim)
// counts as verified in `trace-matrix`. Without a verdict it shows "no evidence supplied yet" (evidence
// attribute has no default: honest) or "evidence is a model default (placeholder)" (it has one).

// Satisfy on the realizing part (compile-time checked ID!). Never name a package like an OMG
// library package (`Requirements`, `Parts`, `Ports`, `Items`, ...): it shadows the library.
```

**Cross-package `satisfy`** (requirements package above the subsystems package, as `rsysdsl new` scaffolds):
- **SysML side: no import needed.** The emitter writes the qualified name (`satisfy requirement : PowerRequirements::MinimumPowerOutput;`); an extra `#[sysml::import("PowerRequirements::*")]` is harmless.
- **Rust side: a `use` IS needed** in the satisfying module, or `req = MinimumPowerOutput` does not resolve (`cannot find type`). Either `use super::requirements::*;` or a path `req = super::requirements::MinimumPowerOutput`.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "PowerSubsystems")]
pub mod subsystems {
    use super::requirements::*; // Rust needs this; SysML needs no import
    use super::*;

    #[sysml::part]
    #[sysml::satisfy(req = MinimumPowerOutput, id = "PWR-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct PowerSupplyUnit {
        #[sysml::attr(default = 150.0, unit = "W")]
        pub rated_power_w: Quantity<f64>,
    }
}
```

---

## Pattern 3: Functional Actions & `perform action` Allocation

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::action]
pub struct MeasureVelocity;

#[sysml::action]
pub struct ComputeControlLoop;

#[sysml::part]
#[sysml::perform(measure: MeasureVelocity)]
#[sysml::perform(compute: ComputeControlLoop)]
#[derive(Debug, Clone, Copy)]
pub struct ControlModule {
    #[sysml::attr(default = 0.01, unit = "s")]
    pub cycle_time: Quantity<f64>,
}
```

**What an action takes and gives:** an action's fields marked `#[sysml::in_param]` / `#[sysml::out_param]` are
its inputs and outputs, typed by an item. One action's output feeds another when both name the same item type.
An action whose output no action takes, or whose input nothing gives, is a loose end to look up in the sources.
A value that belongs to what is done, not to a part (how long, how hot, how much), goes on the action's field
with the same words as on a part: `#[sysml::attr(default = 25.0, unit = "s")]`, or `tbd_value` if the source
does not say, and its `///` line says where it is from. `#[sysml::tbd]` is refused on an action: what is open about it
goes on such a field; when the whole action is open, mark the part that performs it.

```rust
/// A pressure reading.
#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct PressureReading {}

/// A command to the valve.
#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct ValveCommand {}

/// Reads the pressure sensor.
#[sysml::action]
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadPressure {
    #[sysml::out_param]
    pub reading: PressureReading,
}

/// Turns a reading into a valve command.
#[sysml::action]
#[derive(Debug, Clone, Copy, Default)]
pub struct RegulatePressure {
    #[sysml::in_param]
    pub reading: PressureReading,
    #[sysml::out_param]
    pub command: ValveCommand,
}

/// The pump controller reads and regulates.
#[sysml::part]
#[sysml::perform(read: ReadPressure)]
#[sysml::perform(regulate: RegulatePressure)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PumpController {}
```

---

## Pattern 4: Executable Guarded State Machine

**When to use it:** the source describes modes, timeouts, fallbacks or "if X, then the system does Y".
- Model this as states and transitions, not only as requirement text.
- *Example source:* "no range data for longer than 0.5 s → velocity setpoints forced to zero; after 5 s without data → HOLD mode".
- *How to model it:* three states, with two transitions triggered by a data-timeout event. The guards compare the elapsed time with the two limits.
- Every trigger, guard value or target the source does not give gets `tbd = "..."` on the transition. Never invent the missing step.
- `#[sysml::exhibit(name = "mode", state = PlantMode)]` on the part says whose states they are; `subject = ThermalPlant`
  on the enum only lets the guards read the part. A machine without it belongs to nothing in the emitted model.
- A fault gets a state of its own. Sent into the middle of the ordinary course (flood while filling -> `Draining`), the
  run goes on from there and ends as if the steps in between had been done; `rsysdsl lint` lists these as `skipped_steps`.
- No state is called `Done` or `Start`: SysML gives every state machine these. Use `Finished`, `Starting`.
- Branches such as "arming is not allowed / the mode cannot be selected / failsafe is triggered" are guards on the transitions out of one state. No decision node is needed.

Guards reference `event.<field>` (from the `on = EventItem` struct) and `subject.<field>` (from the `subject = Part` struct). The exact same guard emits SysML `if ...` AND runs in `mode.step_with(&event, &subject)`.

> **Ignored events are not errors in SysML — but `step_with` returns `Err` for them.** An event that matches no transition from the current state (wrong trigger, or every guard false) leaves the state unchanged. Use **`mode.dispatch_with(&event, &subject)`** (or `dispatch_event(&event)` for a machine without `subject`), which returns `StepOutcome::Moved(new_state)` or `StepOutcome::Ignored`. Use `step_with` / `step_event` (`Result<State, _>`, `Err` = no transition matched) only when an unmatched event should fail the test. `StepOutcome` is in `sysml_dsl::prelude`.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct ThermalAlert {
    #[sysml::attr(default = 0.0, unit = "K")]
    pub measured_temp: f64,
}

#[sysml::part]
#[sysml::exhibit(name = "mode", state = PlantMode)]
#[derive(Debug, Clone, Copy)]
pub struct ThermalPlant {
    #[sysml::attr(default = 350.0, unit = "K")]
    pub shutdown_temp: Quantity<f64>,
}

#[sysml::state(subject = ThermalPlant)] // the guards may read `subject.<field>`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlantMode {
    #[sysml::initial]
    #[sysml::transition(
        on = ThermalAlert,
        guard = event.measured_temp > subject.shutdown_temp,
        to = SafeShutdown
    )]
    Operating,
    SafeShutdown,
}

// Driving it (tests or a separate sim crate). Both take `&mut self`:
// - `dispatch_with` -> `StepOutcome::Moved(state)` | `StepOutcome::Ignored` (normal no-op);
// - `step_with`     -> `Result<PlantMode, _>`, where `Err` means "no transition matched"
//   (`TransitionError`, or `NoStdTransitionError` in a `#![no_std]` model).
#[cfg(test)]
#[test]
fn plant_shuts_down_on_overtemp() {
    let plant = ThermalPlant::default();
    let mut mode = PlantMode::Operating;
    let normal = ThermalAlert {
        measured_temp: 300.0,
    };
    assert_eq!(mode.dispatch_with(&normal, &plant), StepOutcome::Ignored); // guard false
    assert_eq!(mode, PlantMode::Operating);
    let alert = ThermalAlert {
        measured_temp: 360.0,
    };
    assert_eq!(
        mode.dispatch_with(&alert, &plant),
        StepOutcome::Moved(PlantMode::SafeShutdown)
    );
}
```

**What a guard may contain** (the same expression is emitted as SysML and compiled as Rust):
- operands: `event.<field>`, `subject.<field>`, a field of a part in it (`subject.limits.offset`), numeric / `true` / `false` literals; numeric fields
  are `f64` or `Quantity<f64>`, flags are plain `bool` fields (emitted as `Boolean`);
- operators: `+ - * /`, unary `-`, `< <= > >= == !=`, `!` (-> `not`), `&&` (-> `and`), `||` (-> `or`),
  parentheses, and `if c { a } else { b }`;
- functions: `abs()`, `min(..)`, `max(..)`, `floor()`, `round()`, `sqrt()`, as in
  `event.offset.abs() > subject.limits.offset`;
- not allowed: calls of calcs or other functions, qualified paths (`Self::X`), `as` casts. Dimensions are checked: `event.temp_k > subject.max_power_w` is a compile error.

**Field-less events** are fine for pure triggers (button presses, timeouts): declare
`pub struct ResetPressed {}` with `#[sysml::item]` + `#[derive(Debug, Clone, Copy, Default)]`, use it as
`on = ResetPressed` with or without a `subject.*` guard, and dispatch it as `mode.dispatch_with(&ResetPressed {}, &subject)`.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct ResetPressed {}

#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct DoorStatus {
    pub door_open: bool,
    pub child_lock: bool,
    #[sysml::attr(unit = "K")]
    pub cavity_temp_k: f64,
}

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Heater {
    #[sysml::attr(default = 400.0, unit = "K")]
    pub max_cavity_temp_k: Quantity<f64>,
    #[sysml::attr(default = true)]
    pub enabled: bool,
}

#[sysml::state(subject = Heater)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaterMode {
    #[sysml::initial]
    #[sysml::transition(
        on = DoorStatus,
        guard = event.door_open || event.cavity_temp_k > subject.max_cavity_temp_k,
        to = Stopped
    )]
    Heating,
    #[sysml::transition(
        on = DoorStatus,
        guard = !event.door_open && !event.child_lock && subject.enabled == true,
        to = Heating
    )]
    #[sysml::transition(on = ResetPressed, to = Heating)]
    Stopped,
}
```

---

## Pattern 5: Pure Modeled Calculations (`#[sysml::calc]`)

Allowed inside `#[sysml::package]`: pure arithmetic (`+`, `-`, `*`, `/`), `let` bindings, `if/else` expressions, and calls to other `#[sysml::calc]` functions. Opaque Rust functions fail `rustc`.

```rust
#[sysml::calc]
pub fn power_margin_w(available_w: f64, required_w: f64) -> f64 {
    let margin = available_w - required_w;
    margin
}
```

---

## Pattern 6: ISO 26262 Safety Goals, FMEA & ASIL Decomposition

When using ISO 26262 annotations, include `sysml_emit::iso26262_metadata_package()` in `Model::new(...)` and `#[sysml::import("ISO26262Metadata::*")]` on the package so OMG stdlib validation passes with 0 warnings.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::requirement(id = "SG-001")]
#[sysml::safety_goal(asil = AsilD, safe_state = "ValvesClosed", ftti_ms = 50)]
#[sysml::require_constraint(cutoff_s <= ftti_s)]
#[derive(Debug, Clone, Copy)]
pub struct PreventUncommandedThrust {
    #[sysml::attr(default = 0.050, unit = "s")]
    pub ftti_s: Quantity<f64>,
    #[sysml::attr(default = 0.018, unit = "s")]
    pub cutoff_s: Quantity<f64>,
}

#[sysml::part]
#[sysml::independent(MonitorChannel)]
#[sysml::fmea(
    failure_mode = "SpuriousThrottleHigh",
    effect = "UncommandedThrust",
    severity = 10,
    occurrence = 2,
    detection = 3,
    asil = AsilB
)]
#[derive(Debug, Clone, Copy)]
pub struct PrimaryChannel {
    #[sysml::attr(default = 0.012, unit = "s")]
    pub latency: Quantity<f64>,
}

#[sysml::part]
#[sysml::independent(PrimaryChannel)]
#[derive(Debug, Clone, Copy)]
pub struct MonitorChannel {
    #[sysml::attr(default = 0.006, unit = "s")]
    pub latency: Quantity<f64>,
}

/// `rustc` enforces BOTH ISO 26262-9 Table 1 (D -> B + B) AND mutual `#[sysml::independent]`.
#[sysml::part]
#[sysml::satisfy(req = PreventUncommandedThrust, id = "SG-001")]
#[sysml::asil_decompose(
    goal = PreventUncommandedThrust,
    left = PrimaryChannel,
    left_asil = AsilB,
    right = MonitorChannel,
    right_asil = AsilB
)]
#[derive(Debug, Clone, Copy)]
pub struct SafetyController {
    #[sysml::part]
    pub primary: PrimaryChannel,
    #[sysml::part]
    pub monitor: MonitorChannel,
}
```

---

## Pattern 7: Bare-Metal Ferrocene `#![no_std]` Model

Add `no_std` to `#[sysml::package(no_std, name = "...")]`, set `sysml-dsl = { path = "../../crates/sysml-dsl", default-features = false }` in `Cargo.toml` with `reflect = ["sysml-dsl/reflect"]`, and gate `extern crate std;` behind `#[cfg(any(test, feature = "reflect"))]`. See [`examples/embedded_flight_controller/`](../../../../examples/embedded_flight_controller/) for a complete working example.

---

## Pattern 8: Gradual Design with TBDs (never invent, never hide)

When the source leaves something open, write a **TBD with a reason** instead of a number, a guessed unit or a comment. Every TBD is emitted as `@TbdMetadata::TBD { category; reason; owner; resolveBy; }`, listed by `rsysdsl tbd`, counted in `audit` / `trace-matrix` / `lint`, and must be resolved by its `resolve_by` phase (`concept < preliminary < detailed < release`, default `detailed`).

| Gap in the source | Write |
| --- | --- |
| Parameter exists, value not given | `#[sysml::attr(unit = "W", tbd_value = "reason")]` (no `default`; `Default` is NaN) |
| Value given, unit not given | `#[sysml::attr(default = 0.8, tbd_unit = "reason")]` |
| Unit outside the SI table (prefer exact SI conversion first, e.g. `2400 rpm` -> `40.0` `Hz`) | `#[sysml::attr(default = 2400.0, unit = "rpm", custom_unit = "reason")]` (emitted via auto-generated `CustomUnitMetadata` + `@TBD`) |
| Pure number (count, ratio, flag) | `#[sysml::attr(default = 4, dimensionless)]` (not a TBD) |
| Inherited sysml-std default the source does not give | `#[sysml::attr(redefines = "nominalVoltage", tbd_value = "reason", unit = "V")]` |
| Element itself open (part, port, item, interface, requirement, state, field) | `#[sysml::tbd(reason = "...", owner = "...", resolve_by = "preliminary")]` |
| "Some link between A and B, protocol TBD" | `#[sysml::connect(tbd = "reason", name = "...", from = a.p, to = b.q)]` (no `interface`) |
| Transition trigger / target open | `#[sysml::transition(on = Evt, to = Next, tbd = "reason")]` |

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "GradualDesign")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdPower::*")]
pub mod gradual_design {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Telemetry {
        #[sysml::attr(unit = "K")]
        pub temp_k: f64,
    }

    #[sysml::port]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TelemetryPort {
        #[sysml::out_item]
        pub telemetry: Telemetry,
    }

    /// GD-001: The pump shall deliver at least <flow> (value not in the spec yet).
    #[sysml::requirement(id = "GD-001")]
    #[sysml::require_constraint(measured_flow >= min_flow)]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpFlow {
        #[sysml::attr(
            unit = "m^3/s",
            tbd_value = "spec section 4 gives no minimum flow",
            tbd_owner = "hydraulics"
        )]
        pub min_flow: Quantity<f64>,
        #[sysml::attr(unit = "m^3/s", evidence)]
        pub measured_flow: Quantity<f64>,
    }

    /// Mains supply named in the spec; its voltage is not.
    #[sysml::part]
    #[sysml::specializes(AcMainsSupply)]
    #[derive(Debug, Clone, Copy)]
    pub struct Mains {
        #[sysml::attr(
            redefines = "nominalVoltage",
            tbd_value = "spec names the supply, not its voltage",
            unit = "V"
        )]
        pub nominal_voltage: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::tbd(
        reason = "pump supplier not selected",
        owner = "procurement",
        resolve_by = "preliminary"
    )]
    #[sysml::satisfy(req = PumpFlow, id = "GD-001")]
    #[derive(Debug, Clone, Copy)]
    pub struct Pump {
        #[sysml::attr(default = 4, dimensionless)]
        pub impeller_blades: i64,
        #[sysml::attr(default = 0.8, tbd_unit = "datasheet table 2 gives no unit")]
        pub loss_coefficient: f64,
        #[sysml::port]
        pub telemetry_out: TelemetryPort,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Controller {
        #[sysml::port]
        pub telemetry_in: TelemetryPort,
    }

    /// Context: the telemetry link exists, its protocol does not yet (port polarity unchecked).
    #[sysml::part]
    #[sysml::connect(tbd = "fieldbus not chosen", name = "telemetryLink", from = pump.telemetry_out, to = controller.telemetry_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct Plant {
        #[sysml::part]
        pub mains: Mains,
        #[sysml::part]
        pub pump: Pump,
        #[sysml::part]
        pub controller: Controller,
    }
}
```

Check and gate the debt:

```bash
rsysdsl tbd --files target/my_system.sysml --format markdown          # the ledger
rsysdsl audit --files target/my_system.sysml --stdlib --strict --maturity preliminary
# fails while any TBD with resolve_by <= preliminary is open; `--maturity release` allows none
rsysdsl tbd --files target/my_system.sysml --baseline examples/my_system/tbd-baseline.json --check
# ratchet: fails if the TBD count rose; raise the baseline (--write-baseline) only in the same
# commit that adds the TBD, on purpose
```

---

## Pattern 9: Requirement <-> Design Binding, Aggregate Roles, Variations & Ranges (`refute` / `trade-study` / `what-if`)

The design-space operators evaluate **your own** `require_constraint`s, so tell them which design value each requirement attribute stands for. Compiled in `crates/sysml-dsl/tests/patterns_c3.rs`.

| Need | Write |
| --- | --- |
| Requirement attribute = a design value | `#[sysml::satisfy(req = R, id = "...", bind(actual_x = self.part.attr))]` on the satisfying part. `rustc` checks both fields exist and have the same dimension; a value in `g` for an attribute in `kg` is converted. Emitted as `satisfy requirement : R { attribute :>> actualX = part.attr; }`. |
| Requirement attribute = a budget total of the satisfying part | `bind(total_mass_kg = budget(mass))` (`mass`, `power`, `waste_heat`, `cost`), emitted with `@SysmlStdBudget::BudgetTotal`. |
| A value that is the whole subtree's total (datasheet mass of a complete tool) | `#[sysml::attr(budget = "mass", budget_aggregate, ...)]`: it replaces its parts' masses. Without it, a part and a descendant with the same role is an `overlapping aggregate` (`budget` domain `unknown`). |
| A product-line choice at a usage site | `#[sysml::part(variation = PackOption)] pub pack: Pack` (Rust type = the variation's base, so ports/connects type-check). One choice per variation applies at every usage. |
| A derived design value | `#[sysml::attr(unit = "s", budget = "none", expr = "pack.energyCapacity / tool.ratedPower")]`. The text is checked by `rsysdsl check`; in a `#[sysml::part(values)]` part write the formula in Rust, and `rustc` checks it. |
| A measured operand | `#[sysml::attr(unit = "...", evidence)]`, no default: bound -> evaluated from the design; unbound -> `unknown` and listed as `unbound` (never counts as satisfied). |

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "KitModel")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kit_model {
    use super::*;

    /// KIT-001: a kit runs >= 300 s at rated power and weighs <= 2.7 kg (source: spec §2).
    #[sysml::requirement(id = "KIT-001")]
    #[sysml::require_constraint(actual_runtime_s >= min_runtime_s && total_mass_kg <= max_mass_kg)]
    #[derive(Debug, Clone, Copy)]
    pub struct KitLimits {
        #[sysml::attr(default = 300.0, unit = "s")]
        pub min_runtime_s: Quantity<f64>,
        #[sysml::attr(default = 2.7, unit = "kg")]
        pub max_mass_kg: Quantity<f64>,
        /// Supplied by the design through `bind(...)` (never a copied number).
        #[sysml::attr(unit = "s", evidence)]
        pub actual_runtime_s: Quantity<f64>,
        #[sysml::attr(unit = "kg", evidence)]
        pub total_mass_kg: Quantity<f64>,
    }

    #[sysml::part(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack {
        #[sysml::attr(unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(budget = "mass", unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(Pack)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack2Ah {
        #[sysml::attr(redefines = "energyCapacity", default = 129600.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(redefines = "mass", default = 0.40, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(Pack)]
    #[derive(Debug, Clone, Copy)]
    pub struct Pack5Ah {
        #[sysml::attr(redefines = "energyCapacity", default = 324000.0, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::attr(redefines = "mass", default = 0.68, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// The product-line choice.
    #[sysml::variation(of = Pack)]
    #[derive(Debug, Clone, Copy)]
    pub enum PackOption {
        Compact(Pack2Ah),
        Pro(Pack5Ah),
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Motor {
        #[sysml::attr(budget = "mass", default = 0.42, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    /// Whole-tool figures from the datasheet: they REPLACE the parts' values (D7).
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Tool {
        #[sysml::attr(budget = "mass", budget_aggregate, default = 1.95, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::attr(budget = "power", budget_aggregate, default = 550.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::part]
        pub motor: Motor,
    }

    /// The design-space context: a tool on a pack chosen from the variation.
    #[sysml::part]
    #[sysml::satisfy(req = KitLimits, id = "KIT-001", bind(actual_runtime_s = self.runtime, total_mass_kg = budget(mass)))]
    #[derive(Debug, Clone, Copy)]
    pub struct Kit {
        #[sysml::part(variation = PackOption)]
        pub pack: Pack,
        #[sysml::part]
        pub tool: Tool,
        #[sysml::attr(
            unit = "s",
            budget = "none",
            expr = "pack.energyCapacity / tool.ratedPower"
        )]
        pub runtime: Quantity<f64>,
    }
}
```

```bash
rsysdsl refute --files target/kit.sysml --format markdown                     # feasible: pro
rsysdsl refute --files target/kit.sysml --max-mass-kg 2.5 --strict           # refuted: KIT-001 runtime vs limit, with relaxations
rsysdsl refute --files target/kit.sysml --range Tool.ratedPower=400..1200    # boundary: pro kit feasible below 1080 W
rsysdsl trade-study --files target/kit.sysml --format markdown                # totals + margins, Pareto frontier
rsysdsl what-if --files target/kit.sysml --range Tool.ratedPower=400..1200    # swing of totals and margins
```

`refute` says `pass` (some point keeps every constraint), `fail` (refuted), `unknown` or `not_applicable`; `--range` takes `<Def.attr>=<lo>..<hi>` in the attribute's unit (a bound with another `[unit]` of that dimension is converted), sampled on `--grid` points with feasibility boundaries bisected to 1e-6 of the range width. CLI `--max-mass-kg / --max-power-w / --max-cost-usd` constrain the totals of the context roots (the roots holding a variation usage; `--context` overrides).

---

## Pattern 10: SW Partitions, Tasks & Allocation (`SysmlStdSoftware`)

Software/hardware execution architecture is authored with macros on the `SysmlStdSoftware` package of `sysml-std`:

| Concept | Write |
| --- | --- |
| Partition / process | `#[sysml::part] #[sysml::specializes(SwPartition)]`; markers `AiComponent` (ML/AI) and `SafetyGuardrail` (monitor) |
| Task / thread | `#[sysml::specializes(SwTask)]` with `period`, `deadline`, `wcet` redefined in `s`; owned by the partition as `#[sysml::part]` |
| ECU / SoC / MCU | `#[sysml::specializes(ComputeNode)]` with `cores`, `maxUtilization` (dimensionless) |
| Bus | `#[sysml::specializes(BusChannel)]` with `latency` in `s` (a `latency` budget role) |
| Data flow | payload `:> SwData`, port `:> SwDataPort`, link `:> SwDataLink` + `#[sysml::connect(interface = ...)]` |
| Mapping SW -> HW | `#[sysml::allocate(name = "...", from = partition_or_task, to = node)]` on the assembly |
| ASIL | `#[sysml::satisfy]` of a `#[sysml::safety_goal(asil = ...)]` requirement (an `#[sysml::asil_decompose]` witness overrides it); no ASIL attribute |
| Fallback | exhibit a state machine with a state named after the goal's `safe_state` |

`rsysdsl lint` then checks (on macro-authored and lifted models alike): `E003` (error) `wcet > deadline`, `deadline > period`, compute-node utilization `sum(wcet/period) > maxUtilization * cores`; `E004` (error) an AI or QM partition feeding an ASIL C/D partition with no `SafetyGuardrail` partition in between and no fallback; `W001` (warning) an ASIL A..D partition not allocated to any compute node. Errors fail `rsysdsl lint` even without `--strict`. Broken connections and dangling `satisfy` (`E001`/`E002` of the old builder) are `rustc` errors here. Complete two-stage example: [`examples/automotive_aeb/`](../../../../examples/automotive_aeb/).

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "SwExecution")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
#[sysml::import("ISO26262Metadata::*")]
pub mod sw_execution {
    use super::*;
    use sysml_std::prelude::*;

    /// Payload, port and typed link (specialize the SysmlStdSoftware bases per payload).
    #[sysml::item]
    #[sysml::specializes(SwData)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TorqueRequest {}

    #[sysml::port]
    #[sysml::specializes(SwDataPort)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct TorqueRequestPort {
        #[sysml::out_item]
        pub request: TorqueRequest,
    }

    #[sysml::interface]
    #[sysml::specializes(SwDataLink)]
    #[derive(Debug, Clone, Copy)]
    pub struct TorqueRequestLink {
        #[sysml::end]
        pub tx: TorqueRequestPort,
        #[sysml::end]
        pub rx: Conjugated<TorqueRequestPort>,
    }

    /// SG-01: no unintended torque. ASIL comes from here, not from a partition attribute.
    #[sysml::requirement(id = "SG-01")]
    #[sysml::safety_goal(asil = AsilC, safe_state = "ZeroTorque", ftti_ms = 200)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct NoUnintendedTorque {}

    /// Timing in seconds; E003 checks wcet <= deadline <= period and node utilization.
    #[sysml::part]
    #[sysml::specializes(SwTask)]
    #[derive(Debug, Clone, Copy)]
    pub struct PlanTask {
        #[sysml::attr(redefines = "period", default = 0.02, unit = "s")]
        pub period: Quantity<f64>,
        #[sysml::attr(redefines = "deadline", default = 0.02, unit = "s")]
        pub deadline: Quantity<f64>,
        #[sysml::attr(redefines = "wcet", default = 0.006, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    /// AI partition (QM): may only feed ASIL C/D through a guardrail (E004).
    #[sysml::part]
    #[sysml::specializes(AiComponent)]
    #[derive(Debug, Clone, Copy)]
    pub struct TorquePlanner {
        #[sysml::part]
        pub plan: PlanTask,
        #[sysml::port]
        pub request_out: TorqueRequestPort,
    }

    /// Guardrail partition, ASIL C through the goal it satisfies.
    #[sysml::part]
    #[sysml::specializes(SafetyGuardrail)]
    #[sysml::satisfy(req = NoUnintendedTorque, id = "SG-01")]
    #[derive(Debug, Clone, Copy)]
    pub struct TorqueMonitor {
        #[sysml::port]
        pub request_in: Conjugated<TorqueRequestPort>,
    }

    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    #[derive(Debug, Clone, Copy)]
    pub struct VehicleEcu {
        #[sysml::attr(redefines = "cores", default = 1, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines = "maxUtilization", default = 0.69, dimensionless)]
        pub max_utilization: f64,
    }

    /// Allocation with the existing `#[sysml::allocate]`; an unallocated ASIL partition is W001.
    #[sysml::part]
    #[sysml::connect(interface = TorqueRequestLink, name = "plannerToMonitor", from = planner.request_out, to = monitor.request_in)]
    #[sysml::allocate(name = "allocPlanner", from = planner, to = ecu)]
    #[sysml::allocate(name = "allocMonitor", from = monitor, to = ecu)]
    #[derive(Debug, Clone, Copy)]
    pub struct DriveSoftware {
        #[sysml::part]
        pub planner: TorquePlanner,
        #[sysml::part]
        pub monitor: TorqueMonitor,
        #[sysml::part]
        pub ecu: VehicleEcu,
    }
}
```

## Pattern 11: Product Lines in Layers (modules -> product core -> product features -> products)

Model a product line the way engineering and project management think of it: a **module library**, a **product core** of base modules every product has, **product features** (a capability delivered by optional modules, wired to the core once), and **products** = core + the product features they have + the variants they pick (+ product-specific parts). Never write one model with every product mixed in.

| Layer | Write | Emits |
| --- | --- | --- |
| Module | `#[sysml::module]` | `part def M` + `PlElement { role="module"; }` |
| Module variant | `#[sysml::module(variant_of = M)]` (redefine what differs) | `part def MV :> M` |
| Product core | `#[sysml::product_core]`; every part is a module (R1) | `part def Core` |
| Product feature | `#[sysml::feature(core = Core, requires(..), excludes(..))]`; reach the core as `core.x.y` in `connect` | `abstract part def F :> Core` (a mixin) |
| Product feature variant | `#[sysml::feature(variant_of = F, adapt(mod_a = ModAVariantX))]` | `abstract part def FV :> F` + `part : V :>> modA;` |
| Product | `#[sysml::product(core = Core, features(F, ..), adapt(x = V))]`; its own parts are product-specific | `part def P :> Core, F, ..` |
| Layer package | `#[sysml::package(name = .., layer = "modules"\|"core"\|"features"\|"products")]` (R6) | one package per layer |

A module may be used many times under different names (three `HardDisk` usages on three PCIe ports). Roles belong to usages: the same module may be base in one line and optional in another.

`rustc` checks R1 (core/feature parts are modules), R2 (`adapt` picks a variant of that usage's module), R3 (a product's features share its core), R4 (`requires` / `excludes`), R6 (layer discipline) and every `core.x.y` path. `rsysdsl lint` adds `PL001` unused module, `PL002` feature without modules / never selected, `PL003` usage name collision, `PL004` (info) product-specific parts, `PL005` product edits a module in place, `PL006` variant changes nothing, `PL007` requires/excludes/other core on lifted models, `PL008` two identical products. Outputs: `rsysdsl product-matrix` (JSON / `--format markdown` / `csv`), `rsysdsl emit --product P` (one product's slice), `--split DIR` (one file per layer package), `--as-variation` (a SysML `variation` over the products), `rsysdsl view --product-line` (one HTML page: modules, core and product features, products; `--product P` highlights one product's path; the diagram viewer, plain `view`, gets product buttons that grey out what the picked product does not use), `--product P` on `budget`, `trade-study`, `what-if`, `refute`, and `rsysdsl layer --files old.sysml [--products A,B,C]` (migration: proposes the core, module variants and feature candidates of a model that keeps every product in one package). Complete example: [`examples/power_tools_line/`](../../../../examples/power_tools_line/).

### Deriving the layers from the sources

Do this before writing any Rust; it is where product lines go wrong, and the compiler cannot catch it (a model with a part left out of the core compiles). Work from a table, not from memory.

**1. Products.** List every product the sources describe, by the name the sources give it. If a source uses a short name for one product ("the Pro" for "Mixer Pro"), use one full, distinct name per product and note the alias. Do not invent products, and do not merge two products that the sources tell apart.

**2. The product x component table.** One row per component (a part usage: a board, a motor, a panel, a software module), one column per product. Write it in `PRODUCT_TABLE.md` next to `Cargo.toml`, with the source of each cell:

| Component | Mixer Basic | Mixer Plus | Mixer Pro | Source |
|---|---|---|---|---|
| motor | has | has | has (`MotorHighTorque`) | datasheet §2 |
| bowl | has | has | has | datasheet §2 |
| speed control | has | has | has | datasheet §3 |
| beaters | 2 | 2 | 3 | datasheet §2 |
| scale display | lacks | has | has | brochure p.4 |
| scale | lacks | has | has | brochure p.4 |
| heater | lacks | lacks | has | brochure p.5 |
| splash guard | unstated | has | has | manual §1 |

A cell is `has`, `lacks`, `unstated` (the sources say nothing), a **count** when the number differs, or the **type** when the product has a different version of it. Fill every cell from a source; `unstated` is an honest answer, a guess is not.

**3. Place each row** with the first rule that fits:

| The row says | Place it |
|---|---|
| every product has it, same type | **core** (`#[sysml::product_core]`), declared once |
| every product has it, some have a **modified version** of it (the same parts, with values changed or parts added: a stronger motor, a bigger tank) | **core** with the type most products have; each other type is a **module variant** (`#[sysml::module(variant_of = M)]`) the product picks with `adapt(usage = Variant)`. The common type is the base, never a variant. |
| every product has one, but of **different designs**: one lacks parts the other has, or has its own parts in their place, or the sources describe them as separate products (an electric motor on some mixers, a hand-crank drive with no motor on another) | **no core usage and no variant**: one **product feature per design** (`FeatMotorDrive`, `FeatCrankDrive`), each `excludes(..)` the others, and every product selects exactly one. A variant inherits every part and value of its base and cannot remove one: a crank drive declared `variant_of = Motor` would still have the motor's windings, and the matrix would give that product both. Test: list the parts of each type; if one type lacks a part of the other, they are different designs. |
| every product has it, counts differ | **core** with the smallest count; a feature `Extra<Part>` adds the difference (`extra_beaters: [Beater; 1]`), selected by the products with more. Never core 2 + feature 3. |
| some products have it, others lack it | a **product feature** (`#[sysml::feature(core = C)]`) selected by exactly the products that have it |
| several such rows, same products, and the sources describe them as one capability | **one** feature holding all of them (scale + scale display = `Weighing`). Same products but different capabilities: separate features. |
| a feature that some product has with one module swapped | a **feature variant** (`#[sysml::feature(variant_of = F, adapt(..))]`) |
| stated for some products, `unstated` for the rest | do not guess: if the sources call it standard or common to the line, **core**; otherwise a feature for the stated products, with `#[sysml::tbd(reason = "...")]` on the feature stating the open question |
| no product is stated to have it | leave it out |
| only a **value** differs (capacity, orbit, color, duty), not the part | an **attribute** on the product (or the variant redefines it on the module), not a variant |
| one product has something that is not a module (a label, an approval mark) | a product-specific part on that product (lint `PL004`, info); anything that is a module goes in a feature, even for one product |

`requires(..)` / `excludes(..)` only when the sources say an option needs or rules out another.

**4. Values.** A value of a module (its power, mass, processor) goes on the module; a variant redefines what differs. A value of one product (its size, capacity, launch date, mission) goes on that product. Every value keeps its `/// Source:` line.

**5. Write and check.** `rsysdsl new <name> --product-line` scaffolds the four layer files; write all four before the first build (they compile together). Then:

```bash
rsysdsl product-matrix --files target/<snake>.sysml --format markdown   # must reproduce PRODUCT_TABLE.md
rsysdsl lint --files target/<snake>.sysml --format markdown            # no PL0xx
rsysdsl view --product-line target/<snake>.sysml                        # layers page, one product at a time
```

Compare the `Products x usages` table with `PRODUCT_TABLE.md` row by row: `core` where every product has it, the feature's name where some do, `-` where a product lacks it, `core -> Variant` where a product has another type. A count row shows as two rows: the core usage (`beaters`, `core` for every product) and the feature's extra usage (`extraBeaters`, the feature's name for the products with more). A cell that differs is a modeling error, not a formatting one: fix the model (or the table, if a source says otherwise).

Mistakes seen in agent runs, all of which compile:

- a component every product has is missing from the core (only some products got it, through a feature);
- a product named by a source's short name, so two products share a name or one is missing;
- a count doubled (core 4 + feature 4 for a product that has 6);
- a variant for every product, including the base type (only the products whose type differs get one);
- a variant for a value difference (a different capacity is an attribute, not a new module);
- a different design made a variant of the common one (it then inherits the parts it does not have: the product "has" both designs' parts); use one feature per design that exclude each other;
- an optional component given to a product the sources do not give it to.

Decisions that come up:

- **Same hardware, different use** (two pump products with the same modules, one sold for drinking water and one for irrigation): give each product its own attributes, e.g. `#[sysml::attr(default = Duty::Irrigation)] pub duty: Duty` with `#[sysml::enum_def] #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)] pub enum Duty { #[default] Potable, Irrigation }` in the modules package (the enum needs `Default`; a flag is `#[sysml::attr(dimensionless, default = true)] pub x: bool`), and the requirements it satisfies. `PL008` compares parts, attribute values and satisfied requirements. Do not invent empty "profile" parts to tell products apart.
- **A capability with no hardware of its own** (frost protection needs the heater that `FeatHeater` brings): a product feature with no parts that `requires(FeatHeater)` and says what it does, best with `#[sysml::perform(protect: ProtectFromFrost)]` (an `#[sysml::action] pub struct ProtectFromFrost;`) or the requirement it satisfies. A feature with no parts and none of those (attribute, `perform`, `satisfy`) is `PL002`; never add a placeholder flag such as `frost_capable = true` just to pass it.
- **Feature or module variant?** A modified version of the same hardware in the same place (a heavier `BaseA` housing replacing `BaseA`, every part of `BaseA` still there) is a module variant picked with `adapt(...)`. A different design in the same place (other parts, some of the base's missing) is not: make one feature per design, exclusive, and drop the usage from the core. Hardware that is added (`ModB`, a work light) is a product feature. A whole option that also swaps a module is a feature variant (`#[sysml::feature(variant_of = FeatA, adapt(...))]`).
- **`excludes` on one side is enough**: `FeatB excludes(FeatA)` already rejects every product with both. `requires` / `excludes` of a feature variant default to its parent's.
- **A module variant must change something**: a redefined attribute or part, or an added one. A variant with neither is `PL006`.
- **`core.` paths on either end**: `from = mod_a.fluid_out, to = core.base_a.aux_in` and `from = core.base_a.fluid_out, to = mod_c.inlet` are both checked; `from` is the plain `Port`, `to` the `Conjugated<Port>`.

```rust
/// The module library: every module once, and named variants of modules.
#[sysml::package(name = "PumpLineModules", layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod pump_line_modules {
    use super::*;

    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct FluidPort {}

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseA {
        #[sysml::attr(budget = "mass", default = 1.0, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub fluid_out: FluidPort,
        #[sysml::port]
        pub aux_in: Conjugated<FluidPort>,
    }

    /// Base A for hot media: a heavier housing.
    #[sysml::module(variant_of = BaseA)]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseAVariantB {
        #[sysml::attr(redefines = "mass", default = 1.3, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseB {
        #[sysml::attr(budget = "mass", default = 2.0, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub inlet: Conjugated<FluidPort>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModA {
        #[sysml::attr(budget = "mass", default = 0.5, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub fluid_out: FluidPort,
    }

    #[sysml::module(variant_of = ModA)]
    #[derive(Debug, Clone, Copy)]
    pub struct ModAVariantX {
        #[sysml::attr(redefines = "mass", default = 0.6, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModB {
        #[sysml::attr(budget = "mass", default = 0.3, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModC {
        #[sysml::attr(budget = "mass", default = 0.2, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

/// The product core: the base modules every product has, wired once.
#[sysml::package(name = "PumpLineCore", layer = "core")]
#[sysml::import("PumpLineModules::*")]
pub mod pump_line_core {
    use super::pump_line_modules::*;
    use super::*;

    #[sysml::product_core]
    #[sysml::connect(from = base_a.fluid_out, to = base_b.inlet)]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpCore {
        #[sysml::part]
        pub base_a: BaseA,
        #[sysml::part]
        pub base_b: BaseB,
    }
}

/// Product features: optional modules and their wiring to the core, written once.
#[sysml::package(name = "PumpLineFeatures", layer = "features")]
#[sysml::import("PumpLineModules::*")]
#[sysml::import("PumpLineCore::*")]
pub mod pump_line_features {
    use super::pump_line_core::*;
    use super::pump_line_modules::*;
    use super::*;

    /// Feat A: auxiliary feed into Base A.
    #[sysml::feature(core = PumpCore)]
    #[sysml::connect(from = mod_a.fluid_out, to = core.base_a.aux_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatA {
        #[sysml::part]
        pub mod_a: ModA,
    }

    /// Feat A with the larger Mod A.
    #[sysml::feature(variant_of = FeatA, adapt(mod_a = ModAVariantX))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatAVariantX {}

    /// Feat B: Mod B and two Mod C (one module, two named usages).
    #[sysml::feature(core = PumpCore, excludes(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {
        #[sysml::part]
        pub mod_b: ModB,
        #[sysml::part]
        pub mod_c_left: ModC,
        #[sysml::part]
        pub mod_c_right: ModC,
    }
}

/// Products: core + product features + the variants they pick (+ product-specific parts).
#[sysml::package(name = "PumpLineProducts", layer = "products")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("PumpLineModules::*")]
#[sysml::import("PumpLineCore::*")]
#[sysml::import("PumpLineFeatures::*")]
pub mod pump_line_products {
    use super::pump_line_core::*;
    use super::pump_line_features::*;
    use super::pump_line_modules::*;
    use super::*;

    /// A product-specific part: the regulatory approval sticker only Product A carries.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct ApprovalSticker {
        #[sysml::attr(budget = "mass", default = 0.001, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::product(core = PumpCore, features(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductA {
        #[sysml::part]
        pub approval_sticker: ApprovalSticker,
    }

    #[sysml::product(core = PumpCore, features(FeatB), adapt(base_a = BaseAVariantB))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductB {}

    #[sysml::product(core = PumpCore, features(FeatAVariantX))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductC {}
}
```

---

## Pattern 12: Behavior That Runs (timers, actions, laws)

**When to use it:** the source says what the system *does* in a mode ("on entry the pump stops", "after 90 s give up"), lists steps, or gives a formula for a rate of change. One definition is both the SysML and the code of the simulation, so a sim crate never repeats it by hand.

| You want | Write | SysML |
| --- | --- | --- |
| steps | `#[sysml::action] pub fn stop(pump: &mut Pump) { pump.on = false; }` | `action def` with `assign`, `if`, `while`, `for`, `send`, and calls of other actions |
| a step that sets a value with a unit | `tank.level = tank.level + Quantity::new(0.5, "m");` | `assign tank.level := tank.level + 0.5 [m];` |
| on entering / while in / on leaving a state | `#[sysml::entry(stop(subject))]`, `#[sysml::during(..)]`, `#[sysml::exit(..)]` on the variant | `entry` / `do` / `exit action` |
| on a transition | `effect = heat(subject, event.wanted)` | `do action` of the transition |
| after a time | `after = subject.longest_heating` (in the unit of the attribute) or `after = 60` (seconds) | `accept after` |
| when something becomes true | `when = subject.temperature >= subject.target` | `accept when` |
| a law of physics | `#[sysml::calc(rate_of = Kettle::temperature)] pub fn warming(kettle: &Kettle, ..) -> f64` | `calc def` with `@LawMetadata::RateOf` |

**Units are converted.** `oven.remaining_s + oven.program_min` is a number of seconds in Rust, as in SysML: the right side of
`+`, `-`, a comparison, `=`, `+=`, `min` / `max`, the `else` of an `if`, and what an `after` or a law gives go into the unit of the
left side, and the SysML text stays as you wrote it. The unit comes from the attribute. A parameter that is a plain `f64`
has none (it is taken to be in the unit it is used with), so pass the part (`oven: &Oven`), not its number.

**A wait is a state.** An action runs to its end without time passing, so `async` and "wait for" inside an action are compile errors: split the sequence at the wait, and give the waiting its own state with `on =`, `after =` or `when =`.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
#[sysml::package(name = "KettleModel")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kettle_model {
    use super::*;

    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct StartPressed {
        #[sysml::attr(unit = "K")]
        pub wanted: f64,
    }

    /// Tells the display that the water is ready.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Ready {
        #[sysml::attr(unit = "K")]
        pub temperature: f64,
    }

    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    #[sysml::exhibit(name = "mode", state = KettleMode)]
    pub struct Kettle {
        #[sysml::attr(default = 293.0, unit = "K")]
        pub temperature: f64,
        #[sysml::attr(default = 373.0, unit = "K")]
        pub target: f64,
        #[sysml::attr(default = 0.0, unit = "W")]
        pub heater_power: f64,
        #[sysml::attr(default = 4200.0, unit = "J/K")]
        pub heat_capacity: f64,
        #[sysml::attr(default = 300.0, unit = "s")]
        pub longest_heating: f64,
    }

    /// How fast the water warms, in K/s. The simulator integrates it.
    #[sysml::calc(rate_of = Kettle::temperature)]
    pub fn warming(kettle: &Kettle, losses: f64) -> f64 {
        (kettle.heater_power - losses) / kettle.heat_capacity
    }

    #[sysml::action]
    pub fn heat(kettle: &mut Kettle, wanted: f64) {
        kettle.target = wanted;
        kettle.heater_power = 2000.0;
    }

    #[sysml::action]
    pub fn stop(kettle: &mut Kettle) {
        kettle.heater_power = 0.0;
    }

    /// An action may send events; who receives them is a parameter.
    #[sysml::action]
    pub fn announce(kettle: &mut Kettle, display: &mut (impl Receives<Ready> + ?Sized)) {
        if kettle.temperature >= kettle.target {
            display.send(Ready {
                temperature: kettle.temperature,
            });
        }
    }

    #[sysml::state(subject = Kettle)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum KettleMode {
        #[sysml::initial]
        #[sysml::entry(stop(subject))]
        #[sysml::transition(on = StartPressed, effect = heat(subject, event.wanted), to = Heating)]
        Off,
        #[sysml::exit(stop(subject))]
        #[sysml::transition(when = subject.temperature >= subject.target, to = Off)]
        #[sysml::transition(after = subject.longest_heating, to = Fault)]
        Heating,
        Fault,
    }
}
```

**Running it** (tests or a separate sim crate):

```rust
let mut mode = Machine::<KettleMode>::start(0.0, &mut kettle); // runs the entry action
mode.dispatch(now, &StartPressed { wanted: 333.0 }, &mut kettle); // an event: guard, exit, effect, entry
warming_step(&mut kettle, losses, dt_s); // generated from the law: kettle.temperature moves on by dt_s
mode.advance(now, &mut kettle); // time: `after`, `when` and the `during` action
mode.deadline_s(&kettle); // when the next `after` is due, for an event-driven simulator
```

- `dispatch_with` / `step_with` (Pattern 4) only choose the next state; they run no action. Use them to explore all states, and `Machine` to simulate.
- **A state takes one `entry`, one `during` and one `exit`, a transition one `effect`.** When a state switches several parts, write one action that does it all (`start_washing(subject)`).
- An action function `heat_water` is `HeatWater` in the model, so it cannot share the package with an action struct of that name. Name it after what it switches: `start_heating`, `open_valve`.
- The time of an `after` is a plain `f64` with `unit = "s"`. On a `Quantity` field add `ty = "ISQ::DurationValue"`, or the strict audit refuses it (`A 'after' trigger argument must conform to ISQ::DurationValue`).
- `Default::default()` of a part starts every attribute at the value the model states, and an open one (`tbd_value`) at NaN. So does a formula over other attributes (`expr = "dryMass + fuelMass"`), but a whole number at 0: Rust does not compute it. A test sets those it needs before the run.
- `during` runs at each `advance`, so it must give the same result when run twice (set a value, do not add to it).
- If `after` is due but its guard is false, the guard is asked again at each `advance`. Strict SysML would ask only once.
- `rustc` rejects a missing state, an event of the wrong type, an action that is not modeled, a law of an unknown field, and `after` on a plain number in a unit other than `s`.
- An action sets plain fields (`f64`, `bool`, integers, modeled enums). Setting a `Quantity` field is not supported: make a field that changes a plain `f64` with a `unit`.

---

## Pattern 13: Flows With Contents, Bindings, Nested Definitions

| SysML | Rust |
| --- | --- |
| `flow def Stream { attribute period; }` | `#[sysml::flow_def] pub struct Stream { .. }` |
| `flow frames : Stream of Image from a.x to b.x { :>> period = 0.04 [s]; }` | on the owning part: `#[sysml::flows(name = "frames", flow = Stream, of = Image, from = a.x, to = b.x, set(period = 0.04 [s]))]` |
| `bind camera.supply = screen.supply;` | `#[sysml::bind(camera.supply = screen.supply)]` |
| `allocate` / `satisfy` / `flow` in a package | the same attributes on the package module |
| `attribute def` / `enum def` inside a part | `#[sysml::attribute_def(inline)]` / `#[sysml::enum_def(inline)]`, then `#[sysml::nested(Mode, Lens)]` on the part |
| any other definition inside a part (`part def Lamp { part def Bulb; }`) | beside it, with both names: `LampBulb`; `lift` does this and all references follow |
| a package-level part (`part rig : Rig { .. }`) | `#[sysml::part(usage)]` on a struct that specializes `Rig` |
| a package-level value | `#[sysml::attr(unit = "s")] pub const MAX_EXPOSURE: f64 = 0.5;` |
| `public import Lib::*;` | `#[sysml::import("public Lib::*")]` (imports are private otherwise) |

`rustc` checks the paths, that a flow carries the item its ends have, and that both sides of a `bind` have one type. A complete compiled example: [`crates/sysml-dsl/tests/structure.rs`](../../../../crates/sysml-dsl/tests/structure.rs).

### The same details as SysML

A SysML usage can say more than its type: values, attributes of its own, how many. These forms are for a
model that already says so (`rsysdsl lift` writes them). In a new model a type of its own is easier to read.

**`set(..)` and `attrs(..)`** stand for the `{ .. }` of a usage. `set(speed = 5.0)` gives a value to an attribute that the type
has (`rustc` checks the name, the type and the unit); `attrs(peak(ty = "Real", unit = "A"))` adds one that Rust has no field for. Both work in
`attr`, `port`, `part`, `connect`, `flows`, `requirement_ref` and `specification`, and `set` also in `metadata` and `satisfy`.

| SysML | Rust |
| --- | --- |
| `port :>> eth { :>> speed = 5.0; }` | `#[sysml::port(redefines = "eth", set(speed = 5.0))]` |
| `port :>> gate : Fast;` / `port third :> other;` | `retyped` / `subsets = "other", inherited_type` in `#[sysml::port(..)]` |
| `out item b[2] : Stone;` in a port | `#[sysml::out(mult = "2")]`; in a part `#[sysml::item(direction = "out", mult = "2")]` |
| `in attribute torque : Real;` | `#[sysml::attr(direction = "in")]` |
| `connection d : Drive connect one ::> a to two ::> b;` | `#[sysml::connect(name = "d", connection = Drive, from = a, to = b, from_end = "one", to_end = "two")]` |
| `connection connect (a, b, c);` | `#[sysml::connect(from = a, to = b, end(c))]`, with a name `end(three = c)` |
| `abstract connection links : Drive[0..*];` | `#[sysml::connect(name = "links", connection = Drive, abstract, no_ends, mult = "[0..*]")]` |
| `metadata def Risk { attribute level : Real; }` | `#[sysml::metadata_def] pub struct Risk { .. }` |
| `@Risk { level = 2.0; }` in a part | `#[sysml::metadata(Risk, set(level = 2.0))]` on the part; one from a library by name: `metadata("ModelingMetadata::Rationale", ..)` |
| `view def Table;` / `view wheels : Table;` | `#[sysml::view(def)]` / `#[sysml::view(name = "wheels", ty = Table)]` on a struct |
| `calc ln : Log;` | `#[sysml::calc(usage, name = "ln", ty = "Log")]` |
| `perform action turn[2] : Turn { in speed = 1.5; }` | `#[sysml::perform(turn: Turn, mult = "2", with(speed = 1.5))]` |
| `perform action blink { first start; then ..; then done; }` | `#[sysml::perform(blink, steps = Blink)]`, the steps in a struct or a function with `#[sysml::action(inline)]` |
| steps in no order; no `first start;` or `then done;` | `#[sysml::step(rest, unordered)]`; `no_start`, `no_done` |
| `requirement light : MaxMass { .. }` in a part or a requirement | `#[sysml::requirement_ref(name = "light", id = "R-1")] pub light: MaxMass`; without a definition `#[sysml::specification(inline, ..)]` |
| `satisfy requirement heavy : MaxMass by box { :>> limit = 2.5; }` | in a part `#[sysml::satisfy(MaxMass, name = "heavy", set(limit = 2.5))]`, in a package `#[sysml::satisfy(requirement = "MaxMass", typed, by = "box", set(limit = 2.5))]` |
| a unit that the model defines (`attribute parsec : Real;`) | `unit = "parsec", model_unit` in `attr` |

A complete compiled example: the `rover` module in [`crates/sysml-dsl/tests/structure.rs`](../../../../crates/sysml-dsl/tests/structure.rs). Every form at once, as SysML: the
models in [`crates/sysml-lift/tests/models`](../../../../crates/sysml-lift/tests/models), which `structure_roundtrip.rs` takes to Rust and back.

### What `lift` still reports

`rsysdsl lift` drops nothing without a word. Two lists say what is missing:

- `unsupported`: SysML that is not read. `dependency` other than a refinement, `assert constraint` in a part, a state or a succession in a part that
  only declares it, a flow in the body of an interface or a connection, `occurrence` and `individual` usages, an action that a package declares as a usage, `in x : T;` without a keyword in a port, one connection end alone, and small words the
  model has no place for (`derived`, `constant`, `protected`, `abstract` of a part usage, `<shortName>` of a part, ...).
- `rust_dropped`: read, but not written in Rust. What Rust cannot run stays out: a state machine with states inside states or with parallel
  states, an action body without an order. So do two definitions whose names become one Rust name, and TBDs of one attribute with different owners.
