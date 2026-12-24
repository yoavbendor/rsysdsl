//! `after` needs a time, and a transition starts in one way.
use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 0.0, dimensionless)]
    pub power: f64,
}

#[sysml::state(subject = Oven)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baking {
    #[sysml::initial]
    #[sysml::transition(after = 5.0, when = subject.power > 1.0, to = Cold)]
    Hot,
    Cold,
}

#[sysml::state(subject = Oven)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cooling {
    #[sysml::initial]
    #[sysml::transition(after = true, to = Cold)]
    Hot,
    Cold,
}

fn main() {}
