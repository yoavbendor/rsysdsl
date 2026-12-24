//! How to say what a whole-number division and a cast do.
use sysml_dsl::prelude::*;

#[sysml::part]
#[derive(Debug, Clone, Copy)]
pub struct Batch {
    #[sysml::attr(default = 7, dimensionless)]
    pub items: u32,
    #[sysml::attr(default = 2, dimensionless)]
    pub boxes: u32,
    #[sysml::attr(default = 0, dimensionless)]
    pub full: u32,
    #[sysml::attr(default = 0.0, unit = "kg")]
    pub mass: Quantity<f64>,
}

#[sysml::calc]
pub fn per_box(batch: &Batch) -> f64 {
    batch.items as f64 / batch.boxes as f64
}

#[sysml::calc]
pub fn full_boxes(batch: &Batch, size: f64) -> u32 {
    (batch.items as f64 / size).floor() as u32
}

#[sysml::action]
pub fn pack(batch: &mut Batch, size: f64) {
    let share = batch.mass.value() / 2.0;
    batch.full = (share.abs().sqrt() / size).round() as u32;
    batch.items += 1;
}

fn main() {
    let mut batch = Batch::default();
    assert_eq!(per_box(&batch), 3.5);
    assert_eq!(full_boxes(&batch, 2.0), 3);
    pack(&mut batch, 2.0);
    assert_eq!(batch.items, 8);
}
