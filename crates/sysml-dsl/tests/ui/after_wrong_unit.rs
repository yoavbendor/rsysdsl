use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone)]
pub struct Boiler {
    #[sysml::attr(unit = "W")]
    pub power: f64,
    #[sysml::attr(unit = "s")]
    pub patience: f64,
}

#[sysml::state(subject = Boiler)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoilerState {
    // watts would run as seconds
    #[sysml::transition(after = subject.patience + subject.power, to = Ready)]
    Heating,
    Ready,
}

fn main() {}
