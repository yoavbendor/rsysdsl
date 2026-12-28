# Write a model with `rsysdsl`: the short guide

You write Rust; `rsysdsl` checks it and turns it into SysML. This page is all you need to start. **Then read one topic
page when you reach that topic, not before.**

## The loop

```bash
rsysdsl new <name>     # makes ~/my_sys/<name>, a small model that works; never write inside rsysdsl/examples/
rsysdsl check          # in that folder, after EVERY edit: problems, each with a `fix:` line
cargo test             # at the end
```

Work in small steps: parts and ports, then wires, then requirements, then behaviour. Repair what `check` says before you
add more. Edit only `src/*.rs`, never a `.sysml` file.

## Rules

1. **Never invent a number, a unit or a requirement.** Not in the source? `tbd_value = "reason"` instead of `default`.
2. **Every number has a unit**: `unit = "W"`, or `dimensionless`, or `tbd_unit = "reason"`. SI units, in ASCII: `s m kg N W V A
   K Hz Pa J m/s N*m J/(kg*K)`. Convert in place: `default = 6.0 * BAR, unit = "Pa"` (also `WH KW MM KM_H LB PSI MS MIN HOUR DEG
   MHZ` and more).
3. **Every value has its source** above it: `/// Source: <Doc> › <Section> (line N): "<quote>"`; a requirement has
   `#[sysml::rationale("Source: ...")]`. No `"` inside the quote.
4. **Only annotated items** inside a `#[sysml::package]`: no plain `fn`, `impl`, `struct` or `enum`.
5. **Five equal parts are `[Impeller; 5]`**, not an attribute `impeller_count`.
6. **Keep the last line `sysml_checks!(build_model);`.** It is all the checking code a model needs. Without it the model
   counts as unchecked: runs warn and pages carry a watermark.

## The shape of a model

`rsysdsl new` writes four packages (with `--split`, four files). Keep them and replace what is in them:

```rust
#[sysml::package(name = "DemoTypes")] // 1. What flows, and through which ports
#[sysml::import("SI::*")]
pub mod types {
    use super::*;

    #[sysml::item]
    pub struct Water {}

    #[sysml::port]
    pub struct WaterPort {
        #[sysml::out_item]
        pub water: Water,
    }

    #[sysml::interface]
    pub struct Pipe {
        #[sysml::end]
        pub from: WaterPort,
        #[sysml::end]
        pub to: Conjugated<WaterPort>, // the receiving side
    }
}

#[sysml::package(name = "DemoRequirements")] // 2. What it must do
#[sysml::import("SI::*")]
#[sysml::import("ModelingMetadata::*")]
pub mod requirements {
    use super::*;

    #[sysml::requirement(id = "REQ-001")]
    #[sysml::rationale("Source: Spec › Flow (line 4): shall deliver at least 2 kg/s")]
    #[sysml::require_constraint(flow >= min_flow)]
    pub struct EnoughWater {
        #[sysml::attr(default = 2.0, unit = "kg/s")]
        pub min_flow: Quantity<f64>,
        #[sysml::attr(unit = "kg/s", evidence)] // the measured side: no value
        pub flow: Quantity<f64>,
    }
}

#[sysml::package(name = "DemoSubsystems")] // 3. The parts
#[sysml::import("SI::*")]
#[sysml::import("DemoTypes::*")]
pub mod subsystems {
    use super::requirements::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::satisfy(req = EnoughWater, id = "REQ-001", bind(flow = self.rated_flow))]
    pub struct Pump {
        /// Source: Pump sheet › Data (line 2): "rated flow 2.5 kg/s"
        #[sysml::attr(default = 2.5, unit = "kg/s")]
        pub rated_flow: Quantity<f64>,
        #[sysml::port]
        pub outlet: WaterPort,
    }

    #[sysml::part]
    pub struct Tank {
        #[sysml::port]
        pub inlet: Conjugated<WaterPort>,
    }
}

#[sysml::package(name = "DemoContext")] // 4. One part that holds and wires all others
#[sysml::import("DemoTypes::*")]
#[sysml::import("DemoSubsystems::*")]
pub mod context {
    use super::subsystems::*;
    use super::types::*;
    use super::*;

    #[sysml::part]
    #[sysml::connect(interface = Pipe, name = "feed", from = pump.outlet, to = tank.inlet)]
    pub struct DemoSystem {
        #[sysml::part]
        pub pump: Pump,
        #[sysml::part]
        pub tank: Tank,
    }
}
```

## Topic pages

In [`topics/`](topics/), one page each, with an example that compiles.

| Read | When |
| --- | --- |
| [`structure.md`](topics/structure.md) | parts share fields, variants, counts, more wires |
| [`power.md`](topics/power.md) | batteries, supplies, loads, a power or mass budget |
| [`mechanics.md`](topics/mechanics.md) | motors, gears, pumps, fluids, heat, formulas |
| [`communication.md`](topics/communication.md) | sensors, commands, buses; Ethernet networks |
| [`requirements.md`](topics/requirements.md) | requirements, tests, rules without numbers |
| [`behaviour.md`](topics/behaviour.md) | what parts do, modes, events, faults |
| [`simulation.md`](topics/simulation.md) | the model shall run |
| [`software.md`](topics/software.md) | programs, tasks, computers |
| [`safety.md`](topics/safety.md) | hazards, safe states, failure modes |
| [`product-lines.md`](topics/product-lines.md) | several products from shared modules: **before you write any Rust** |
| [`fixes.md`](topics/fixes.md) | a message whose `fix:` line did not help |

Model a part with a ready base (`BatteryPack`, `ElectricMotor`, `SensorBase`, ...) where a topic page lists one.

**Done means:** `rsysdsl check` and `cargo test` pass, every requirement has a real link (the `Readiness:` line), every gap has
a `tbd` with its reason, and you went over the model once more for what the system does (`behaviour.md`).
