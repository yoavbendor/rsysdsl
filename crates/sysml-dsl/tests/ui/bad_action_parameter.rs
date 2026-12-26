use sysml_dsl::prelude::*;

// BUG: what is said of a parameter used to be left out without a word, mistakes included.
#[sysml::action]
pub struct Heat {
    #[sysml::attr(default = 25.0)]
    pub time: f64,
}

#[sysml::action]
pub struct Cool {
    #[sysml::in_param(default = 25.0, unit = "s")]
    #[sysml::attr(default = 30.0, unit = "s")]
    pub time: f64,
}

#[sysml::action]
pub fn wait(#[sysml::attr(name = "pause", default = 25.0, unit = "s")] time: f64) {
    let _twice = time * 2.0;
}

fn main() {}
