use sysml_dsl::prelude::*;

// BUG: both are temperatures, but no factor leads from °C to K.
#[sysml::requirement(id = "REQ-PWR-001")]
#[sysml::require_constraint(actual_power_w <= max_power_w)]
#[derive(Debug, Clone)]
pub struct PowerLimitReq {
    #[sysml::attr(default = 500.0, unit = "W")]
    pub max_power_w: Quantity<f64>,
    #[sysml::attr(unit = "W", evidence)]
    pub actual_power_w: Quantity<f64>,
    #[sysml::attr(unit = "K", evidence)]
    pub actual_heat_k: Quantity<f64>,
}

#[sysml::part]
#[derive(Debug, Clone)]
pub struct Motor {
    #[sysml::attr(default = 400.0, unit = "W")]
    pub rated_power: Quantity<f64>,
    #[sysml::attr(default = 80.0, unit = "°C")]
    pub heat: Quantity<f64>,
}

#[sysml::part]
#[sysml::satisfy(req = PowerLimitReq, id = "REQ-PWR-001", bind(actual_heat_k = self.motor.heat))]
#[derive(Debug, Clone)]
pub struct Tool {
    #[sysml::part]
    pub motor: Motor,
}

fn main() {}
