use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 0.0, unit = "s")]
    pub remaining: f64,
    #[sysml::attr(default = 900.0, unit = "W")]
    pub power: f64,
    #[sysml::attr(default = 300.0, unit = "K")]
    pub temperature: f64,
    #[sysml::attr(default = 180.0, unit = "°C")]
    pub target: f64,
    #[sysml::attr(default = 2, unit = "min")]
    pub steps: u32,
    #[sysml::attr(default = 30, unit = "s")]
    pub step: u32,
}

// BUG: watts are not seconds.
#[sysml::action]
pub fn extend(oven: &mut Oven) {
    oven.remaining += oven.power;
}

// BUG: no factor leads from °C to K, their zeros are different.
#[sysml::action]
pub fn heat(oven: &mut Oven) {
    oven.temperature = oven.target;
}

// BUG: 30 s are half a minute, which is no whole number.
#[sysml::action]
pub fn count(oven: &mut Oven) {
    oven.steps = oven.step;
}

fn main() {}
