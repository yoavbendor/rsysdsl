# `rsysdsl` reference by topic

One `## topic` per question. Agents fetch a single topic (for example through the modeling
loop's `rsysdsl_reference` tool) instead of reading this whole file. Every example compiles
inside the layer named in its first comment.

## skeleton

Build the architecture first, as Rust that compiles, before any number goes in.

1. Write every package with its real structure: abstract bases, `specializes`, part usages
   (with `mult` for counts), ports, interfaces, connections, and requirement shells.
2. Declare every attribute where it belongs, but with `tbd_value = "skeleton: <what the value is>"`
   instead of a number. A child that will hold its own value redefines the base's attribute,
   also as a TBD.
3. Run the check. rustc proves each `specializes` and `redefines` names a real ancestor and
   attribute. The strict audit and lint find duplicate shapes, copied or repeated attributes,
   orphans, and counts stored as numbers. Fix those while the files are small.
4. Fill: replace each `tbd_value` with `default = <n>, unit = "<u>"` plus its `/// Source:`
   line, one package file at a time. Keep a TBD (with the reason) where the source gives no value.

```rust
// layer: Subsystems (skeleton)
/// Shared pump platform. Each model holds its own dry mass.
#[sysml::part(abstract)]
#[derive(Debug, Clone, Copy)]
pub struct PumpPlatform {
    #[sysml::attr(unit = "kg", tbd_value = "skeleton: dry mass, varies by model")]
    pub dry_mass: Quantity<f64>,
    #[sysml::part(mult = "2")]
    pub inlet_valve: [InletValve; 2],
}

/// P40, a model of the pump platform.
#[sysml::part]
#[sysml::specializes(PumpPlatform)]
#[derive(Debug, Clone, Copy)]
pub struct P40 {
    #[sysml::attr(redefines = "dryMass", unit = "kg", tbd_value = "skeleton: P40 value")]
    pub dry_mass: Quantity<f64>,
}
```

## override

Shared structure goes on an abstract base; children specialize it and redefine values.
Never copy or rename an inherited attribute (`renamed_inherited_attribute`), and never
declare the same attribute separately on siblings (`repeated_sibling_attribute`).

- `#[sysml::part(abstract)]` on the base, `#[sysml::specializes(Base)]` on each child.
- `redefines` takes the SysML (camelCase) name of the inherited attribute:
  `redefines = "dryMass"`, not `"dry_mass"`.
- The Rust field keeps its snake_case name. Give it the unit (and a value or a TBD) again.
- A base value that differs per child is a TBD on the base ("varies by model") and a value on
  each child.

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
// layer: Subsystems (filled)
#[sysml::part]
#[sysml::specializes(PumpPlatform)]
#[derive(Debug, Clone, Copy)]
pub struct P40 {
    /// Source: P-series datasheet (rev C) › Model P40 (line 9): "dry mass of 42.5 lb" (42.5 lb = 19.278 kg)
    #[sysml::attr(redefines = "dryMass", default = 19.278, unit = "kg")]
    pub dry_mass: Quantity<f64>,
}
```

## multiplicity

A count of identical parts is a multiplicity on the part usage, never a `*_count` attribute
beside one usage (`count_attribute_instead_of_multiplicity`).

```rust
// layer: Subsystems
/// Multistage pump head.
#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct PumpHead {
    /// Source: P-series datasheet (rev C) › Hydraulics (line 4): "each head stacks five impeller stages"
    #[sysml::part(mult = "5")]
    pub impeller: [Impeller; 5],
}
```

- Fixed count: `mult = "5"` with a Rust array `[T; 5]`. Emitted as `part impeller[5] : Impeller`.
- Put the `/// Source:` line of the count on the usage.

## tbd

A gap in the source is a TBD with a reason, never an invented number. Each is emitted as
`@TBD` and listed by `rsysdsl tbd`.

- Value not given: `#[sysml::attr(unit = "kg", tbd_value = "dry mass not stated in the sources read")]`
- Unit not given: `#[sysml::attr(default = 3.0, tbd_unit = "source gives 3.0 without a unit")]`
- A whole element open: `#[sysml::tbd(reason = "...", resolve_by = "preliminary")]` on the struct.
- A link whose protocol is open: `#[sysml::connect(tbd = "reason", interface = ..., name = "...", from = a.p, to = b.q)]`
- `tbd_value` and `default` together are a compile error: pick one.

## source

Every attribute that states a value, every requirement and every multiplicity count carries
its source. Packages scaffolded with `rsysdsl new --split` set `require_source`, which turns
a missing `Source:` into a compile error on that line.

- Attribute: `/// Source: <Doc title> › <Section> › <Subsection> (line N): "<verbatim quote containing the number>"`
- Requirement: `#[sysml::rationale("Source: <Doc title> › <Section> (line N): <the shall sentence>")]`
- Copy the path exactly as `docmem read` prints it after `Source:`, including any
  parenthesised part of the title, such as "P-series datasheet (rev C)".
- A converted value keeps the original in the doc line: `(42.5 lb = 19.278 kg)`.

## units

Numeric attributes need exactly one of:

- `unit = "<SI symbol>"`: `"kg"`, `"m"`, `"s"`, `"N"`, `"W"`, `"Pa"`, `"m/s"`, `"m^3"`, `"K"`
- `dimensionless`: counts, ratios, indices, flags (`#[sysml::attr(default = 44.0, dimensionless)]`)
- `tbd_unit = "<reason>"`: the source gives no unit
- `custom_unit = "<reason>"` with `unit = "..."`: a unit defined in your model or a library

