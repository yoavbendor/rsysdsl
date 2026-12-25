use sysml_dsl::prelude::*;

// BUG: no factor leads from °C to K, also twice of it.
#[sysml::requirement(id = "REQ-1")]
#[sysml::require_constraint(2.0 * inside <= limit)]
#[derive(Debug, Clone, Copy)]
pub struct HeatReq {
    #[sysml::attr(unit = "°C")]
    pub inside: Quantity<f64>,
    #[sysml::attr(unit = "K")]
    pub limit: Quantity<f64>,
}

fn main() {}
