use sysml_dsl::prelude::*;

#[sysml::item]
#[derive(Debug, Clone, Copy)]
pub struct Weighed {
    #[sysml::attr(unit = "g")]
    pub load: Quantity<f64>,
}

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Crane {
    #[sysml::attr(default = 1.0, unit = "kg")]
    pub limit: Quantity<f64>,
}

// BUG: 500 g would count as more than 1 kg.
#[sysml::state(subject = Crane)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CraneMode {
    #[sysml::initial]
    #[sysml::transition(on = Weighed, guard = event.load > subject.limit, to = Overloaded)]
    Ready,
    Overloaded,
}

fn main() {}