Convert to SI and keep the original in the `Source:` line. Add `#[sysml::import("SI::*")]` to
a package that uses units.

## requirement

*Example values: never copy into a model; use `tbd_value` unless your source gives the value.*

```rust
// layer: Requirements
/// Inlet pressure is limited to 6 bar to protect the seals.
#[sysml::requirement(id = "PUMP-REQ-001")]
#[sysml::rationale("Source: P-series datasheet (rev C) › Operating limits (line 25): The inlet pressure shall not exceed 6 bar, to protect the shaft seals.")]
#[sysml::require_constraint(inlet_pressure <= max_inlet_pressure)]
#[derive(Debug, Clone, Copy)]
pub struct InletPressureLimit {
    /// Source: P-series datasheet (rev C) › Operating limits (line 25): "shall not exceed 6 bar" (6 bar = 600000 Pa)
    #[sysml::attr(default = 600000.0, unit = "Pa")]
    pub max_inlet_pressure: Quantity<f64>,
    /// EVIDENCE: measured by a test; no default.
    #[sysml::attr(unit = "Pa", evidence)]
    pub inlet_pressure: Quantity<f64>,
}
```

- One requirement per stated limit, each with its source sentence.
- The part that realizes it carries `#[sysml::satisfy(req = InletPressureLimit, id = "PUMP-REQ-001")]`.
- A limit the source does not give is `tbd_value = "reason"`; the measured side is `evidence`.

## connect

Ports and interfaces live in the Types layer; parts use them; the context wires them.

```rust
// layer: Types
#[sysml::port]
#[derive(Debug, Clone, Copy, Default)]
pub struct PowerPort {
    #[sysml::out_item]
    pub power: ElectricalPower,
}

#[sysml::interface]
pub struct PowerLink {
    #[sysml::end]
    pub source: PowerPort,
    #[sysml::end]
    pub sink: Conjugated<PowerPort>,
}

// layer: Context
#[sysml::part]
#[sysml::connect(interface = PowerLink, name = "batteryToMotor", from = battery.power_out, to = motor.power_in)]
#[derive(Debug, Clone, Copy)]
pub struct PumpStation {
    #[sysml::part]
    pub battery: BatteryBank,
    #[sysml::part]
    pub motor: ElectricMotor,
}
```

- The receiving port is `Conjugated<PowerPort>`.
- To wire one element of a multiplicity usage (`pub motor: [ElectricMotor; 2]`), index it:
  `from = motor[0].power_out`. SysML connects the usage `motor`; the index only satisfies rustc.
- Packages that use types need both `#[sysml::import("<Pkg>Types::*")]` and `use super::types::*;`.
- With 3 or more interfaces, give them an abstract parent interface to keep lint clean.

## instances

Concrete products (one serial unit, one delivered build) are parts that specialize their class
and reuse the shared definitions; their own facts go on them.

- Variants (`P20`, `P40`) specialize the abstract platform (`PumpPlatform`); a serial unit
  (`UnitSn1042`) specializes the variant it is built as and inherits its head, motor and valves
  instead of declaring its own.
- A fact about one unit only (its field failure, its commissioning date) goes on that unit's part,
  not on the shared component definition.
- One top-level context part composes the instances.
- Components every variant has go on the abstract platform as part usages, declared once, even
  when the page about one variant does not repeat them (unstated is not absent). A variant whose
  count differs redefines the inherited usage. Declaring the same part usage separately in every
  variant is the lint warning `repeated_sibling_part`.

```rust
// layer: Subsystems (skeleton)
/// Shared pump platform: every model has a controller and two to four inlet valves.
#[sysml::part(abstract)]
#[derive(Debug, Clone, Copy)]
pub struct PumpPlatform {
    #[sysml::part]
    pub controller: Controller,
    #[sysml::part(mult = "2..4")]
    pub inlet_valve: [InletValve; 2],
}

/// P60, the large model: four inlet valves instead of two.
#[sysml::part]
#[sysml::specializes(PumpPlatform)]
#[derive(Debug, Clone, Copy)]
pub struct P60 {
    #[sysml::part(redefines = "inletValve", mult = "4")]
    pub inlet_valve: [InletValve; 4],
}
```

## variation

A product line can also be stated as a SysML variation: one enum that lists every variant of the
abstract platform. The variants stay parts that specialize the platform; the variation adds the
choice between them, which `rsysdsl trade-study` and `rsysdsl refute` explore.

- `#[sysml::variation(of = Platform)]` on an enum, one entry per variant (`Small(P20)`); rustc checks
  that each entry specializes the platform.
- A usage typed by the platform with `#[sysml::part(variation = TheEnum)]` is one configuration's
  choice, for example in the top-level context beside the instances.

```rust
// layer: Subsystems
/// The pump product line as a SysML variation: every model is one choice of the platform.
#[sysml::variation(of = PumpPlatform)]
#[derive(Debug, Clone, Copy)]
pub enum PumpModel {
    Small(P20),
    Large(P60),
}

// layer: Context
#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct PumpLineContext {
    #[sysml::part]
    pub p20: P20,
    #[sysml::part]
    pub p60: P60,
    /// The model chosen for one configuration (a variation usage).
    #[sysml::part(variation = PumpModel)]
    pub selected: PumpPlatform,
}
```
