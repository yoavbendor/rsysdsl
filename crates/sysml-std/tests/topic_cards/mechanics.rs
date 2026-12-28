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
