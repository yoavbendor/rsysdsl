use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 0.0, unit = "s")]
    pub remaining: f64,
    #[sysml::attr(default = 2.0, unit = "min")]
    pub program: f64,
    #[sysml::attr(default = 900.0, unit = "W")]
    pub power: f64,
}

// BUG: the program would last 2 s.
#[sysml::action]
pub fn start(oven: &mut Oven) {
    oven.remaining = oven.program;
}

// BUG: watts are not seconds.
#[sysml::action]
pub fn extend(oven: &mut Oven) {
    oven.remaining += oven.power;
}

fn main() {}
