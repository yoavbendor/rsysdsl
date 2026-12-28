use sysml_dsl::prelude::*;

// BUG: a value without a unit is marked with the word `dimensionless`, not with a unit of that name!
#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Valve {
    #[sysml::attr(default = 0.5, unit = "dimensionless")]
    pub opening: Quantity<f64>,
}

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Rack {
    #[sysml::attr(default = 2.0, unit = "1")]
    pub count: Quantity<f64>,
}

fn main() {}
