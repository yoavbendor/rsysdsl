use sysml_dsl::prelude::*;

// BUG: same dimension, different unit symbols (g vs kg): values are never converted.
#[sysml::requirement(id = "REQ-PWR-001")]
#[sysml::require_constraint(actual_power_w <= max_power_w)]
#[derive(Debug, Clone)]
pub struct PowerLimitReq {
    #[sysml::attr(default = 500.0, unit = "W")]
    pub max_power_w: Quantity<f64>,
    #[sysml::attr(unit = "W", evidence)]
    pub actual_power_w: Quantity<f64>,
    #[sysml::attr(unit = "g", evidence)]
    pub actual_mass_g: Quantity<f64>,
}

#[sysml::part]
#[derive(Debug, Clone)]
pub struct Motor {
    #[sysml::attr(default = 400.0, unit = "W")]
    pub rated_power: Quantity<f64>,
    #[sysml::attr(default = 0.4, unit = "kg")]
    pub mass: Quantity<f64>,
}

#[sysml::part]
#[sysml::satisfy(req = PowerLimitReq, id = "REQ-PWR-001", bind(actual_mass_g = self.motor.mass))]
#[derive(Debug, Clone)]
pub struct Tool {
    #[sysml::part]
    pub motor: Motor,
}

fn main() {}
