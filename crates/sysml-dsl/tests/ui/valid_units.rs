//! What the unit check must let through.
use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Boiler {
    #[sysml::attr(default = 300.0, unit = "K")]
    pub temperature: Quantity<f64>,
    #[sysml::attr(default = 5.0, unit = "K")]
    pub margin: Quantity<f64>,
    #[sysml::attr(default = 4000.0, unit = "J/K")]
    pub capacity: f64,
    #[sysml::attr(default = 1.0, unit = "kW")]
    pub power: f64,
    #[sysml::attr(default = 1000.0, unit = "J/s")]
    pub losses: f64,
    #[sysml::attr(default = 0.0, unit = "MJ")]
    pub used: f64,
}

// The same unit, spelled in two ways, and one made of others.
#[sysml::state(subject = Boiler)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoilerMode {
    #[sysml::initial]
    #[sysml::transition(when = subject.temperature + subject.margin > 400.0, to = Off)]
    On,
    Off,
}

// Joules per second are watts.
#[sysml::requirement(id = "REQ-1")]
#[sysml::require_constraint(energy / time <= power)]
#[derive(Debug, Clone, Copy)]
pub struct PowerReq {
    #[sysml::attr(unit = "J")]
    pub energy: Quantity<f64>,
    #[sysml::attr(unit = "s")]
    pub time: Quantity<f64>,
    #[sysml::attr(unit = "W")]
    pub power: Quantity<f64>,
}

#[sysml::calc]
pub fn heat(boiler: &Boiler) -> f64 {
    let hot = boiler.temperature.value().max(boiler.margin.value());
    boiler.capacity * hot
}

#[sysml::action]
pub fn reset(boiler: &mut Boiler) {
    boiler.used = 0.0;
    boiler.power = boiler.power.min(2.0);
}

fn main() {}
