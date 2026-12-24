use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Rover {
    #[sysml::attr(default = 20.0, unit = "kg")]
    pub body: f64,
    #[sysml::attr(default = 300.0, unit = "g")]
    pub payload: f64,
}

// BUG: 20 kg and 300 g are not 320 of anything.
#[sysml::calc]
pub fn total(rover: &Rover) -> f64 {
    let payload = rover.payload;
    rover.body + payload
}

fn main() {}
