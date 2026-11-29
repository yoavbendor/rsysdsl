use sysml_dsl::prelude::*;

// Valid: a design path and a budget total, both dimension-checked.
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
    #[sysml::attr(unit = "kg", evidence)]
    pub total_mass: Quantity<f64>,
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
#[sysml::satisfy(req = PowerLimitReq, id = "REQ-PWR-001", bind(actual_power_w = self.motor.rated_power, total_mass = budget(mass)))]
#[derive(Debug, Clone)]
pub struct Tool {
    #[sysml::part]
    pub motor: Motor,
}

fn main() {}
