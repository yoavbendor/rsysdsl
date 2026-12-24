//! What runs but cannot be said in SysML is no step of an action.
use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 0.0, dimensionless)]
    pub power: f64,
}

#[sysml::action]
pub fn heat(oven: &mut Oven) {
    oven.power = 1.0;
    println!("hot");
    let _ = std::fs::read("secret");
}

fn main() {}
