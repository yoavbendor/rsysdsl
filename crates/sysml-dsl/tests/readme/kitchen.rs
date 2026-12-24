use sysml_dsl::prelude::*;

#[sysml::package(name = "Kitchen")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod kitchen {
    use super::*;

    /// The oven draws no more than the socket gives.
    #[sysml::requirement(id = "OV-1")]
    #[sysml::require_constraint(power <= limit)]
    pub struct PowerLimit {
        #[sysml::attr(default = 2000.0, unit = "W")]
        pub power: Quantity<f64>,
        #[sysml::attr(default = 2300.0, unit = "W")]
        pub limit: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::satisfy(req = PowerLimit, id = "OV-1", bind(power = self.power))]
    pub struct Oven {
        #[sysml::attr(default = 2000.0, unit = "W")]
        pub power: Quantity<f64>,
    }

    /// Runs in the simulation, and is an `action def` in the SysML.
    #[sysml::action]
    pub fn switch_off(oven: &mut Oven) {
        oven.power = Quantity::new(0.0, "W");
    }
}
