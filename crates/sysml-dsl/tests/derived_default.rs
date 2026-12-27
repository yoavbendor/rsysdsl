//! `#[derive(Default)]` on a definition does not undo the values its attributes state.
//!
//! Rust's derive knows nothing of `#[sysml::attr(default = …)]`: it would start a stated 68 °C
//! at 0 and an open value at 0 instead of NaN, and a run of the model would use those silently.

use sysml_dsl::core_contracts::Quantity;
use sysml_dsl::prelude::*;

#[sysml::enum_def]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speed {
    #[default]
    Low,
    High,
}

#[sysml::part]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Heater {
    #[sysml::attr(default = 68.0, unit = "°C")]
    pub max_temperature: f64,
    #[sysml::attr(default = 1.8, unit = "kW")]
    pub power: Quantity,
    #[sysml::attr(dimensionless, default = 2)]
    pub elements: u8,
    #[sysml::attr(dimensionless, default = true)]
    pub guarded: bool,
    #[sysml::attr(dimensionless, default = Speed::High)]
    pub speed: Speed,
    #[sysml::attr(dimensionless, default = "tube")]
    pub shape: &'static str,
    #[sysml::attr(unit = "W", tbd_value = "the source gives no loss")]
    pub loss: f64,
    #[sysml::attr(unit = "s")]
    pub on_time: f64,
}

#[test]
fn a_part_starts_with_its_stated_values() {
    let h = Heater::default();
    assert_eq!(h.max_temperature, 68.0);
    assert_eq!((h.power.value(), h.power.unit), (1.8, "kW"));
    assert_eq!((h.elements, h.guarded, h.speed), (2, true, Speed::High));
    assert_eq!(h.shape, "tube");
    assert_eq!(h.on_time, 0.0, "nothing stated: Rust's own default");
}

#[test]
fn an_open_value_is_nan_so_no_comparison_passes() {
    assert!(Heater::default().loss.is_nan());
}

#[test]
fn the_other_derives_stay() {
    let h = Heater::default();
    let copy = h;
    assert!(format!("{copy:?}").starts_with("Heater"));
    assert_ne!(
        h, copy,
        "NaN is not equal to itself, but `PartialEq` is still derived"
    );
}

#[sysml::item]
#[derive(Debug, Clone, Copy, Default)]
pub struct StartWash {
    #[sysml::attr(dimensionless, default = 3)]
    pub rounds: u32,
}

#[sysml::port]
#[derive(Debug, Clone, Default)]
pub struct WaterInlet {
    #[sysml::attr(default = 450.0, unit = "Pa")]
    pub pressure: f64,
}

#[sysml::attribute_def]
#[derive(Debug, Clone, Copy, Default)]
pub struct Limits {
    #[sysml::attr(default = 80.0, unit = "°C")]
    pub hot: f64,
}

#[sysml::part]
#[derive(Debug, Clone, Default)]
pub struct Washer {
    #[sysml::part]
    pub heater: Heater,
    #[sysml::port(direction = "in")]
    pub inlet: WaterInlet,
}

#[test]
fn every_kind_of_definition_and_the_parts_inside_one() {
    assert_eq!(StartWash::default().rounds, 3);
    assert_eq!(WaterInlet::default().pressure, 450.0);
    assert_eq!(Limits::default().hot, 80.0);
    let w = Washer::default();
    assert_eq!((w.heater.max_temperature, w.inlet.pressure), (68.0, 450.0));
}

#[sysml::requirement(id = "R1")]
#[derive(Debug, Clone, Default)]
/// The water shall not exceed the limit.
pub struct HotLimit {
    #[sysml::attr(default = 80.0, unit = "°C")]
    pub limit: f64,
}

#[test]
fn a_requirement_keeps_its_limit() {
    assert_eq!(HotLimit::default().limit, 80.0);
}

#[sysml::part]
#[derive(Debug, Clone, Default)]
pub struct Pack {
    #[sysml::attr(default = 12.0, unit = "kg")]
    pub dry_mass: f64,
    #[sysml::attr(default = "4 * (1.5 + 2)", unit = "kg")]
    pub cells_mass: f64,
    #[sysml::attr(default = "0.5 * 3", unit = "kW")]
    pub peak: Quantity,
    #[sysml::attr(dimensionless, default = "2 * 6")]
    pub cells: u32,
    #[sysml::attr(expr = "dryMass + cellsMass", unit = "kg")]
    pub total: f64,
    #[sysml::attr(default = "dryMass * 1.1", unit = "kg")]
    pub with_margin: Quantity,
}

#[test]
fn a_formula_of_numbers_is_computed() {
    let p = Pack::default();
    assert_eq!((p.dry_mass, p.cells_mass, p.cells), (12.0, 14.0, 12));
    assert_eq!((p.peak.value(), p.peak.unit), (1.5, "kW"));
}

/// 0 kg would pass every upper limit.
#[test]
fn a_formula_over_other_attributes_is_not_zero() {
    let p = Pack::default();
    assert!(p.total.is_nan());
    assert!(p.with_margin.value().is_nan());
    assert_eq!(p.with_margin.unit, "kg");
}
