use sysml_dsl::prelude::*;

#[sysml::package(name = "Tank")]
mod tank {
    use super::*;

    #[sysml::part]
    #[derive(Debug, Clone)]
    pub struct Boiler {
        #[sysml::attr(dimensionless)]
        pub temperature: f64,
    }

    // no such feature
    #[sysml::calc(rate_of = Boiler::pressure)]
    pub fn heating(boiler: &Boiler, power: f64) -> f64 {
        power - boiler.temperature
    }

    // whose temperature?
    #[sysml::calc(rate_of = Boiler::temperature)]
    pub fn cooling(power: f64) -> f64 {
        -power
    }

    // not a field of a modeled type
    #[sysml::calc(rate_of = temperature)]
    pub fn drift(boiler: &Boiler) -> f64 {
        boiler.temperature
    }
}

fn main() {}
