use sysml_dsl::prelude::*;

#[sysml::item]
#[derive(Debug, Clone, Copy)]
pub struct Measured {
    #[sysml::attr(unit = "°C")]
    pub inside: Quantity<f64>,
}

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Boiler {
    #[sysml::attr(default = 350.0, unit = "K")]
    pub limit: Quantity<f64>,
}

// BUG: 90 °C would count as less than 350 K.
#[sysml::state(subject = Boiler)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoilerMode {
    #[sysml::initial]
    #[sysml::transition(on = Measured, guard = event.inside > subject.limit, to = TooHot)]
    Ready,
    TooHot,
}

fn main() {}
