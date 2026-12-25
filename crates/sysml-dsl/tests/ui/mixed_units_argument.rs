use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Rover {
    #[sysml::attr(default = 20.0, unit = "kg")]
    pub body: f64,
    #[sysml::attr(default = 3.0, unit = "m")]
    pub arm: f64,
    #[sysml::attr(default = 300.0, unit = "g")]
    pub payload: f64,
}

#[sysml::calc]
pub fn sum(a: f64, b: f64) -> f64 {
    a + b
}

#[sysml::calc]
pub fn with_body(rover: &Rover, load: f64) -> f64 {
    rover.body + load
}

#[sysml::calc]
pub fn good(rover: &Rover) -> f64 {
    with_body(rover, 0.5) + sum(rover.payload, rover.payload)
}

// BUG: `load` is taken for kilograms.
#[sysml::calc]
pub fn wrong_unit(rover: &Rover) -> f64 {
    with_body(rover, rover.payload)
}

// BUG: a length is no mass, two calls further down.
#[sysml::calc]
pub fn passed_on(rover: &Rover, extra: f64) -> f64 {
    sum(rover.body, extra)
}

#[sysml::calc]
pub fn wrong_dimension(rover: &Rover) -> f64 {
    passed_on(rover, rover.arm)
}

// BUG: the result is a mass.
#[sysml::calc]
pub fn wrong_result(rover: &Rover) -> f64 {
    rover.arm + sum(rover.body, rover.body)
}

fn main() {}
