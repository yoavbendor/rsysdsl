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

// BUG: the length of the arm is no mass.
#[sysml::calc]
pub fn total(rover: &Rover) -> f64 {
    let lever = rover.payload * rover.arm;
    rover.body + lever
}

fn main() {}
