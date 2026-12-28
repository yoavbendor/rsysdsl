# Structure: shared parts, variants, counts, wires

**Declare once, override, never copy.** What several parts share goes on an abstract part; each one specializes it
and redefines the value that differs.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "FanStructure")]
#[sysml::import("SI::*")]
pub mod fan_structure {
    use super::*;

    #[sysml::part]
    pub struct Blade {}

    /// What every model has, declared once.
    #[sysml::part(abstract)]
    pub struct FanPlatform {
        #[sysml::attr(unit = "kg", tbd_value = "varies by model")]
        pub dry_mass: Quantity<f64>,
        /// Source: Fan sheet › Rotor (line 4): "three to five blades"
        #[sysml::part(mult = "3..5")]
        pub blade: [Blade; 3],
    }

    #[sysml::part]
    #[sysml::specializes(FanPlatform)]
    pub struct F20 {
        /// Source: Fan sheet › F20 (line 9): "dry mass of 2.1 kg"
        #[sysml::attr(redefines, default = 2.1, unit = "kg")]
        pub dry_mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(FanPlatform)]
    pub struct F40 {
        /// Source: Fan sheet › F40 (line 14): "dry mass of 4.3 kg"
        #[sysml::attr(redefines, default = 4.3, unit = "kg")]
        pub dry_mass: Quantity<f64>,
        /// Source: Fan sheet › F40 (line 15): "five blades"
        #[sysml::part(redefines = "blade", mult = "5")]
        pub blade: [Blade; 5],
    }
}
```

- A bare `redefines` takes the name of the Rust field. With another field name write `redefines = "dryMass"` (the
  SysML name, camelCase).
- **A count is a multiplicity**, never a `*_count` attribute: `pub blade: [Blade; 5]`. A range goes on the shared
  part (`mult = "3..5"`), the exact count on the variant.
- A part every variant has goes once on the abstract part, also when the page about one variant does not repeat it.
- One unit with a serial number specializes the variant it is built as; a fact about that unit alone goes on it.
- An inherited port that a `connect` uses is declared again with `#[sysml::port(redefines)]`.
- To wire one of several parts, index it: `from = motor[0].power_out`.
- With three or more interfaces, give them one parent: `#[sysml::interface(abstract)] pub struct Channel {}` and
  `#[sysml::specializes(Channel)]` on each.
- A connection whose protocol is open: `#[sysml::connect(tbd = "reason", name = "x", from = a.p, to = b.q)]`.
- `rsysdsl elevate --files target/<name>.sysml --format markdown` finds parts that share fields and writes the
  abstract part for you.
- Several products from shared modules: read `product-lines.md` instead.
