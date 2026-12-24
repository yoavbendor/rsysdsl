//! A state runs modeled actions only.
use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 0.0, dimensionless)]
    pub power: f64,
}

pub fn heat(oven: &mut Oven) {
    oven.power = 1.0;
}

#[sysml::state(subject = Oven)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baking {
    #[sysml::initial]
    #[sysml::during(heat(subject))]
    Hot,
}

fn main() {}
