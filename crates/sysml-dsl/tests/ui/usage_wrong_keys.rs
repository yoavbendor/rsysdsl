//! Each of these says what is missing or not possible.

use sysml_dsl::prelude::*;

/// A connection has two ends, or says that it has none.
#[sysml::part]
#[sysml::connect(name = "link")]
#[derive(Debug, Clone, Default)]
pub struct Pair;

/// `repeat` is no argument.
#[sysml::part]
#[sysml::perform(blink, repeat = "2")]
#[derive(Debug, Clone, Default)]
pub struct Lamp;

/// Metadata has values only.
#[sysml::part]
#[sysml::metadata("Risk", level = 2.0)]
#[derive(Debug, Clone, Default)]
pub struct Rover;

/// A view shows things, it has none.
#[sysml::view(name = "overview")]
pub struct Overview {
    pub rows: f64,
}

/// Only a definition specializes.
#[sysml::view(name = "wide")]
#[sysml::specializes(Overview)]
pub struct Wide;

fn main() {}
