# Communication: signals, commands, buses

**Cameras, switches and computers on Ethernet, with packets, clocks or delays?** Stop: that has its own words and
its own simulator. Run `rsysdsl new <name> --network` and read `.agents/skills/rsysdsl-network/SKILL.md`.

For everything else add `use sysml_std::prelude::*;` and use what exists:

| You have | Write |
| --- | --- |
| a sensor | specialize `SensorBase`, `TemperatureSensor`, `FluidSensor` (port `reading_out`) |
| a microcontroller | specialize `Microcontroller` (`sensor_in`, `cmd_out`, `bus`, `power_in`) |
| a reading, sensor to controller | `interface = TelemetryChannel` |
| a command, controller to motor or valve | `interface = CommandChannel`, to a `cmd_in` port |
| a bus | `CanFdChannel`, `I2cChannel`, `SpiChannel`, `UartChannel`, `EthernetChannel`, between two `DataBusPort` |
| buttons and a display | specialize `HmiPanel`; `HmiInputChannel`, `HmiFeedbackChannel` |

*The values are examples: take yours from the source, or write `tbd_value`.*

```rust
#[sysml::package(name = "HeaterSignals")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdFlows::*")]
#[sysml::import("SysmlStdComms::*")]
#[sysml::import("SysmlStdElectronics::*")]
pub mod heater_signals {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::part]
    #[sysml::specializes(SensorBase)]
    pub struct AirSensor {
        /// Source: Heater sheet › Sensor (line 8): "read 10 times a second"
        #[sysml::attr(redefines, default = 10.0, unit = "Hz")]
        pub sample_rate: Quantity<f64>,
        #[sysml::port(redefines)]
        pub reading_out: TelemetryPort,
    }

    #[sysml::part]
    #[sysml::specializes(Microcontroller)]
    pub struct HeaterController {
        #[sysml::port(redefines)]
        pub sensor_in: Conjugated<TelemetryPort>,
        #[sysml::port(redefines)]
        pub bus: DataBusPort,
    }

    #[sysml::part]
    pub struct Display {
        #[sysml::port]
        pub bus: DataBusPort,
    }

    /// The source says CAN and gives no speed, so the library's own numbers are opened again.
    #[sysml::interface]
    #[sysml::specializes(CanFdChannel)]
    pub struct HeaterCan {
        #[sysml::attr(redefines, unit = "Hz", tbd_value = "bit rate not stated")]
        pub bit_rate: Quantity<f64>,
        #[sysml::attr(redefines, unit = "s", tbd_value = "latency not stated")]
        pub max_latency: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::connect(interface = TelemetryChannel, name = "reading", from = sensor.reading_out, to = controller.sensor_in)]
    #[sysml::connect(interface = HeaterCan, name = "can", from = controller.bus, to = display.bus)]
    pub struct HeaterElectronics {
        #[sysml::part]
        pub sensor: AirSensor,
        #[sysml::part]
        pub controller: HeaterController,
        #[sysml::part]
        pub display: Display,
    }
}
```

- **The buses state a speed and a delay.** Use one as it is only if your source gives the same; otherwise specialize
  it as above, with the source's value or `tbd_value`. `rsysdsl lint` lists the numbers you took over.
- A signal goes from a port to its counterpart: `TelemetryPort` to `Conjugated<TelemetryPort>`. A bus port
  (`DataBusPort`) is the same on both sides.
- A payload of your own: `#[sysml::item] pub struct DoorStatus {}` in a port of your own (`#[sysml::out_item]`).
- Protocol not in the source: `#[sysml::connect(tbd = "reason", name = "x", from = a.p, to = b.q)]`.
- What the software does with it, and when: `software.md`. What happens on an event: `behaviour.md`.
