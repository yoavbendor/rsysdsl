use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone)]
pub struct Boiler {
    #[sysml::attr(unit = "min")]
    pub delay: f64,
    #[sysml::attr(unit = "s")]
    pub patience: f64,
}

#[sysml::state(subject = Boiler)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoilerState {
    // minutes would run as seconds
    #[sysml::transition(after = subject.patience + subject.delay, to = Ready)]
    Heating,
    Ready,
}

fn main() {}
