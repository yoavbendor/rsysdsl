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
