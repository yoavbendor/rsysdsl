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
/// Shared Type VII hull. Each boat holds its own displacement.
#[sysml::part(abstract)]
#[derive(Debug, Clone, Copy)]
pub struct TypeViiBoat {
    #[sysml::attr(unit = "kg", tbd_value = "skeleton: surfaced displacement, varies by boat")]
    pub surface_displacement: Quantity<f64>,
    #[sysml::part(mult = "4")]
    pub bow_tube: [TorpedoTube; 4],
}

/// U-96, a Type VIIC boat.
#[sysml::part]
#[sysml::specializes(TypeViiBoat)]
#[derive(Debug, Clone, Copy)]
pub struct U96 {
    #[sysml::attr(redefines = "surfaceDisplacement", unit = "kg", tbd_value = "skeleton: U-96 value")]
    pub surface_displacement: Quantity<f64>,
}
```

## override

Shared structure goes on an abstract base; children specialize it and redefine values.
Never copy or rename an inherited attribute (`renamed_inherited_attribute`), and never
declare the same attribute separately on siblings (`repeated_sibling_attribute`).

- `#[sysml::part(abstract)]` on the base, `#[sysml::specializes(Base)]` on each child.
- `redefines` takes the SysML (camelCase) name of the inherited attribute:
  `redefines = "surfaceDisplacement"`, not `"surface_displacement"`.
- The Rust field keeps its snake_case name. Give it the unit (and a value or a TBD) again.
- A base value that differs per child is a TBD on the base ("varies by boat") and a value on
  each child.

```rust
// layer: Subsystems (filled)
#[sysml::part]
#[sysml::specializes(TypeViiBoat)]
#[derive(Debug, Clone, Copy)]
pub struct U96 {
    /// Source: German submarine U-96 (1940) › Design (line 9): "displacement of 769 t when at the surface" (769 t = 769000 kg)
    #[sysml::attr(redefines = "surfaceDisplacement", default = 769000.0, unit = "kg")]
    pub surface_displacement: Quantity<f64>,
}
```

## multiplicity

A count of identical parts is a multiplicity on the part usage, never a `*_count` attribute
beside one usage (`count_attribute_instead_of_multiplicity`).

```rust
// layer: Subsystems
/// S-IC first stage.
#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct SIcStage {
    /// Source: Saturn V › S-IC first stage (line 4): "powered by five F-1 engines"
    #[sysml::part(mult = "5")]
    pub f1_engine: [F1Engine; 5],
}
```

- Fixed count: `mult = "5"` with a Rust array `[T; 5]`. Emitted as `part f1Engine[5] : F1Engine`.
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
  parenthesised part of the title, such as "German submarine U-96 (1940)".
- A converted value keeps the original in the doc line: `(769 t = 769000 kg)`.

## units

Numeric attributes need exactly one of:

- `unit = "<SI symbol>"`: `"kg"`, `"m"`, `"s"`, `"N"`, `"W"`, `"Pa"`, `"m/s"`, `"m^3"`, `"K"`
- `dimensionless`: counts, ratios, indices, flags (`#[sysml::attr(default = 44.0, dimensionless)]`)
- `tbd_unit = "<reason>"`: the source gives no unit
- `custom_unit = "<reason>"` with `unit = "..."`: a unit defined in your model or a library

Convert to SI and keep the original in the `Source:` line. Add `#[sysml::import("SI::*")]` to
a package that uses units.

## requirement

```rust
// layer: Requirements
/// Snorkel use is limited to 6 kn to avoid breaking the tube.
#[sysml::requirement(id = "UBOAT-REQ-001")]
#[sysml::rationale("Source: Submarine snorkel › Operational limitations (line 25): U-boats with their snorkels raised were limited to six knots to avoid damaging or breaking the tube.")]
#[sysml::require_constraint(snorkel_speed <= max_snorkel_speed)]
#[derive(Debug, Clone, Copy)]
pub struct SnorkelSpeedLimit {
    /// Source: Submarine snorkel › Operational limitations (line 25): "limited to six knots" (6 kn = 3.0867 m/s)
    #[sysml::attr(default = 3.0867, unit = "m/s")]
    pub max_snorkel_speed: Quantity<f64>,
    /// EVIDENCE: measured by a test; no default.
    #[sysml::attr(unit = "m/s", evidence)]
    pub snorkel_speed: Quantity<f64>,
}
```

- One requirement per stated limit, each with its source sentence.
- The part that realizes it carries `#[sysml::satisfy(req = SnorkelSpeedLimit, id = "UBOAT-REQ-001")]`.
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
pub struct BoatSystem {
    #[sysml::part]
    pub battery: BatteryBank,
    #[sysml::part]
    pub motor: ElectricMotor,
}
```

- The receiving port is `Conjugated<PowerPort>`.
- To wire one element of a multiplicity usage (`pub diesel: [DieselEngine; 2]`), index it:
  `from = diesel[0].power_out`. SysML connects the usage `diesel`; the index only satisfies rustc.
- Packages that use types need both `#[sysml::import("<Pkg>Types::*")]` and `use super::types::*;`.
- With 3 or more interfaces, give them an abstract parent interface to keep lint clean.

## instances

Concrete products (one boat, one mission) are parts that specialize the class and reuse the
shared definitions; their own facts go on them.

- `U47` specializes `TypeViiB`; `U96` specializes `TypeViiC`; both inherit the hull, engines and
  torpedo tubes from `TypeViiBoat` instead of declaring their own.
- `Apollo11` and `Apollo13` specialize an abstract `ApolloMission` that holds the shared Saturn V,
  CSM, LM and AGC usages; Apollo 13's oxygen-tank failure goes on `Apollo13`, not on the tank.
- One top-level context part composes the instances.
