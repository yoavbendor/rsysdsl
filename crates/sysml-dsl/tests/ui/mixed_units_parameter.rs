use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Oven {
    #[sysml::attr(default = 2.0, unit = "min")]
    pub warm_up: f64,
    #[sysml::attr(default = 5.0, unit = "s")]
    pub step: f64,
}

/// `more` is converted: the action knows its unit.
#[sysml::action]
pub fn extend(oven: &mut Oven, #[sysml::attr(default = 30.0, unit = "s")] more: f64) {
    oven.warm_up += more;
}

#[sysml::action]
pub fn good(oven: &mut Oven) {
    extend(oven, oven.step);
}

// BUG: minutes are passed where the action says seconds.
#[sysml::action]
pub fn wrong(oven: &mut Oven) {
    extend(oven, oven.warm_up);
}

fn main() {}
