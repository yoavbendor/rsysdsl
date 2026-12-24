use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Batch {
    #[sysml::attr(default = 7, dimensionless)]
    pub items: u32,
    #[sysml::attr(default = 2, dimensionless)]
    pub boxes: u32,
}

// BUG: 7 / 2 is 3 in Rust and 3.5 in SysML.
#[sysml::calc]
pub fn per_box(batch: &Batch) -> u32 {
    batch.items / batch.boxes
}

// BUG: that is 0.
#[sysml::calc]
pub fn half(x: f64) -> f64 {
    x * (1 / 2) as f64
}

#[sysml::action]
pub fn halve(batch: &mut Batch) {
    batch.items /= 2;
}

fn main() {}
