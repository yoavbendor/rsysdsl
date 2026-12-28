# Power: sources, converters, loads, budgets

Add `use sysml_std::prelude::*;` and specialize these instead of inventing your own:

| You have | Specialize | Its ports |
| --- | --- | --- |
| a battery | `BatteryPack` | `power_out`, `charge_in`, `bms_bus` |
| the wall socket | `AcMainsSupply` | `power_out` |
| another source | `PowerSource` | `power_out` |
| a supply, a charger, a DC converter | `AcDcPowerSupply`, `BatteryCharger`, `PowerConverter` | `power_in`, `power_out` |
| a switch, a motor inverter | `PowerSwitchStage`, `ThreePhaseInverter` | the same, and `cmd_in` |
| a heater, any other load | `ResistiveHeater`, `ElectricalLoad` | `power_in` |

Each has `mass`, `rated_power`, `efficiency` and `waste_heat`. The wire is `ElectricalLink`, from `power_out` to
`power_in`.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "CoolerPower")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdPower::*")]
pub mod cooler_power {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::requirement(id = "PWR-001")]
    #[sysml::rationale("Source: Cooler sheet › Limits (line 7): draws at most 60 W")]
    #[sysml::require_constraint(total_power <= max_power)]
    pub struct PowerLimit {
        #[sysml::attr(default = 60.0, unit = "W")]
        pub max_power: Quantity<f64>,
        #[sysml::attr(unit = "W", evidence)]
        pub total_power: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(BatteryPack)]
    pub struct CoolerBattery {
        /// Source: Cooler sheet › Battery (line 3): "12 V, 480 Wh"
        #[sysml::attr(redefines, default = 12.0, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
        /// Source: Cooler sheet › Battery (line 3): "12 V, 480 Wh"
        #[sysml::attr(redefines, default = 480.0 * WH, unit = "J")]
        pub energy_capacity: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_out: ElectricalPowerPort,
    }

    #[sysml::part]
    #[sysml::specializes(ElectricalLoad)]
    pub struct Compressor {
        /// Source: Cooler sheet › Compressor (line 5): "draws 45 W"
        #[sysml::attr(redefines, default = 45.0, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port(redefines)]
        pub power_in: Conjugated<ElectricalPowerPort>,
    }

    #[sysml::part]
    #[sysml::connect(interface = ElectricalLink, name = "supply", from = battery.power_out, to = compressor.power_in)]
    #[sysml::satisfy(req = PowerLimit, id = "PWR-001", bind(total_power = budget(power)))]
    pub struct Cooler {
        #[sysml::part]
        pub battery: CoolerBattery,
        #[sysml::part]
        pub compressor: Compressor,
    }
}
```

- **A limit for the whole system** binds a sum over all parts: `bind(total_power = budget(power))` on the part that
  holds them (also `mass`, `waste_heat`, `cost`). Write no sum by hand.
- An attribute of your own counts in a sum only with its role: `#[sysml::attr(budget = "power", unit = "W", ..)]`.
- `rsysdsl budget --files target/<name>.sysml --format markdown` shows the sums and the largest parts.
- Convert with the constants: `480.0 * WH` (J), `7.5 * KW` (W), `MW`, `KWH`, `HP`.
- `AcMainsSupply` states 230 V and 50 Hz. If your source does not, redefine them with `tbd_value`.
- Ready formulas (`sysml_std::prelude`): `electrical_power_watts`, `waste_heat_watts`, `battery_runtime_s`,
  `heating_time_s`, `thermal_rise_k`.
- A battery that drains or a water tank that warms over time: `simulation.md`.
