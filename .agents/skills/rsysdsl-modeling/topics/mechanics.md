# Mechanics: motors, gears, fluids, heat

Add `use sysml_std::prelude::*;` and specialize these instead of inventing your own:

| You have | Specialize | Its ports; its own values |
| --- | --- | --- |
| a motor | `ElectricMotor`, `BrushlessDcMotor` | `power_in`, `cmd_in`, `mech_out`; `rated_power` |
| gears, a belt, a shaft | `MechanicalTransmission` | `mech_in`, `mech_out` |
| a wheel, a brake | `RotatingWheel`, `FrictionBrake` | `drive_in`; `actuation_in` |
| a pump | `FluidPump` | `power_in`, `cmd_in`, `fluid_in`, `fluid_out`; `flow_rate`, `rated_power` |
| a valve | `FluidValve` | `cmd_in`, `fluid_in`, `fluid_out`; `max_flow_rate`, no power |
| a spray arm | `FluidDistributor` | `fluid_in`, `fluid_out` |
| a fan | `CoolingFan` | `power_in`, `heat_in`; `airflow_rate`, `rated_power` |
| a housing | `ThermalEnclosure` | `heat_in` |
| a frame, a door switch | `StructuralFrame`, `SafetyInterlockSwitch` | `interlock_status` (switch) |
| the surroundings | `AmbientEnvironment` | `heat_sink`, `noise_sink` |
| any other part with a mass | `PhysicalComponent` | `heat_out`, `noise_out` |

`redefines` is only for what the parent has. The electrical power of a valve is an attribute of your own:
`#[sysml::attr(budget = "power", default = .., unit = "W")]`, without `redefines`.

The links: `MechanicalLink`, `FluidLink`, `ThermalLink`, `AcousticLink`, each from the `out` port to the `in` port.

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "WinchMechanics")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdMechanics::*")]
pub mod winch_mechanics {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::part]
    #[sysml::specializes(ElectricMotor)]
    pub struct WinchMotor {
        /// Source: Winch sheet › Motor (line 4): "rated 1.5 kW"
        #[sysml::attr(redefines, default = 1.5 * KW, unit = "W")]
        pub rated_power: Quantity<f64>,
        #[sysml::port(redefines)]
        pub mech_out: MechanicalPowerPort,
    }

    #[sysml::part]
    #[sysml::specializes(MechanicalTransmission)]
    pub struct Gearbox {
        /// Source: Winch sheet › Gearbox (line 6): "ratio 20:1"
        #[sysml::attr(redefines, default = 20.0, dimensionless)]
        pub gear_ratio: f64,
        #[sysml::port(redefines)]
        pub mech_in: Conjugated<MechanicalPowerPort>,
    }

    /// The pull on the rope at this speed.
    #[sysml::calc]
    pub fn rope_force_n(power_w: f64, efficiency: f64, speed_m_s: f64) -> f64 {
        useful_power_watts(power_w, efficiency) / speed_m_s
    }

    #[sysml::part]
    #[sysml::connect(interface = MechanicalLink, name = "shaft", from = motor.mech_out, to = gearbox.mech_in)]
    pub struct Winch {
        #[sysml::part]
        pub motor: WinchMotor,
        #[sysml::part]
        pub gearbox: Gearbox,
    }
}
```

- **A formula** is `#[sysml::calc] pub fn`: only arithmetic, `if`/`else`, `let` and other such functions.
- Ready formulas: `mechanical_power_watts`, `useful_power_watts`, `aero_drag_power_w`, `rolling_resistance_power_w`,
  `braking_heat_power_w`, `mass_balance_rate`, `convective_heat_loss_w`, `attenuated_noise_db`.
- Convert with the constants: `6.0 * BAR` (Pa), `KN`, `LBF`, `MM`, `IN`, `KM_H`, `LB`, `TONNE`, `DEG`.
- The mass of the whole: `bind(total_mass = budget(mass))`, as in `power.md`.
- A level, a speed or a temperature that changes over time: `simulation.md`.
