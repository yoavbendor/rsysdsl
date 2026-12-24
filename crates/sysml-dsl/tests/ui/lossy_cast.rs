use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Meter {
    #[sysml::attr(default = 7.9, dimensionless)]
    pub reading: f64,
    #[sysml::attr(default = 0, dimensionless)]
    pub shown: u32,
    #[sysml::attr(default = 0, dimensionless)]
    pub small: u8,
}

// BUG: SysML would say `shown := reading`, 7.9, and Rust shows 7.
#[sysml::action]
pub fn show(meter: &mut Meter) {
    meter.shown = meter.reading as u32;
}

// BUG: 300 becomes 44.
#[sysml::action]
pub fn pack(meter: &mut Meter) {
    meter.small = meter.shown as u8;
}

fn main() {}
