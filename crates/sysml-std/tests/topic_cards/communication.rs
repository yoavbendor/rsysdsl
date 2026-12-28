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
